import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';

async function setHashTheme(page, theme) {
  await page.evaluate(value => { location.hash = value; }, theme);
  await page.waitForFunction(value => document.documentElement.dataset.theme === value
    && window.demoTheme?.() === value, theme);
}

// Writes the saved scheme from a second same-origin document, as the portfolio's switcher or
// another tab does, so the page's theme.js receives a storage event.
async function writeSavedTheme(page, value) {
  await page.evaluate(value => {
    const frame = document.createElement('iframe');
    frame.hidden = true;
    document.body.append(frame);
    try {
      if (value === null) frame.contentWindow.localStorage.removeItem('theme');
      else frame.contentWindow.localStorage.setItem('theme', value);
    } finally {
      frame.remove();
    }
  }, value);
}

async function waitForTheme(page, theme) {
  await page.waitForFunction(value => document.documentElement.dataset.theme === value
    && window.demoTheme?.() === value, theme);
}

async function themeState(page) {
  return page.evaluate(() => {
    const toggle = document.querySelector('.topbar .demo-theme-toggle');
    return {
      hash: location.hash,
      theme: document.documentElement.dataset.theme,
      saved: localStorage.getItem('theme'),
      pressed: toggle?.getAttribute('aria-pressed') ?? null,
      themeColor: document.querySelector('meta[name="theme-color"]')?.content ?? null,
      background: getComputedStyle(document.documentElement).getPropertyValue('--demo-bg').trim(),
    };
  });
}

// Checks the demo-kit scheme precedence (host, fragment, saved choice, dark) and the header toggle.
async function checkThemePrecedenceAndToggle(page) {
  const steps = [];
  await page.emulateMedia({ colorScheme: 'light' });
  await writeSavedTheme(page, null);
  await page.evaluate(() => { location.hash = ''; });
  await page.waitForFunction(() => location.hash === '');
  await waitForTheme(page, 'dark');
  steps.push({ step: 'default-dark-despite-light-system', ...(await themeState(page)) });

  await writeSavedTheme(page, 'light');
  await waitForTheme(page, 'light');
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.equal(await page.evaluate(() => window.demoTheme()), 'light', 'a saved choice must outrank the system preference');
  steps.push({ step: 'saved-light', ...(await themeState(page)) });

  await setHashTheme(page, 'dark');
  assert.equal(await page.evaluate(() => localStorage.getItem('theme')), 'light');
  steps.push({ step: 'fragment-beats-saved', ...(await themeState(page)) });

  const embedded = await page.evaluate(async () => {
    const themeUrl = document.querySelector('script[src*="demo-kit/theme.js"]').src;
    const tokensUrl = document.querySelector('link[href*="demo-kit/tokens.css"]').href;
    const frame = document.createElement('iframe');
    frame.style.cssText = 'position:absolute;width:200px;height:80px;left:-1000px;top:0';
    const loaded = new Promise(resolve => frame.addEventListener('load', resolve, { once: true }));
    frame.srcdoc = `<!doctype html><html><head><script src="${themeUrl}"></script><link rel="stylesheet" href="${tokensUrl}"></head>`
      + '<body><a class="demo-home" href="/">Portfolio</a><button type="button" class="demo-theme-toggle" data-demo-theme-toggle aria-label="Toggle dark mode"></button></body></html>';
    document.body.append(frame);
    await loaded;
    const view = frame.contentWindow;
    const root = frame.contentDocument.documentElement;
    const read = () => ({
      theme: root.dataset.theme,
      embedded: root.hasAttribute('data-embedded'),
      toggleDisplay: view.getComputedStyle(frame.contentDocument.querySelector('.demo-theme-toggle')).display,
      homeDisplay: view.getComputedStyle(frame.contentDocument.querySelector('.demo-home')).display,
      saved: view.localStorage.getItem('theme'),
    });
    const first = read();
    location.hash = 'light';
    await new Promise(resolve => view.addEventListener('demo-theme', resolve, { once: true }));
    const followed = read();
    frame.remove();
    return { first, followed };
  });
  assert.equal(embedded.first.theme, 'dark', 'an embedded demo must follow its host over its saved choice');
  assert.equal(embedded.first.saved, 'light');
  assert.equal(embedded.first.embedded, true);
  assert.equal(embedded.first.toggleDisplay, 'none', 'the scheme toggle must be hidden when embedded');
  assert.equal(embedded.first.homeDisplay, 'none', 'portfolio links must be hidden when embedded');
  assert.equal(embedded.followed.theme, 'light', 'an embedded demo must follow host scheme changes live');
  await waitForTheme(page, 'light');
  steps.push({ step: 'host-beats-all', ...embedded });

  await page.evaluate(() => {
    window.__blrToggleEvents = [];
    window.addEventListener('demo-theme', event => window.__blrToggleEvents.push(event.detail));
  });
  const toggle = page.locator('.topbar .demo-theme-toggle');
  assert.equal(await toggle.count(), 1, 'the header must have one scheme toggle');
  assert.notEqual(await toggle.evaluate(element => getComputedStyle(element).display), 'none',
    'the scheme toggle must show on the full page');
  await toggle.click();
  await waitForTheme(page, 'dark');
  const toDark = await themeState(page);
  assert.equal(toDark.hash, '', 'a toggle choice must drop the #light/#dark fragment');
  assert.equal(toDark.saved, 'dark', 'a toggle choice must be saved as localStorage "theme"');
  assert.equal(toDark.pressed, 'true');
  assert.equal(toDark.themeColor, toDark.background, 'theme-color must follow the dark page background');
  steps.push({ step: 'toggle-dark', ...toDark });
  await toggle.click();
  await waitForTheme(page, 'light');
  const toLight = await themeState(page);
  assert.equal(toLight.saved, 'light');
  assert.equal(toLight.pressed, 'false');
  assert.equal(toLight.themeColor, toLight.background, 'theme-color must follow the light page background');
  assert.deepEqual(await page.evaluate(() => window.__blrToggleEvents), ['dark', 'light'],
    'each toggle click must dispatch one demo-theme event');
  steps.push({ step: 'toggle-light', ...toLight });
  return steps;
}

