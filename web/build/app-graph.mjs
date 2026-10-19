import { createHash } from 'node:crypto';
import { parse as parseJavaScript } from 'acorn';
import { parse as parseHtml } from 'parse5';

export const APP_GRAPH_ALGORITHM = 'blr-app-graph-v1';
export const APP_REVISION_PARAMETER = 'blr_app';
const HASH = /^[a-f0-9]{64}$/;
const CODE_PATH = /\.(?:js|html|css)$/i;
const OPAQUE_VENDOR_WORKERS = 'vendor/model-viewer.min.js';
const DEMO_KIT_THEME_PATH = 'demo-kit/theme.js';
// Canonical identities from portfolio-content/static/demo-kit/v1 and static media; the lock check
// also ties theme.js and tokens.css to the manifest recorded in the assets lock (demo-kit.mjs).
const DEMO_KIT_THEME_SHA256 = 'f4fbec7f0ac721f498451ed395ae8d8d553711e0731e99313b750146879bbc3f';
const DEMO_KIT_TOKENS_PATH = 'demo-kit/tokens.css';
const DEMO_KIT_TOKENS_SHA256 = 'ce241c3377d7c6803a9489c1c2b035af7e855caabfdb69a70b0d5bae2688d5d2';
const DEMO_KIT_LOCAL_FONT_CSS_PATH = 'demo-kit/local-font.css';
const DEMO_KIT_LOCAL_FONT_CSS = "@font-face {\n    font-family: 'Inter Demo';\n    src: url('./Inter4.woff2') format('woff2');\n    font-weight: 100 900;\n    font-display: swap;\n}\n";
const DEMO_KIT_LOCAL_FONT_CSS_SHA256 = '0cd0e57ff8ba0298ce74ef9808a5f0c59044cdcbfc9a062e5bfc93aa646eb068';
const DEMO_KIT_FONT_PATH = 'demo-kit/Inter4.woff2';
const DEMO_KIT_FONT_SHA256 = '90db58a72bb3f1db0fa52b78ea9db30932153807159b78453e664e99f1ded8d8';
const DEMO_KIT_FAVICON_PATH = 'demo-kit/favicon.svg';
const DEMO_KIT_FAVICON_SHA256 = '5fccdcf14eaa7c599744a2b7b2152a6b71b18344cd7f7c1c1f715c7de15b3c38';
// This audited bootstrap owns the sole stable service-worker URL edge.
const OPAQUE_ISOLATION_PATH = 'isolation.js';
const OPAQUE_ISOLATION_SHA256 = '81c8035b48734e09f05cb26bdc6d0fd0739adfb07dc4eba6cecc6bfd6c7cb4d1';

function digest(bytes) { return createHash('sha256').update(bytes).digest('hex'); }
function compareText(left, right) { return left < right ? -1 : left > right ? 1 : 0; }

function literalString(node) {
  if (node?.type === 'Literal' && typeof node.value === 'string') return node.value;
  if (node?.type === 'TemplateLiteral' && node.expressions.length === 0 && node.quasis.length === 1) {
    return node.quasis[0].value.cooked ?? node.quasis[0].value.raw;
  }
  return undefined;
}

function isImportMetaUrl(node) {
  return node?.type === 'MemberExpression' && node.computed === false && node.property?.name === 'url'
    && node.object?.type === 'MetaProperty' && node.object.meta?.name === 'import' && node.object.property?.name === 'meta';
}

function newUrlLiteral(node) {
  if (node?.type !== 'NewExpression' || node.callee?.name !== 'URL' || node.arguments.length < 2
    || !isImportMetaUrl(node.arguments[1])) return undefined;
  const argument = node.arguments[0];
  const value = literalString(argument);
  return value === undefined ? undefined : { value, literal: argument };
}

