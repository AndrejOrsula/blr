import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { transformApplicationGraph } from '../build/app-graph.mjs';

const pin = (text) => ({ size: Buffer.byteLength(text), sha256: createHash('sha256').update(text).digest('hex') });
const pinBytes = (bytes) => ({ size: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') });
const graph = (overrides = {}) => new Map(Object.entries({
  'index.html': '<!doctype html><script type="module" src="./main.js"></script>',
  'main.js': 'import { leaf } from "./leaf.js?x=1#part"; export { leaf };',
  'leaf.js': 'export const leaf = 1;',
  'app.css': 'body { color: red; }',
  ...overrides,
}).map(([path, text]) => [path, { bytes: Buffer.from(text), pin: pin(text) }]));

test('versions syntax edges while preserving all non-URL source bytes', () => {
  const input = graph({
    'main.js': '/* import "./fake.js" */\nconst text = "./fake.js";\nimport { leaf } from "./leaf.js?x=1#part";\nexport { leaf };\nconst worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });',
    'worker.js': 'import "./leaf.js";',
  });
  const result = transformApplicationGraph(input);
  assert.equal(result.revision.length, 64);
  const main = result.files.get('main.js').toString();
  assert.match(main, /\.\/leaf\.js\?x=1&blr_app=[a-f0-9]{64}#part/);
  assert.match(main, /new URL\("\.\/worker\.js\?blr_app=[a-f0-9]{64}", import\.meta\.url\)/);
  assert.match(main, /\/\* import "\.\/fake\.js" \*\//);
  assert.match(main, /const text = "\.\/fake\.js";/);
});

test('versions literal template imports and rejects external origins', () => {
  const result = transformApplicationGraph(graph({ 'main.js': 'await import(`./leaf.js`);' }));
  assert.match(result.files.get('main.js').toString(), new RegExp(`\\.\\/leaf\\.js\\?blr_app=${result.revision}`));
  assert.throws(() => transformApplicationGraph(graph({ 'main.js': 'import "https://cdn.invalid/module.js";' })), /external|absolute application URL/i);
});

test('revision changes after leaf mutation and preserves cycles', () => {
  const first = graph({ 'leaf.js': 'import "./main.js"; export const leaf = 1;' });
  const before = transformApplicationGraph(first);
  first.set('leaf.js', { bytes: Buffer.from('import "./main.js"; export const leaf = 2;'), pin: pin('import "./main.js"; export const leaf = 2;') });
  const after = transformApplicationGraph(first);
  assert.notEqual(before.revision, after.revision);
  assert.notEqual(before.files.get('main.js').toString(), after.files.get('main.js').toString());
  assert.match(after.files.get('index.html').toString(), new RegExp(after.revision));
});

test('rejects unresolved application edges and CSS dependencies', () => {
  assert.throws(() => transformApplicationGraph(graph({ 'main.js': 'import "./missing.js";' })), /missing|unresolved/i);
  assert.throws(() => transformApplicationGraph(graph({ 'main.js': 'import(path);' })), /dynamic import/i);
  assert.throws(() => transformApplicationGraph(graph({ 'main.js': 'new Worker(workerPath);' })), /unresolved Worker URL/i);
  assert.throws(() => transformApplicationGraph(graph({ 'main.js': 'new URL("./leaf.js", location.href);' })), /unclassified local JavaScript URL/i);
  assert.throws(() => transformApplicationGraph(graph({
    'index.html': '<!doctype html><script type="module" src="https://cdn.invalid/main.js"></script>',
  })), /external|absolute application URL/i);
  assert.throws(() => transformApplicationGraph(graph({
    'main.js': 'navigator.serviceWorker.register(new URL("./coi-serviceworker.js?v=2", import.meta.url));',
  })), /service-worker registration is restricted/i);
  assert.throws(() => transformApplicationGraph(graph({ 'app.css': 'a { background: url("./x.png"); }' })), /CSS.*url|url.*CSS/i);
  assert.throws(() => transformApplicationGraph(graph({ 'app.css': '@import "./other.css";' })), /CSS @import/i);
});

test('accepts only the pinned demo-kit assets and local font edge', async () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
  const kitPaths = ['demo-kit/theme.js', 'demo-kit/tokens.css', 'demo-kit/local-font.css', 'demo-kit/Inter4.woff2', 'demo-kit/favicon.svg'];
  const input = graph();
  for (const kitPath of kitPaths) {
    const bytes = await readFile(path.join(root, 'web/site', kitPath));
    input.set(kitPath, { bytes, pin: pinBytes(bytes), source: `site:${kitPath}` });
  }
  const result = transformApplicationGraph(input);
  assert.ok(result.nodes.some((node) => node.path === 'demo-kit/Inter4.woff2'
    && node.sha256 === '90db58a72bb3f1db0fa52b78ea9db30932153807159b78453e664e99f1ded8d8'));
  assert.ok(result.nodes.some((node) => node.path === 'demo-kit/favicon.svg'
    && node.sha256 === '5fccdcf14eaa7c599744a2b7b2152a6b71b18344cd7f7c1c1f715c7de15b3c38'));
  assert.deepEqual(input.get('demo-kit/tokens.css').bytes, await readFile(path.join(root, 'web/site/demo-kit/tokens.css')));
  const tokensCss = result.files.get('demo-kit/tokens.css').toString();
  assert.ok(tokensCss.includes(`url('./Inter4.woff2?blr_app=${result.revision}') format('woff2')`));
  assert.doesNotMatch(tokensCss, /url\('\/fonts\/Inter4\.woff2'\)/);
  const localFontCss = result.files.get('demo-kit/local-font.css').toString();
  assert.ok(localFontCss.includes(`url('./Inter4.woff2?blr_app=${result.revision}') format('woff2')`));
  assert.doesNotMatch(localFontCss, /url\(['"]["']\.\/Inter4/);
  assert.deepEqual(result.files.get('demo-kit/Inter4.woff2'), input.get('demo-kit/Inter4.woff2').bytes);
  assert.equal(result.edges.filter((edge) => edge.to === 'demo-kit/Inter4.woff2' && edge.kind === 'asset').length, 2);

  const changedTokens = new Map(input);
  const tokenBytes = Buffer.from(input.get('demo-kit/tokens.css').bytes);
  tokenBytes[0] ^= 1;
  changedTokens.set('demo-kit/tokens.css', { bytes: tokenBytes, pin: pinBytes(tokenBytes), source: 'site:demo-kit/tokens.css' });
  assert.throws(() => transformApplicationGraph(changedTokens), /pinned demo-kit asset changed/i);

  const extraUrl = new Map(input);
  const extraCss = Buffer.from(`${input.get('demo-kit/local-font.css').bytes}a { background: url('./other.png'); }`);
  extraUrl.set('demo-kit/local-font.css', { bytes: extraCss, pin: pinBytes(extraCss), source: 'site:demo-kit/local-font.css' });
  assert.throws(() => transformApplicationGraph(extraUrl), /pinned local demo-kit font rule changed/i);

  const missingFont = new Map(input);
  missingFont.delete('demo-kit/Inter4.woff2');
  assert.throws(() => transformApplicationGraph(missingFont), /missing pinned demo-kit asset/i);

  const wrongFont = new Map(input);
  const fontBytes = Buffer.from(input.get('demo-kit/Inter4.woff2').bytes);
  fontBytes[0] ^= 1;
  wrongFont.set('demo-kit/Inter4.woff2', { bytes: fontBytes, pin: pinBytes(fontBytes), source: 'site:demo-kit/Inter4.woff2' });
  assert.throws(() => transformApplicationGraph(wrongFont), /pinned demo-kit asset mismatch/i);

  const escapingFont = new Map(input);
  const escapeCss = Buffer.from(input.get('demo-kit/local-font.css').bytes.toString().replace('./Inter4.woff2', '../../index.html'));
  escapingFont.set('demo-kit/local-font.css', { bytes: escapeCss, pin: pinBytes(escapeCss), source: 'site:demo-kit/local-font.css' });
  assert.throws(() => transformApplicationGraph(escapingFont), /pinned local demo-kit font rule changed/i);
});

test('keeps the service-worker identity stable and versions HTML code edges', () => {
  const input = graph({
    'index.html': '<!doctype html><link rel="stylesheet" href="./app.css?v=1#style"><script type="module" src="./main.js?run=2#entry"></script>',
    'coi-serviceworker.js': 'self.addEventListener("fetch", () => {});',
  });
  const result = transformApplicationGraph(input);
  assert.equal(result.nodes.some((node) => node.path === 'coi-serviceworker.js'), false);
  assert.equal(result.edges.some((edge) => edge.to === 'coi-serviceworker.js'), false);
  assert.equal(result.files.get('coi-serviceworker.js').toString(), input.get('coi-serviceworker.js').bytes.toString());
  assert.match(result.files.get('index.html').toString(), new RegExp(`main\\.js\\?run=2&blr_app=${result.revision}#entry`));
  assert.match(result.files.get('index.html').toString(), new RegExp(`app\\.css\\?v=1&blr_app=${result.revision}#style`));
});

test('accepts only the exact pinned opaque isolation bootstrap and rejects registration elsewhere', async () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
  const lock = JSON.parse(await readFile(path.join(root, 'web/assets.lock.json'), 'utf8'));
  const entry = lock.files.find((item) => item.target === 'isolation.js');
  assert.equal(entry.sha256, '81c8035b48734e09f05cb26bdc6d0fd0739adfb07dc4eba6cecc6bfd6c7cb4d1');
  const bytes = await readFile(path.join(root, 'web/site', entry.source.slice('site:'.length)));
  const input = graph();
  input.set('isolation.js', { bytes, pin: { size: entry.size, sha256: entry.sha256 }, source: entry.source });
  const result = transformApplicationGraph(input);
  assert.ok(result.nodes.some((node) => node.path === 'isolation.js'));
  assert.deepEqual(result.files.get('isolation.js'), bytes);

  const mutated = Buffer.from(bytes);
  mutated[0] ^= 1;
  const stalePin = new Map(input);
  stalePin.set('isolation.js', { ...input.get('isolation.js'), bytes: mutated });
  assert.throws(() => transformApplicationGraph(stalePin), /source pin mismatch/i);
  const refreshedPin = new Map(input);
  refreshedPin.set('isolation.js', { bytes: mutated, pin: pin(mutated), source: entry.source });
  assert.throws(() => transformApplicationGraph(refreshedPin), /opaque isolation bootstrap changed/i);

  const forms = [
    'navigator.serviceWorker.register(sw.href);',
    'navigator["serviceWorker"].register(sw.href);',
    'navigator.serviceWorker["register"](new URL("./coi-serviceworker.js", import.meta.url));',
    'globalThis.navigator["serviceWorker"]["register"](new URL("./coi-serviceworker.js", import.meta.url));',
    'serviceWorker.register(sw.href);',
    'const container = navigator.serviceWorker; container.register(sw.href);',
    'const { serviceWorker: container } = navigator; container.register(sw.href);',
    'navigator[key].register(sw.href);',
    'const property = "service" + "Worker"; const container = navigator[property]; container.register("./coi-serviceworker.js");',
    'const container = navigator; container.serviceWorker.register("./coi-serviceworker.js");',
    'const container = globalThis["navigator"]; container.serviceWorker.register("./coi-serviceworker.js");',
  ];
  for (const code of forms) assert.throws(
    () => transformApplicationGraph(graph({ 'main.js': code })),
    /service-worker registration is restricted/i,
    code,
  );
});

test('transforms the complete source-pinned application graph', async () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
  const lock = JSON.parse(await readFile(path.join(root, 'web/assets.lock.json'), 'utf8'));
  const inputs = new Map();
  for (const entry of lock.files.filter((item) => item.source.startsWith('site:')
    && (/\.(?:js|html|css)$/i.test(item.target) || ['demo-kit/Inter4.woff2', 'demo-kit/favicon.svg'].includes(item.target)))) {
    const sourcePath = path.join(root, 'web/site', entry.source.slice('site:'.length));
    const bytes = await readFile(sourcePath);
    assert.equal(bytes.length, entry.size, `source size pin: ${entry.source}`);
    assert.equal(createHash('sha256').update(bytes).digest('hex'), entry.sha256, `source hash pin: ${entry.source}`);
    inputs.set(entry.target, { bytes, pin: { size: entry.size, sha256: entry.sha256 }, source: entry.source });
  }
  const result = transformApplicationGraph(inputs);
  assert.ok(result.nodes.some(node => node.path === 'syntax-highlight.js'));
  assert.ok(result.edges.some(edge => edge.from === 'app.js' && edge.to === 'syntax-highlight.js' && edge.kind === 'module'));
  assert.ok(result.files.get('app.js').toString().includes(`./syntax-highlight.js?blr_app=${result.revision}`));
  assert.ok(result.nodes.some((node) => node.path === 'protocol/validate.js'));
  assert.ok(result.nodes.some((node) => node.path.startsWith('compiler/browser-wasi-shim/dist/')));
  assert.ok(result.nodes.some((node) => node.path === 'compiler/brotli-dec-wasm/pkg/brotli_dec_wasm.js'));
  assert.ok(result.nodes.some((node) => node.path === 'vendor/model-viewer.min.js'));
  assert.ok(inputs.has('coi-serviceworker.js'));
  assert.equal(result.nodes.some((node) => node.path === 'coi-serviceworker.js'), false);
  assert.deepEqual(result.files.get('coi-serviceworker.js'), inputs.get('coi-serviceworker.js').bytes);
  assert.deepEqual(result.files.get('vendor/model-viewer.min.js'), inputs.get('vendor/model-viewer.min.js').bytes);
  assert.ok(result.edges.some((edge) => edge.kind === 'frame' && edge.to === 'runtime-frame.html'));
  assert.ok(result.edges.some((edge) => edge.kind === 'worker' && edge.to === 'compiler/decode-worker.js'));
});