async function capture(page, out, name, viewport, theme) {
  await page.setViewportSize(viewport);
  await setHashTheme(page, theme);
  await page.evaluate(() => window.scrollTo(0, 0));
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const metrics = await page.evaluate(() => ({
    width: innerWidth,
    height: innerHeight,
    scrollWidth: document.documentElement.scrollWidth,
    editor: document.querySelector('#source-editor')?.getBoundingClientRect().toJSON() ?? null,
    preview: document.querySelector('#preview-host')?.getBoundingClientRect().toJSON() ?? null,
    theme: document.documentElement.dataset.theme,
    toggle: (() => {
      const toggle = document.querySelector('.topbar .demo-theme-toggle');
      const home = document.querySelector('.topbar .demo-home');
      if (!toggle || !home) return null;
      return {
        rect: toggle.getBoundingClientRect().toJSON(),
        home: home.getBoundingClientRect().toJSON(),
        display: getComputedStyle(toggle).display,
        pressed: toggle.getAttribute('aria-pressed'),
      };
    })(),
  }));
  await page.screenshot({ path: path.join(out, `layout-${name}.png`), fullPage: true });
  assert.equal(metrics.width, viewport.width);
  assert.ok(metrics.toggle && metrics.toggle.display !== 'none' && metrics.toggle.rect.width >= 28
    && metrics.toggle.rect.right <= metrics.width, `${name} header must show the scheme toggle`);
  assert.ok(Math.abs((metrics.toggle.rect.top + metrics.toggle.rect.bottom) / 2
    - (metrics.toggle.home.top + metrics.toggle.home.bottom) / 2) <= 2,
  `${name} scheme toggle must align with the portfolio link`);
  assert.equal(metrics.toggle.pressed, String(theme === 'dark'));
  assert.equal(metrics.height, viewport.height);
  assert.ok(metrics.scrollWidth <= metrics.width, `${name} must not overflow horizontally`);
  assert.ok(metrics.editor && metrics.editor.width > 0 && metrics.editor.top < metrics.height,
    `${name} must show the editor promptly`);
  assert.ok(metrics.preview && metrics.preview.width > 0 && metrics.preview.top < metrics.height,
    `${name} must show the preview promptly`);
  const editor = page.locator('#source-editor');
  const editorPosition = await editor.evaluate(element => ({
    selectionStart: element.selectionStart,
    selectionEnd: element.selectionEnd,
    selectionDirection: element.selectionDirection,
    scrollTop: element.scrollTop,
  }));
  await editor.focus();
  const editorFocus = await page.evaluate(() => {
    const element = document.querySelector('#source-editor');
    const shell = element.closest('.editor-shell');
    const style = getComputedStyle(element);
    return {
      active: document.activeElement === element,
      height: element.clientHeight,
      scrollHeight: element.scrollHeight,
      overflowY: style.overflowY,
      focusRing: getComputedStyle(shell).boxShadow,
    };
  });
  assert.equal(editorFocus.active, true, `${name} editor must accept keyboard focus`);
  assert.equal(editorFocus.overflowY, 'auto', `${name} editor must scroll its source by keyboard`);
  assert.notEqual(editorFocus.focusRing, 'none', `${name} editor focus must be visible`);
  await page.keyboard.press('Control+End');
  const editorScrollTop = await page.locator('#source-editor').evaluate(element => element.scrollTop);
  if (editorFocus.scrollHeight > editorFocus.height + 1) {
    assert.ok(editorScrollTop > 0, `${name} Control+End must scroll long source inside the fixed editor`);
  }
  await page.keyboard.press('Escape');
  const runFocus = await page.evaluate(() => {
    const button = document.querySelector('#run-button');
    const rect = button.getBoundingClientRect();
    return { focused: document.activeElement === button, top: rect.top, bottom: rect.bottom, viewportHeight: innerHeight };
  });
  assert.equal(runFocus.focused, true, `${name} Escape must move focus from the editor to Run`);
  assert.ok(runFocus.top >= 0 && runFocus.bottom <= runFocus.viewportHeight,
    `${name} focused Run control must be brought into view`);
  await editor.evaluate((element, position) => {
    element.focus({ preventScroll: true });
    element.setSelectionRange(position.selectionStart, position.selectionEnd, position.selectionDirection);
    element.scrollTop = position.scrollTop;
    element.closest('.editor-shell').querySelector('#line-numbers').scrollTop = position.scrollTop;
  }, editorPosition);
  await page.evaluate(() => window.scrollTo(0, 0));
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await page.evaluate(() => { document.activeElement?.blur?.(); window.scrollTo(0, 0); });
  metrics.editorKeyboard = { ...editorFocus, scrollTopAfterEnd: editorScrollTop, runFocus };
  return metrics;
}