function anyUrlLiteral(node) {
  if (node?.type !== 'NewExpression' || node.callee?.name !== 'URL' || node.arguments.length < 2) return undefined;
  const argument = node.arguments[0];
  const value = literalString(argument);
  return value === undefined ? undefined : { value, literal: argument };
}

function dynamicImportLiteral(node, from) {
  let source = node.source;
  if (source?.type === 'MemberExpression' && source.property?.name === 'href') source = source.object;
  const direct = literalString(source);
  if (direct !== undefined) return { value: direct, literal: source };
  const url = newUrlLiteral(source);
  if (url) return url;
  throw new Error(`unresolved dynamic import expression in ${from}`);
}

function walk(node, visit) {
  if (!node || typeof node !== 'object') return;
  if (typeof node.type === 'string') visit(node);
  for (const [key, value] of Object.entries(node)) {
    if (key === 'start' || key === 'end' || key === 'loc' || key === 'range') continue;
    if (Array.isArray(value)) for (const child of value) walk(child, visit);
    else if (value && typeof value === 'object') walk(value, visit);
  }
}

function walkWithParents(node, parent, grandparent, visit) {
  if (!node || typeof node !== 'object') return;
  if (typeof node.type === 'string') visit(node, parent, grandparent);
  for (const [key, value] of Object.entries(node)) {
    if (key === 'start' || key === 'end' || key === 'loc' || key === 'range') continue;
    if (Array.isArray(value)) for (const child of value) walkWithParents(child, node, parent, visit);
    else if (value && typeof value === 'object') walkWithParents(value, node, parent, visit);
  }
}

function localTarget(from, raw) {
  if (typeof raw !== 'string' || raw.length === 0 || raw.startsWith('?') || raw.startsWith('#')
    || raw.includes('\\') || /[\u0000-\u001f\u007f]/.test(raw) || /%(?:2f|5c)/i.test(raw)) {
    throw new Error(`unsafe application URL from ${from}: ${raw}`);
  }
  let url;
  try { url = new URL(raw, `https://blr.invalid/${from}`); }
  catch { throw new Error(`unsafe application URL from ${from}: ${raw}`); }
  if (url.origin !== 'https://blr.invalid' || raw.startsWith('//') || raw.startsWith('/')) {
    throw new Error(`external or absolute application URL from ${from}: ${raw}`);
  }
  const target = decodeURIComponent(url.pathname.slice(1));
  if (!target || target.split('/').some((part) => part === '.' || part === '..')) throw new Error(`unsafe application URL from ${from}: ${raw}`);
  return { target, query: url.search, hash: url.hash };
}

