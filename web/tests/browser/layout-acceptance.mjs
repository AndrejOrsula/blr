import assert from 'node:assert/strict';
import path from 'node:path';

async function setHashTheme(page, theme) {
  await page.evaluate(value => { location.hash = value; }, theme);
  await page.waitForFunction(value => document.documentElement.dataset.theme === value
    && window.demoTheme?.() === value, theme);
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
  }));
  assert.equal(metrics.width, viewport.width);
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
  await page.screenshot({ path: path.join(out, `layout-${name}.png`), fullPage: true });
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
      return {
        editor: editor && !editor.disabled && editor.getAttribute('aria-label'),
        run: run && !run.disabled && run.innerText,
        example: example && !example.disabled && example.getAttribute('aria-label'),
        language: language && !language.disabled && language.getAttribute('aria-label'),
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
    await setHashTheme(page, 'dark');
    result.themes.push({ step: 'hash-dark', ...(await page.evaluate(() => ({ hash: location.hash, theme: window.demoTheme?.() }))) });
    assert.ok(await page.evaluate(() => window.__blrLayoutThemeEvents.includes('dark')),
      'hash change must dispatch demo-theme for dark mode');
    await setHashTheme(page, 'light');
    result.themes.push({ step: 'hash-light', ...(await page.evaluate(() => ({ hash: location.hash, theme: window.demoTheme?.() }))) });
    assert.ok(await page.evaluate(() => window.__blrLayoutThemeEvents.includes('light')),
      'dark-to-light hash change must dispatch demo-theme for light mode');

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

    await page.evaluate(() => { location.hash = ''; });
    await page.waitForFunction(() => !document.documentElement.hasAttribute('data-theme'));
    await page.emulateMedia({ colorScheme: 'dark' });
    await page.waitForFunction(() => matchMedia('(prefers-color-scheme: dark)').matches
      && window.demoTheme?.() === 'dark');
    await page.emulateMedia({ colorScheme: 'light' });
    await page.waitForFunction(() => !matchMedia('(prefers-color-scheme: dark)').matches
      && window.demoTheme?.() === 'light');
    const systemEvents = await page.evaluate(() => window.__blrLayoutThemeEvents.slice());
    assert.ok(systemEvents.includes('dark') && systemEvents.includes('light'),
      'system preference changes must dispatch demo-theme for both schemes');
    result.themes.push({ step: 'system-follow', mediaDark: false, theme: 'light', events: systemEvents });
    report.layoutAcceptance = result;
    return result;
  } finally {
    await page.emulateMedia({ colorScheme: original.mediaDark ? 'dark' : 'light' });
    if (original.hash) await page.evaluate(hash => { location.hash = hash; }, original.hash.slice(1));
    else await page.evaluate(() => { location.hash = ''; });
    await page.waitForFunction(hash => location.hash === hash, original.hash);
    if (original.hash === '#light' || original.hash === '#dark') {
      await page.waitForFunction(theme => window.demoTheme?.() === theme, original.hash.slice(1));
    } else if (!original.hash) {
      await page.waitForFunction(() => !document.documentElement.hasAttribute('data-theme')
        && window.demoTheme?.() === (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'));
    }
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

export async function assertSettledPreviewTheme(page, report) {
  const originalHash = await page.evaluate(() => location.hash);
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
    if (!originalHash) await page.waitForFunction(() => !document.documentElement.hasAttribute('data-theme'));
  }
}