export async function runLayoutAcceptance({ page, out, report }) {
  const original = {
    viewport: page.viewportSize(),
    hash: await page.evaluate(() => location.hash),
    scrollY: await page.evaluate(() => window.scrollY),
    mediaDark: await page.evaluate(() => matchMedia('(prefers-color-scheme: dark)').matches),
    theme: await page.evaluate(() => window.demoTheme?.()),
    savedTheme: await page.evaluate(() => localStorage.getItem('theme')),
    focused: await page.evaluate(() => {
      window.__blrLayoutOriginalFocus = document.activeElement;
      return document.activeElement?.id || null;
    }),
  };
  const result = { screenshots: [], themes: [], controls: {}, fonts: {}, network: {} };
  try {
    const initial = await page.evaluate(() => {
      const editor = document.querySelector('#source-editor');
      const preview = document.querySelector('#preview-host');
      const run = document.querySelector('#run-button');
      const example = document.querySelector('#example-select');
      const language = document.querySelector('#language-select');
      const entrypointControl = document.querySelector('#entrypoint-control');
      const entrypoint = document.querySelector('#entrypoint-select');
      return {
        editor: editor && !editor.disabled && editor.getAttribute('aria-label'),
        run: run && !run.disabled && run.innerText,
        example: example && !example.disabled && example.getAttribute('aria-label'),
        language: language && !language.disabled && language.getAttribute('aria-label'),
        entrypoint: entrypointControl && !entrypointControl.hidden && entrypoint && !entrypoint.disabled
          ? { label: entrypointControl.querySelector('label')?.textContent.trim(), value: entrypoint.value,
            selectedLabel: entrypoint.selectedOptions?.[0]?.textContent.trim() }
          : null,
        editorRect: editor?.getBoundingClientRect().toJSON() ?? null,
        previewRect: preview?.getBoundingClientRect().toJSON() ?? null,
        gallerySections: [...document.querySelectorAll('section')].filter(section => /gallery|showcase/i.test(`${section.id} ${section.getAttribute('aria-label') || ''} ${section.textContent.slice(0, 100)}`)).length,
        staticGalleryLinks: [...document.querySelectorAll('a[href]')].filter(link => /(?:^|\/)showcase(?:\/|$)|gallery/i.test(link.getAttribute('href'))).map(link => link.href),
        portfolioLinks: [...document.querySelectorAll('a.demo-home')].map(link => ({ href: link.getAttribute('href'), label: link.getAttribute('aria-label'), text: link.innerText.trim() })),
      };
    });
    assert.ok(initial.editorRect?.width > 0 && initial.previewRect?.width > 0, 'code editor and preview must render before Run');
    assert.ok(initial.editorRect.top < page.viewportSize().height && initial.previewRect.top < page.viewportSize().height,
      'editor and preview must appear promptly in the initial viewport');
    assert.ok(initial.editor, 'editable source control must be enabled and labeled');
    assert.match(initial.run, /run/i, 'Run control must be enabled and named');
    assert.equal(initial.example, 'Choose an example');
    assert.equal(initial.language, 'Choose Rust or Python');
    assert.deepEqual(initial.entrypoint, { label: 'Rust entrypoint', value: 'scene', selectedLabel: 'Scene function' },
      'fresh Rust drafts must expose the scene-function entrypoint by default');
    assert.equal(initial.gallerySections, 0, 'static gallery sections must be absent');
    assert.deepEqual(initial.staticGalleryLinks, [], 'static gallery links must be absent');
    assert.equal(initial.portfolioLinks.length, 2, 'header and footer must link back to the portfolio');
    assert.ok(initial.portfolioLinks.every(link => link.href?.startsWith('/') && (link.label || link.text)),
      'portfolio links must be labeled local-root paths');
    result.controls = initial;

    const summary = page.locator('.about-details > summary');
    assert.equal(await summary.count(), 1, 'About must use one disclosure summary');
    await summary.focus();
    await page.keyboard.press('Enter');
    assert.equal(await page.locator('.about-details').evaluate(element => element.open), true,
      'Enter must open About');
    assert.equal(await page.evaluate(() => document.activeElement?.matches('.about-details > summary')), true,
      'opening About must retain keyboard focus on its summary');
    await page.keyboard.press('Enter');
    assert.equal(await page.locator('.about-details').evaluate(element => element.open), false,
      'Enter must close About');

    await page.locator('.wordmark').focus();
    await page.keyboard.press('Tab');
    const focus = await page.evaluate(() => {
      const element = document.activeElement;
      const style = getComputedStyle(element);
      return { className: element?.className || '', outlineStyle: style.outlineStyle, outlineWidth: style.outlineWidth, outlineColor: style.outlineColor };
    });
    assert.match(focus.className, /demo-home/, 'Tab must reach the portfolio link');
    assert.notEqual(focus.outlineStyle, 'none', 'keyboard focus must have a visible outline');
    assert.ok(parseFloat(focus.outlineWidth) >= 2, 'keyboard focus outline must be at least 2px');
    result.focus = focus;

    const font = await page.evaluate(async () => {
      await document.fonts.load('12px "Inter Demo"');
      await document.fonts.ready;
      const resources = performance.getEntriesByType('resource').map(entry => entry.name);
      return {
        loaded: document.fonts.check('12px "Inter Demo"'),
        family: getComputedStyle(document.querySelector('main')).fontFamily,
        localFontResources: resources.filter(url => /\/demo-kit\/Inter4\.woff2(?:[?#]|$)/.test(url)),
        resources,
      };
    });
    assert.equal(font.loaded, true, 'local Inter font must load');
    assert.match(font.family, /Inter Demo/);
    assert.ok(font.localFontResources.length > 0, 'local Inter font file must be requested');
    const artifactPath = new URL('.', page.url()).pathname;
    const externalResources = font.resources.filter(raw => {
      if (!/^https?:/.test(raw)) return false;
      const url = new URL(raw);
      return url.origin !== new URL(page.url()).origin || !url.pathname.startsWith(artifactPath);
    });
    assert.deepEqual(externalResources, [], 'browser resources must stay inside the assembled artifact');
    result.fonts = { loaded: font.loaded, family: font.family, localFontResources: font.localFontResources };
    result.network = { externalResources };

    const themeEvents = await page.evaluate(() => {
      window.__blrLayoutThemeEvents = [];
      window.addEventListener('demo-theme', event => window.__blrLayoutThemeEvents.push(event.detail));
      return { mediaDark: matchMedia('(prefers-color-scheme: dark)').matches, theme: window.demoTheme?.() };
    });
    result.themes.push({ step: 'initial', ...themeEvents });
    // The page starts dark by default, so switch to light first for both changes to fire events.
    await setHashTheme(page, 'light');
    result.themes.push({ step: 'hash-light', ...(await page.evaluate(() => ({ hash: location.hash, theme: window.demoTheme?.() }))) });
    assert.ok(await page.evaluate(() => window.__blrLayoutThemeEvents.includes('light')),
      'hash change must dispatch demo-theme for light mode');
    await setHashTheme(page, 'dark');
    result.themes.push({ step: 'hash-dark', ...(await page.evaluate(() => ({ hash: location.hash, theme: window.demoTheme?.() }))) });
    assert.ok(await page.evaluate(() => window.__blrLayoutThemeEvents.includes('dark')),
      'light-to-dark hash change must dispatch demo-theme for dark mode');

    const viewports = {
      desktop: { width: 1365, height: 900 },
      mobile: { width: 390, height: 844 },
    };
    for (const [size, viewport] of Object.entries(viewports)) {
      for (const theme of ['light', 'dark']) {
        const name = `${size}-${theme}`;
        const metrics = await capture(page, out, name, viewport, theme);
        result.screenshots.push({ name, ...metrics });
      }
    }

    result.themes.push(...(await checkThemePrecedenceAndToggle(page)));
    report.layoutAcceptance = result;
    return result;
  } finally {
    await page.emulateMedia({ colorScheme: original.mediaDark ? 'dark' : 'light' });
    await writeSavedTheme(page, original.savedTheme);
    if (original.hash) await page.evaluate(hash => { location.hash = hash; }, original.hash.slice(1));
    else await page.evaluate(() => { location.hash = ''; });
    await page.waitForFunction(hash => location.hash === hash, original.hash);
    await page.waitForFunction(theme => window.demoTheme?.() === theme, original.theme);
    await page.setViewportSize(original.viewport);
    await page.evaluate(scrollY => {
      const element = window.__blrLayoutOriginalFocus;
      if (element?.isConnected && typeof element.focus === 'function') element.focus({ preventScroll: true });
      else document.activeElement?.blur?.();
      window.scrollTo(0, scrollY);
      delete window.__blrLayoutOriginalFocus;
    }, original.scrollY);
  }
}

export async function runPortableDraftAcceptance({ page, out, report, examples }) {
  const editor = page.locator('#source-editor');
  const original = {
    example: await page.locator('#example-select').inputValue(),
    language: await page.locator('#language-select').inputValue(),
    entryPoint: await page.locator('#entrypoint-select').inputValue(),
    source: await editor.inputValue(),
    keys: await page.evaluate(ids => {
      const keys = [];
      for (const id of ids) for (const language of ['rust', 'python']) {
        keys.push(language === 'rust' ? `blr-playground-rust-draft-v2:${id}` : `blr-playground-python-draft-v1:${id}`);
      }
      for (const id of ids) keys.push(`blr-playground-draft-v1:${id}`);
      return Object.fromEntries(keys.map(key => [key, localStorage.getItem(key)]));
    }, examples.map(example => example.id)),
  };
  const touchedExamples = new Set();
  let malformedRustExampleId = null;
  const reportResult = { rust: {}, python: {}, rejection: {}, overwrite: {}, keyboard: {} };
  const readCurrent = async () => ({
    example: await page.locator('#example-select').inputValue(),
    language: await page.locator('#language-select').inputValue(),
    entryPoint: await page.locator('#entrypoint-select').inputValue(),
    source: await editor.inputValue(),
  });
  const upload = async value => page.locator('#draft-file-input').setInputFiles({
    name: 'acceptance-draft.json', mimeType: 'application/json', buffer: Buffer.from(JSON.stringify(value)),
  });
  const chooseFile = async file => {
    const [chooser] = await Promise.all([
      page.waitForEvent('filechooser'), page.locator('#load-draft').click(),
    ]);
    await chooser.setFiles(file);
  };
  const waitForSavedDraft = (key, language, source) => page.waitForFunction(({ key, language, source }) => {
    try {
      const stored = localStorage.getItem(key);
      return language === 'rust' ? JSON.parse(stored)?.source === source : stored === source;
    } catch { return false; }
  }, { key, language, source });
  const clearDraftStatus = () => page.locator('#draft-status').evaluate(element => { element.textContent = 'Waiting for draft load'; });
  try {
    assert.equal(await page.locator('#download-draft').count(), 1, 'portable draft download control must exist');
    assert.equal(await page.locator('#load-draft').count(), 1, 'portable draft load control must exist');
    assert.equal(await page.locator('#draft-file-input').count(), 1, 'portable draft file input must exist');
    const diagnosticLive = await page.locator('#diagnostics').evaluate(element => ({
      live: element.getAttribute('aria-live'), role: element.getAttribute('role'),
      liveAncestor: element.closest('[aria-live]')?.getAttribute('aria-live') ?? null,
    }));
    assert.equal(diagnosticLive.live, null, 'streaming diagnostics must not be an aria-live region');
    assert.equal(diagnosticLive.liveAncestor, null, 'streaming diagnostics must not sit inside an aria-live region');

    const example = examples.find(item => item.id === original.example) ?? examples[0];
    touchedExamples.add(example.id);
    await page.locator('#example-select').selectOption(example.id);
    await page.locator('#language-select').selectOption('rust');
    await page.locator('#entrypoint-select').selectOption('main');
    const maxRustSource = 'r'.repeat(256 * 1024);
    await editor.fill(maxRustSource);
    const rustDraftKey = `blr-playground-rust-draft-v2:${example.id}`;
    await waitForSavedDraft(rustDraftKey, 'rust', maxRustSource);
    const [rustDownload] = await Promise.all([
      page.waitForEvent('download'), page.locator('#download-draft').click(),
    ]);
    const rustFile = path.join(out, 'portable-rust-draft.json');
    await rustDownload.saveAs(rustFile);
    const rustRecord = JSON.parse(await fs.readFile(rustFile, 'utf8'));
    assert.deepEqual(rustRecord, {
      schema: 'blr-playground-draft-v1', exampleId: example.id, language: 'rust',
      source: maxRustSource, entryPoint: 'main',
    }, 'Rust export must preserve the full source at the 256 KiB boundary and its main entrypoint');
    reportResult.rust = { roundTripSchema: rustRecord.schema, sourceBytes: Buffer.byteLength(rustRecord.source), entryPoint: rustRecord.entryPoint };

    await page.locator('#entrypoint-select').selectOption('scene');
    let entrypointOverwritePrompted = false;
    await clearDraftStatus();
    page.once('dialog', async dialog => { entrypointOverwritePrompted = dialog.type() === 'confirm'; await dialog.dismiss(); });
    await chooseFile(rustFile);
    await page.waitForFunction(() => document.querySelector('#draft-status').textContent === 'Draft load canceled');
    assert.equal(entrypointOverwritePrompted, true, 'changing only Rust entrypoint must still require overwrite confirmation');
    assert.equal(await page.locator('#entrypoint-select').inputValue(), 'scene', 'canceled entrypoint overwrite must preserve the target entrypoint');
    reportResult.overwrite.entryPointOnlyCancelled = true;

    await editor.fill('edited target draft');
    await waitForSavedDraft(rustDraftKey, 'rust', 'edited target draft');
    let cancelledOverwrite = false;
    await clearDraftStatus();
    page.once('dialog', async dialog => { cancelledOverwrite = dialog.type() === 'confirm'; await dialog.dismiss(); });
    await chooseFile(rustFile);
    await page.waitForFunction(() => document.querySelector('#draft-status').textContent === 'Draft load canceled');
    assert.equal(cancelledOverwrite, true, 'loading over different edited source must request confirmation');
    assert.equal(await editor.inputValue(), 'edited target draft', 'cancelled overwrite must preserve editor source');
    reportResult.overwrite.cancelled = true;

    const beforeInvalid = await readCurrent();
    const savedBeforeInvalid = await page.evaluate(key => localStorage.getItem(key), rustDraftKey);
    const badRecord = { ...rustRecord, schema: 'unknown-draft-schema', source: 'must not replace target', unexpected: true };
    await upload(badRecord);
    await page.waitForFunction(() => document.querySelector('#draft-status').textContent.includes('unexpected or missing fields'));
    assert.deepEqual(await readCurrent(), beforeInvalid, 'malformed schema must leave selected draft and editor unchanged');
    assert.equal(await page.evaluate(key => localStorage.getItem(key), rustDraftKey), savedBeforeInvalid,
      'malformed schema must preserve the stored target draft');
    assert.match(await page.locator('#draft-status').innerText(), /^Draft not loaded:/,
      'malformed schema must report a load error through the draft status');
    const hugeRecord = { ...rustRecord, source: 'x'.repeat(256 * 1024 + 1) };
    await upload(hugeRecord);
    await page.waitForFunction(() => document.querySelector('#draft-status').textContent.includes('schema or source size is invalid'));
    assert.deepEqual(await readCurrent(), beforeInvalid, 'source beyond the 256 KiB limit must leave selected draft and editor unchanged');
    assert.equal(await page.evaluate(key => localStorage.getItem(key), rustDraftKey), savedBeforeInvalid,
      'oversized source must preserve the stored target draft');
    assert.match(await page.locator('#draft-status').innerText(), /^Draft not loaded:/,
      'oversized source must report a load error through the draft status');
    reportResult.rejection = { malformedPreserved: true, oversizedPreserved: true, maxSourceBytes: 256 * 1024 };

    page.once('dialog', dialog => dialog.accept());
    await chooseFile(rustFile);
    await page.waitForFunction(expected => document.querySelector('#source-editor').value === expected, maxRustSource);
    assert.equal(await page.locator('#entrypoint-select').inputValue(), 'main', 'Rust load must restore the full-program entrypoint');
    reportResult.rust.loaded = true;

    await page.locator('#language-select').selectOption('python');
    const pythonSource = 'print("portable python draft")\n';
    await editor.fill(pythonSource);
    const [pythonDownload] = await Promise.all([
      page.waitForEvent('download'), page.locator('#download-draft').click(),
    ]);
    const pythonFile = path.join(out, 'portable-python-draft.json');
    await pythonDownload.saveAs(pythonFile);
    const pythonRecord = JSON.parse(await fs.readFile(pythonFile, 'utf8'));
    const pythonDraftKey = `blr-playground-python-draft-v1:${example.id}`;
    assert.deepEqual(pythonRecord, { schema: 'blr-playground-draft-v1', exampleId: example.id, language: 'python', source: pythonSource },
      'Python export must preserve the independent Python source without a Rust entrypoint');
    await waitForSavedDraft(pythonDraftKey, 'python', pythonSource);
    await editor.fill('python edited target');
    await waitForSavedDraft(pythonDraftKey, 'python', 'python edited target');
    page.once('dialog', dialog => dialog.accept());
    await chooseFile(pythonFile);
    await page.waitForFunction(expected => document.querySelector('#source-editor').value === expected, pythonSource);
    const otherExample = examples.find(item => item.id !== example.id);
    const offscreenPython = { ...pythonRecord, exampleId: otherExample.id, source: 'print("loaded from an offscreen draft")\n' };
    const offscreenFile = path.join(out, 'portable-python-offscreen.json');
    await fs.writeFile(offscreenFile, `${JSON.stringify(offscreenPython)}\n`);
    touchedExamples.add(otherExample.id);
    await page.locator('#example-select').selectOption(otherExample.id);
    await page.locator('#language-select').selectOption('rust');
    await chooseFile(offscreenFile);
    await page.waitForFunction(({ exampleId, source }) => document.querySelector('#example-select').value === exampleId
      && document.querySelector('#language-select').value === 'python'
      && document.querySelector('#source-editor').value === source,
    { exampleId: otherExample.id, source: offscreenPython.source });
    assert.equal(await page.locator('#entrypoint-control').isHidden(), true, 'offscreen Python load must activate the Python editor');
    reportResult.python = { roundTripSchema: pythonRecord.schema, sourceBytes: Buffer.byteLength(pythonRecord.source), loaded: true, offscreenActivated: true };

    const thirdExample = examples.find(item => item.id !== example.id && item.id !== otherExample.id);
    touchedExamples.add(thirdExample.id);
    const malformedRustKey = `blr-playground-rust-draft-v2:${thirdExample.id}`;
    malformedRustExampleId = thirdExample.id;
    const malformedRustValue = '{malformed stored Rust draft';
    await page.evaluate(({ key, value }) => localStorage.setItem(key, value), { key: malformedRustKey, value: malformedRustValue });
    await page.locator('#example-select').selectOption(thirdExample.id);
    await page.locator('#language-select').selectOption('rust');
    const malformedOffscreen = {
      schema: 'blr-playground-draft-v1', exampleId: thirdExample.id, language: 'rust',
      source: 'fn main() { /* accepted in-tab only */ }', entryPoint: 'main',
    };
    const malformedOffscreenFile = path.join(out, 'portable-malformed-target.json');
    await fs.writeFile(malformedOffscreenFile, `${JSON.stringify(malformedOffscreen)}\n`);
    await chooseFile(malformedOffscreenFile);
    await page.waitForFunction(({ exampleId, source }) => document.querySelector('#example-select').value === exampleId
      && document.querySelector('#language-select').value === 'rust'
      && document.querySelector('#source-editor').value === source,
    { exampleId: thirdExample.id, source: malformedOffscreen.source });
    assert.equal(await page.locator('#entrypoint-select').inputValue(), 'main');
    assert.equal(await page.evaluate(key => localStorage.getItem(key), malformedRustKey), malformedRustValue,
      'loading over malformed unvisited storage must preserve its bytes');
    assert.match(await page.locator('#draft-status').innerText(), /^Draft loaded in this tab · malformed saved Rust draft left unchanged ·/,
      'loading over malformed unvisited storage must explain that the imported draft is tab-only');
    reportResult.rejection.malformedUnvisitedPreserved = true;

    await page.locator('#example-select').selectOption(example.id);
    await page.locator('#language-select').selectOption('rust');
    assert.equal(await editor.inputValue(), maxRustSource, 'switching example and language must restore the independent Rust draft');
    await page.locator('#example-select').selectOption(otherExample.id);
    await page.locator('#language-select').selectOption('python');
    assert.equal(await editor.inputValue(), offscreenPython.source, 'switching back must restore the imported offscreen Python draft');
    await page.locator('#example-select').selectOption(thirdExample.id);
    assert.notEqual(await editor.inputValue(), maxRustSource, 'switching to a third example must select that example’s own draft');
    reportResult.switching = { languagesIndependent: true, examplesIndependent: true };

    await page.locator('#language-select').selectOption('rust');
    await editor.focus();
    await page.keyboard.press('Shift+Tab');
    const rustPrevious = await page.evaluate(() => document.activeElement?.id);
    assert.equal(rustPrevious, 'entrypoint-select', 'Shift+Tab from Rust source must focus its entrypoint selector');
    await page.locator('#language-select').selectOption('python');
    await editor.focus();
    await page.keyboard.press('Shift+Tab');
    const pythonPrevious = await page.evaluate(() => document.activeElement?.id);
    assert.equal(pythonPrevious, 'language-select', 'Shift+Tab from Python source must focus its language selector');
    reportResult.keyboard = { rustSourcePrevious: rustPrevious, pythonSourcePrevious: pythonPrevious };
  } finally {
    if (malformedRustExampleId) {
      await page.locator('#example-select').selectOption(malformedRustExampleId);
      await page.locator('#language-select').selectOption('rust');
      await page.locator('#reset-button').click();
      const malformedRustKey = `blr-playground-rust-draft-v2:${malformedRustExampleId}`;
      assert.equal(await page.evaluate(key => localStorage.getItem(key), malformedRustKey), null,
        'Reset must clear malformed-storage protection before acceptance state restoration');
      const persistenceProbe = 'fn main() { /* acceptance persistence probe */ }';
      await editor.fill(persistenceProbe);
      await waitForSavedDraft(malformedRustKey, 'rust', persistenceProbe);
      await page.locator('#reset-button').click();
      assert.equal(await page.evaluate(key => localStorage.getItem(key), malformedRustKey), null,
        'Reset must clear the post-protection persistence probe');
      reportResult.rejection.protectionResetAndPersistenceProved = true;
    }
    for (const id of touchedExamples) {
      const exampleState = examples.find(item => item.id === id);
      await page.locator('#example-select').selectOption(id);
      await page.locator('#language-select').selectOption('rust');
      const rustStored = original.keys[`blr-playground-rust-draft-v2:${id}`];
      const legacyStored = original.keys[`blr-playground-draft-v1:${id}`];
      let rustSource = exampleState.source;
      let rustEntryPoint = exampleState.rustEntryPoint ?? 'scene';
      try {
        const parsed = JSON.parse(rustStored);
        if (parsed?.schema === 'blr-rust-draft-v2' && typeof parsed.source === 'string'
          && ['scene', 'main'].includes(parsed.entryPoint)) {
          rustSource = parsed.source;
          rustEntryPoint = parsed.entryPoint;
        } else if (legacyStored !== null) {
          rustSource = legacyStored;
          rustEntryPoint = 'main';
        }
      } catch {
        if (legacyStored !== null) { rustSource = legacyStored; rustEntryPoint = 'main'; }
      }
      await page.locator('#entrypoint-select').selectOption(rustEntryPoint);
      await editor.fill(rustSource);
      await page.locator('#language-select').selectOption('python');
      const pythonStored = original.keys[`blr-playground-python-draft-v1:${id}`];
      await editor.fill(pythonStored ?? exampleState.pythonSource);
    }
    await page.locator('#example-select').selectOption(original.example);
    await page.locator('#language-select').selectOption(original.language);
    if (original.language === 'rust') await page.locator('#entrypoint-select').selectOption(original.entryPoint);
    await page.locator('#draft-status').evaluate(element => { element.textContent = 'Restoring acceptance state'; });
    await editor.fill(original.source);
    const originalRustStored = original.keys[`blr-playground-rust-draft-v2:${original.example}`];
    let originalRustMalformed = false;
    if (originalRustStored !== null) {
      try {
        const parsed = JSON.parse(originalRustStored);
        originalRustMalformed = parsed?.schema !== 'blr-rust-draft-v2' || typeof parsed.source !== 'string'
          || !['scene', 'main'].includes(parsed.entryPoint);
      } catch { originalRustMalformed = true; }
    }
    await page.waitForFunction(malformed => {
      const status = document.querySelector('#draft-status').textContent;
      return malformed
        ? status === 'Saved Rust draft is malformed; changes stay in this tab until reset'
        : status === 'Draft saved in this browser';
    }, original.language === 'rust' && originalRustMalformed);
    await page.locator('#draft-file-input').setInputFiles([]);
    await page.evaluate(values => {
      for (const [key, value] of Object.entries(values)) {
        if (value === null) localStorage.removeItem(key);
        else localStorage.setItem(key, value);
      }
    }, original.keys);
  }
  report.portableDraftAcceptance = reportResult;
  return reportResult;
}

export async function assertSettledPreviewTheme(page, report) {
  const originalHash = await page.evaluate(() => location.hash);
  const originalTheme = await page.evaluate(() => window.demoTheme?.());
  const previews = [];
  try {
    for (const theme of ['light', 'dark']) {
      await setHashTheme(page, theme);
      const hasViewer = await page.evaluate(async () => {
        const viewer = document.querySelector('#glb-preview-host model-viewer');
        if (!viewer) return false;
        if (viewer.updateComplete) await viewer.updateComplete;
        return true;
      });
      assert.ok(hasViewer, 'settled GLB preview must exist before theme background checks');
      await page.waitForFunction(() => {
        const host = document.querySelector('#preview-host');
        if (!host) return false;
        const style = getComputedStyle(host);
        void style.backgroundColor;
        void style.color;
        return !host.getAnimations().some(animation => animation instanceof CSSTransition
          && ['background-color', 'color'].includes(animation.transitionProperty)
          && (animation.pending || animation.playState === 'running'));
      }, undefined, { timeout: 5000, polling: 'raf' });
      const styles = await page.evaluate(() => {
        const viewer = document.querySelector('#glb-preview-host model-viewer');
        const style = element => ({
          background: getComputedStyle(element).backgroundColor,
          token: getComputedStyle(element).getPropertyValue('--demo-bg').trim(),
        });
        const canvases = [...(viewer.shadowRoot?.querySelectorAll('canvas') ?? [])]
          .map(canvas => getComputedStyle(canvas).backgroundColor);
        return {
          host: style(document.querySelector('#preview-host')),
          preview: style(document.querySelector('#glb-preview-host')),
          viewer: style(viewer),
          canvases,
        };
      });
      const expected = theme === 'dark' ? 'rgb(31, 31, 31)' : 'rgb(255, 255, 255)';
      assert.equal(styles.host.background, expected, `${theme} preview frame background must follow the kit token`);
      assert.equal(styles.host.token, theme === 'dark' ? '#1f1f1f' : '#ffffff');
      assert.equal(styles.preview.background, 'rgba(0, 0, 0, 0)', `${theme} GLB host must reveal the themed parent surface`);
      assert.equal(styles.viewer.background, 'rgba(0, 0, 0, 0)', 'model-viewer surface must remain transparent over the themed host');
      assert.ok(styles.canvases.length > 0, `${theme} settled model-viewer must expose its canvas surface`);
      assert.ok(styles.canvases.every(background => background === 'rgba(0, 0, 0, 0)'),
        `${theme} model-viewer canvas must remain clear over the themed parent surface`);
      previews.push({ theme, ...styles });
    }
    const result = { backgrounds: previews, gpuOutputAsserted: false };
    report.settledPreviewTheme = result;
    return result;
  } finally {
    if (originalHash) await page.evaluate(hash => { location.hash = hash; }, originalHash.slice(1));
    else await page.evaluate(() => { location.hash = ''; });
    await page.waitForFunction(hash => location.hash === hash, originalHash);
    await page.waitForFunction(theme => window.demoTheme?.() === theme, originalTheme);
  }
}