function versionUrl(raw, from, revision, expectedTarget) {
  const resolved = localTarget(from, raw);
  if (expectedTarget && resolved.target !== expectedTarget) throw new Error(`application URL target changed while parsing ${from}`);
  const url = new URL(raw, `https://blr.invalid/${from}`);
  url.searchParams.set(APP_REVISION_PARAMETER, revision);
  const path = raw.split(/[?#]/, 1)[0];
  return `${path}${url.search}${url.hash}`;
}

function cssEdges(text, from, pin) {
  if (from === DEMO_KIT_TOKENS_PATH) {
    if (pin.sha256 !== DEMO_KIT_TOKENS_SHA256) throw new Error(`pinned demo-kit tokens changed: ${from}`);
    // Preserve canonical source bytes; map only its pinned site-root font URL into this artifact.
    const sourceUrl = '/fonts/Inter4.woff2';
    const start = text.indexOf(sourceUrl);
    if (start < 0 || text.indexOf(sourceUrl, start + sourceUrl.length) !== -1) {
      throw new Error(`pinned demo-kit font URL changed: ${from}`);
    }
    return [{ raw: './Inter4.woff2', span: { start, end: start + sourceUrl.length }, kind: 'asset' }];
  }
  if (from === DEMO_KIT_LOCAL_FONT_CSS_PATH) {
    if (pin.sha256 !== DEMO_KIT_LOCAL_FONT_CSS_SHA256 || text !== DEMO_KIT_LOCAL_FONT_CSS) {
      throw new Error(`pinned local demo-kit font rule changed: ${from}`);
    }
    const raw = './Inter4.woff2';
    const start = text.indexOf(raw);
    return [{ raw, span: { start, end: start + raw.length }, kind: 'asset' }];
  }
  if (/@import\b/i.test(text)) throw new Error(`CSS @import edge unsupported in ${from}`);
  if (/url\s*\(/i.test(text)) throw new Error(`CSS url() edge unsupported in ${from}`);
  return [];
}

function validateDemoKitAsset(inputFiles, path, expectedSha256) {
  const entry = inputFiles.get(path);
  if (!entry) throw new Error(`missing pinned demo-kit asset: ${path}`);
  const bytes = Buffer.from(entry.bytes);
  if (!entry.pin || entry.pin.size !== bytes.length || entry.pin.sha256 !== expectedSha256 || digest(bytes) !== expectedSha256) {
    throw new Error(`pinned demo-kit asset mismatch: ${path}`);
  }
  if (entry.source !== `site:${path}`) throw new Error(`unexpected demo-kit asset source: ${path}`);
  return { path, size: bytes.length, sha256: expectedSha256 };
}

function eligibleFiles(inputFiles) {
  const eligible = new Map();
  for (const [path, entry] of inputFiles) {
    if (!CODE_PATH.test(path) || path === 'coi-serviceworker.js') continue;
    if (entry.source && !entry.source.startsWith('site:')) continue;
    const bytes = Buffer.from(entry.bytes);
    const text = bytes.toString('utf8');
    if (!Buffer.from(text, 'utf8').equals(bytes)) throw new Error(`application source is not valid UTF-8: ${path}`);
    const pin = entry.pin;
    if (!pin || !Number.isSafeInteger(pin.size) || pin.size !== bytes.length || !HASH.test(pin.sha256 ?? '') || digest(bytes) !== pin.sha256) {
      throw new Error(`application source pin mismatch: ${path}`);
    }
    if (path === OPAQUE_ISOLATION_PATH && (pin.sha256 !== OPAQUE_ISOLATION_SHA256 || digest(bytes) !== OPAQUE_ISOLATION_SHA256)) {
      throw new Error(`opaque isolation bootstrap changed; explicit review required: ${path}`);
    }
    const kitSha = path === DEMO_KIT_THEME_PATH ? DEMO_KIT_THEME_SHA256
      : path === DEMO_KIT_TOKENS_PATH ? DEMO_KIT_TOKENS_SHA256
        : path === DEMO_KIT_FAVICON_PATH ? DEMO_KIT_FAVICON_SHA256 : undefined;
    if (kitSha && pin.sha256 !== kitSha) throw new Error(`pinned demo-kit asset changed: ${path}`);
    eligible.set(path, { bytes, text, pin });
  }
  return eligible;
}

function sourceSpan(text, location, name) {
  const raw = text.slice(location.startOffset, location.endOffset);
  const match = new RegExp(`(?:^|\\s)${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, 'i').exec(raw);
  if (!match) throw new Error(`cannot locate ${name} value in HTML source`);
  const prefix = match[0].slice(0, match[0].indexOf(match[1] ?? match[2] ?? match[3]));
  const value = match[1] ?? match[2] ?? match[3];
  const start = location.startOffset + match.index + prefix.length;
  return { start, end: start + value.length };
}

function visitHtml(node, callback) {
  if (node.tagName) callback(node);
  for (const child of node.childNodes ?? []) visitHtml(child, callback);
  if (node.content) visitHtml(node.content, callback);
}

function staticPropertyName(node) {
  if (!node?.computed && node?.property?.type === 'Identifier') return node.property.name;
  if (node?.computed && node.property?.type === 'Literal' && typeof node.property.value === 'string') return node.property.value;
  return undefined;
}

function hasServiceWorkerRegistration(node) {
  let current = node;
  while (current?.type === 'ChainExpression') current = current.expression;
  if (current?.type !== 'CallExpression') return false;
  const callee = current.callee?.type === 'ChainExpression' ? current.callee.expression : current.callee;
  if (callee?.type !== 'MemberExpression' || staticPropertyName(callee) !== 'register') return false;
  let object = callee.object;
  let dynamicNavigatorLookup = false;
  while (object?.type === 'ChainExpression') object = object.expression;
  while (object?.type === 'MemberExpression') {
    if (staticPropertyName(object) === 'serviceWorker') return true;
    if (object.computed && staticPropertyName(object) === undefined) dynamicNavigatorLookup = true;
    object = object.object?.type === 'ChainExpression' ? object.object.expression : object.object;
  }
  return object?.type === 'Identifier' && (object.name === 'serviceWorker' || object.name === 'navigator' && dynamicNavigatorLookup);
}

function hasServiceWorkerAccess(node) {
  return node.type === 'MemberExpression' && staticPropertyName(node) === 'serviceWorker';
}

function escapesNavigator(node, parent, grandparent) {
  if (node.type === 'MemberExpression' && staticPropertyName(node) === 'navigator'
    && ['globalThis', 'self', 'top', 'window'].includes(node.object?.name)) {
    return !(parent?.type === 'MemberExpression' && parent.object === node && staticPropertyName(parent) !== undefined);
  }
  if (node.type !== 'Identifier' || node.name !== 'navigator') return false;
  if (parent?.type === 'UnaryExpression' && parent.operator === 'typeof' && parent.argument === node) return false;
  if (parent?.type === 'MemberExpression' && parent.object === node) {
    return parent.computed && staticPropertyName(parent) === undefined;
  }
  if (parent?.type === 'MemberExpression' && parent.property === node) {
    return !(grandparent?.type === 'MemberExpression' && grandparent.object === parent
      && staticPropertyName(grandparent) !== undefined);
  }
  return true;
}

function htmlEdges(from, text) {
  const document = parseHtml(text, { sourceCodeLocationInfo: true, onParseError(error) { throw new Error(`invalid HTML ${from}: ${error.code}`); } });
  const edges = [];
  visitHtml(document, (node) => {
    const tag = node.tagName;
    const attrs = Object.fromEntries((node.attrs ?? []).map((attr) => [attr.name.toLowerCase(), attr.value]));
    const locations = node.sourceCodeLocation?.attrs ?? {};
    if (tag === 'script' && Object.hasOwn(attrs, 'src')) {
      if (attrs.type && !['module', 'text/javascript', 'application/javascript'].includes(attrs.type.toLowerCase())) return;
      if (!locations.src) throw new Error(`unclassified script source in ${from}`);
      edges.push({ raw: attrs.src, span: sourceSpan(text, locations.src, 'src'), kind: 'script' });
    }
    if (tag === 'link' && Object.hasOwn(attrs, 'href')) {
      const rel = (attrs.rel ?? '').toLowerCase().split(/\s+/);
      const style = rel.includes('stylesheet');
      const module = rel.includes('modulepreload') || rel.includes('preload') && attrs.as?.toLowerCase() === 'script';
      if (style || module) {
        if (!locations.href) throw new Error(`unclassified ${style ? 'stylesheet' : 'module'} source in ${from}`);
        edges.push({ raw: attrs.href, span: sourceSpan(text, locations.href, 'href'), kind: style ? 'stylesheet' : 'module' });
      }
    }
    if (tag === 'iframe' && Object.hasOwn(attrs, 'src')) {
      if (!locations.src) throw new Error(`unclassified frame source in ${from}`);
      edges.push({ raw: attrs.src, span: sourceSpan(text, locations.src, 'src'), kind: 'frame' });
    }
  });
  return edges;
}

function javascriptEdges(from, text) {
  let program;
  try { program = parseJavaScript(text, { ecmaVersion: 'latest', sourceType: 'module', allowHashBang: true }); }
  catch (error) { throw new Error(`invalid JavaScript ${from}: ${error.message}`); }
  if (from !== OPAQUE_ISOLATION_PATH) walkWithParents(program, undefined, undefined, (node, parent, grandparent) => {
    if (hasServiceWorkerRegistration(node) || hasServiceWorkerAccess(node) || escapesNavigator(node, parent, grandparent)
      || node.type === 'Property' && staticPropertyName({ computed: node.computed, property: node.key }) === 'serviceWorker') {
      throw new Error(`service-worker registration is restricted to the pinned isolation bootstrap: ${from}`);
    }
  });
  const edges = [];
  walk(program, (node) => {
    if ((node.type === 'ImportDeclaration' || node.type === 'ExportNamedDeclaration' || node.type === 'ExportAllDeclaration') && node.source) {
      const raw = literalString(node.source);
      if (raw === undefined) throw new Error(`unresolved module edge in ${from}`);
      edges.push({ raw, span: { start: node.source.start, end: node.source.end }, kind: 'module' });
    } else if (node.type === 'ImportExpression') {
      if (from === OPAQUE_VENDOR_WORKERS && node.source?.type === 'MemberExpression'
        && node.source.object?.type === 'ThisExpression' && node.source.property?.name === 'lottieLoaderUrl') {
        // model-viewer exposes this separately configured optional CDN loader; it is not a local graph URL.
        return;
      }
      const source = dynamicImportLiteral(node, from);
      if (!source.literal) throw new Error(`unresolved dynamic import URL span in ${from}`);
      edges.push({ raw: source.value, span: { start: source.literal.start, end: source.literal.end }, kind: 'module' });
    }
    if (node.type === 'NewExpression' && ['Worker', 'SharedWorker'].includes(node.callee?.name)) {
      const target = newUrlLiteral(node.arguments[0]);
      if (!target || !target.literal) {
        const blobWorker = from === OPAQUE_VENDOR_WORKERS && node.callee.name === 'Worker'
          && (node.arguments[0]?.type === 'Identifier' && node.arguments[0].name === 't'
            || node.arguments[0]?.type === 'MemberExpression' && node.arguments[0].object?.type === 'ThisExpression'
              && node.arguments[0].property?.name === 'workerSourceURL');
        // The locked model-viewer bundle builds these worker programs from inline source via Blob URLs.
        // Their code is covered by the bundle pin and bundle graph revision; no local worker URL exists.
        if (blobWorker) return;
        throw new Error(`unresolved ${node.callee.name} URL in ${from}`);
      }
      edges.push({ raw: target.value, span: { start: target.literal.start, end: target.literal.end }, kind: 'worker' });
    }
    if (node.type === 'NewExpression' && node.callee?.name === 'URL' && node.arguments.length >= 2) {
      const target = anyUrlLiteral(node);
      const raw = target?.value;
      const pinnedRuntimeLoader = ['runtime-frame.js', 'gui-frame.js'].includes(from) && raw === 'blender.js'
        && node.arguments[1]?.type === 'Identifier' && node.arguments[1].name === 'runtimeRoot';
      if (pinnedRuntimeLoader) return;
      if (raw && /\.html(?:[?#]|$)/i.test(raw)) {
        if (!target.literal) throw new Error(`unresolved frame URL in ${from}`);
        edges.push({ raw, span: { start: target.literal.start, end: target.literal.end }, kind: 'frame' });
      } else if (raw && /\.js(?:[?#]|$)/i.test(raw)) {
        // Static module and worker edges are collected at their owning syntax nodes.
        if (!edges.some((edge) => edge.span.start === (target?.literal?.start ?? -1))) throw new Error(`unclassified local JavaScript URL in ${from}`);
      }
    }
  });
  return edges;
}

export function transformApplicationGraph(inputFiles) {
  if (!(inputFiles instanceof Map)) throw new TypeError('application graph input must be a Map');
  const hasDemoKit = [DEMO_KIT_THEME_PATH, DEMO_KIT_TOKENS_PATH, DEMO_KIT_LOCAL_FONT_CSS_PATH]
    .some((path) => inputFiles.has(path));
  const kitAssets = hasDemoKit ? [
    validateDemoKitAsset(inputFiles, DEMO_KIT_FONT_PATH, DEMO_KIT_FONT_SHA256),
    validateDemoKitAsset(inputFiles, DEMO_KIT_FAVICON_PATH, DEMO_KIT_FAVICON_SHA256),
  ] : [];
  if (hasDemoKit) {
    for (const path of [DEMO_KIT_THEME_PATH, DEMO_KIT_TOKENS_PATH, DEMO_KIT_LOCAL_FONT_CSS_PATH]) {
      if (!inputFiles.has(path)) throw new Error(`missing pinned demo-kit source: ${path}`);
      if (inputFiles.get(path).source !== `site:${path}`) throw new Error(`unexpected demo-kit source identity: ${path}`);
    }
  }
  const nodes = eligibleFiles(inputFiles);
  const canonical = [...nodes].map(([path, node]) => ({ path, size: node.pin.size, sha256: node.pin.sha256 }))
    .sort((a, b) => compareText(a.path, b.path));
  canonical.push(...kitAssets);
  canonical.sort((a, b) => compareText(a.path, b.path));
  const sourceDigest = digest(Buffer.from(JSON.stringify({ algorithm: APP_GRAPH_ALGORITHM, sources: canonical })));
  const revision = sourceDigest;
  const rewrites = new Map();
  const edges = [];
  for (const [from, node] of nodes) {
    const found = from.endsWith('.css') ? cssEdges(node.text, from, node.pin)
      : from === DEMO_KIT_THEME_PATH || from === DEMO_KIT_FAVICON_PATH ? []
        : from === OPAQUE_ISOLATION_PATH ? [] : from.endsWith('.js') ? javascriptEdges(from, node.text)
          : from.endsWith('.html') ? htmlEdges(from, node.text) : [];
    const edits = [];
    for (const edge of found) {
      const resolved = localTarget(from, edge.raw);
      if (!nodes.has(resolved.target) && resolved.target !== DEMO_KIT_FONT_PATH) throw new Error(`unresolved application edge ${from} -> ${resolved.target}`);
      const rewritten = versionUrl(edge.raw, from, revision, resolved.target);
      edits.push({ ...edge.span, value: rewritten });
      edges.push({ from, to: resolved.target, kind: edge.kind });
    }
    edits.sort((a, b) => b.start - a.start);
    let output = node.text;
    let lastStart = Infinity;
    for (const edit of edits) {
      if (edit.end > lastStart) throw new Error(`overlapping application URL spans in ${from}`);
      const original = output.slice(edit.start, edit.end);
      const value = from.endsWith('.html') || from.endsWith('.css') ? edit.value : JSON.stringify(edit.value);
      output = `${output.slice(0, edit.start)}${value}${output.slice(edit.end)}`;
      lastStart = edit.start;
      if (!original) throw new Error(`empty application URL span in ${from}`);
    }
    rewrites.set(from, Buffer.from(output));
  }
  edges.sort((a, b) => compareText(a.from, b.from) || compareText(a.to, b.to) || compareText(a.kind, b.kind));
  const files = new Map([...inputFiles].map(([path, entry]) => [path, Buffer.from(entry.bytes)]));
  for (const [path, bytes] of rewrites) files.set(path, bytes);
  return { algorithm: APP_GRAPH_ALGORITHM, revision, sourceDigest, nodes: canonical, edges, files };
}
