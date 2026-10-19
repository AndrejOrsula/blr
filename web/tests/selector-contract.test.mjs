import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import test from 'node:test';

// Fake-DOM UI tests return an element for every selector. This contract binds every selector the
// production modules query to the real markup they run against, so a renamed or removed control
// fails here even while those fakes keep passing.
const requireBuildTool = createRequire(new URL('../build/package.json', import.meta.url));
const { parse: parseJavaScript } = requireBuildTool('acorn');
const { parse: parseHtml } = requireBuildTool('parse5');

const site = name => new URL(`../site/${name}`, import.meta.url);
const read = name => readFile(site(name), 'utf8');

// Elements a module creates at runtime inside markup it queries, with the module that creates them.
const RUNTIME_CREATED = new Map([['model-viewer', 'scene-viewer.js']]);

function walk(node, visit, ancestors = []) {
  if (!node || typeof node.type !== 'string') return;
  visit(node, ancestors);
  const path = [...ancestors, node];
  for (const [key, value] of Object.entries(node)) {
    if (key === 'start' || key === 'end') continue;
    if (Array.isArray(value)) for (const child of value) walk(child, visit, path);
    else if (value && typeof value.type === 'string') walk(value, visit, path);
  }
}

const isDocumentMember = (node, names) => node.type === 'MemberExpression' && !node.computed
  && node.object.type === 'Identifier' && node.object.name === 'document' && names.includes(node.property.name);

/** Returns every selector a module queries, as `{ scope, selector, line }`; unresolved queries throw. */
export function collectSelectors(source, label) {
  const ast = parseJavaScript(source, { ecmaVersion: 'latest', sourceType: 'module', locations: true });
  const aliases = new Set();
  walk(ast, node => {
    // `const $ = (selector) => document.querySelector(selector);`
    if (node.type === 'VariableDeclarator' && node.id.type === 'Identifier' && node.init?.type === 'ArrowFunctionExpression'
      && node.init.params.length === 1 && node.init.params[0].type === 'Identifier'
      && node.init.body.type === 'CallExpression' && isDocumentMember(node.init.body.callee, ['querySelector'])
      && node.init.body.arguments[0]?.type === 'Identifier' && node.init.body.arguments[0].name === node.init.params[0].name) {
      aliases.add(node.id.name);
    }
  });
  const isDocumentQuery = callee => (callee.type === 'Identifier' && aliases.has(callee.name))
    || isDocumentMember(callee, ['querySelector', 'querySelectorAll', 'getElementById']);
  const selectorsOf = (argument, ancestors, line) => {
    if (argument?.type === 'Literal' && typeof argument.value === 'string') return [argument.value];
    if (argument?.type === 'TemplateLiteral' && argument.expressions.length === 1 && argument.expressions[0].type === 'Identifier'
      && argument.quasis.length === 2 && argument.quasis[1].value.cooked === '') {
      const name = argument.expressions[0].name;
      const loop = ancestors.findLast(node => node.type === 'ForOfStatement' && node.left.type === 'VariableDeclaration'
        && node.left.declarations[0].id.type === 'Identifier' && node.left.declarations[0].id.name === name);
      if (loop?.right.type === 'ArrayExpression'
        && loop.right.elements.every(element => element?.type === 'Literal' && typeof element.value === 'string')) {
        return loop.right.elements.map(element => `${argument.quasis[0].value.cooked}${element.value}`);
      }
    }
    throw new Error(`${label}:${line}: selector is not a string literal or a literal loop expansion`);
  };

  // Element handles bound to one document query: `const x = $("#id")` and `{ key: $("#id") }`.
  const handles = new Map();
  walk(ast, node => {
    const bound = init => init?.type === 'CallExpression' && isDocumentQuery(init.callee)
      && init.arguments[0]?.type === 'Literal' ? init.arguments[0].value : undefined;
    if (node.type !== 'VariableDeclarator' || node.id.type !== 'Identifier') return;
    if (bound(node.init) !== undefined) handles.set(node.id.name, bound(node.init));
    if (node.init?.type === 'ObjectExpression') {
      for (const property of node.init.properties) {
        if (property.type === 'Property' && property.key.type === 'Identifier' && bound(property.value) !== undefined) {
          handles.set(`${node.id.name}.${property.key.name}`, bound(property.value));
        }
      }
    }
  });
  const handleName = node => (node.type === 'Identifier' ? node.name
    : node.type === 'MemberExpression' && !node.computed && node.object.type === 'Identifier'
      ? `${node.object.name}.${node.property.name}` : undefined);

  const queries = [];
  walk(ast, (node, ancestors) => {
    if (node.type !== 'CallExpression') return;
    const line = node.loc.start.line;
    const parent = ancestors.at(-1);
    if (isDocumentQuery(node.callee)) {
      // The body of a recognized `$` alias forwards its parameter; every other query must resolve.
      const declarator = ancestors.at(-2);
      if (parent?.type === 'ArrowFunctionExpression' && parent.body === node
        && declarator?.type === 'VariableDeclarator' && declarator.init === parent && aliases.has(declarator.id.name)) return;
      for (const selector of selectorsOf(node.arguments[0], ancestors, line)) queries.push({ scope: null, selector, line });
    } else if (node.callee.type === 'MemberExpression' && !node.callee.computed
      && ['querySelector', 'querySelectorAll'].includes(node.callee.property.name)) {
      const scope = handles.get(handleName(node.callee.object));
      if (scope === undefined) throw new Error(`${label}:${line}: element-scoped query has no resolvable markup handle`);
      for (const selector of selectorsOf(node.arguments[0], ancestors, line)) queries.push({ scope, selector, line });
    }
  });
  return queries;
}

function elementsOf(document) {
  const elements = [];
  const visit = (node, parent) => {
    for (const child of node.childNodes ?? []) {
      if (!child.tagName) continue;
      const element = {
        tag: child.tagName,
        attrs: new Map(child.attrs.map(({ name, value }) => [name, value])),
        parent,
        children: [],
      };
      parent?.children.push(element);
      elements.push(element);
      visit(child.content ?? child, element);
    }
  };
  visit(document, null);
  return elements;
}

const COMPOUND = /^([a-z][a-z0-9-]*)?((?:#[A-Za-z0-9_-]+|\.[A-Za-z0-9_-]+|\[[a-z-]+(?:[$]?="[^"]*")?\]|:last-child)*)$/;
const PART = /#[A-Za-z0-9_-]+|\.[A-Za-z0-9_-]+|\[[a-z-]+(?:[$]?="[^"]*")?\]|:last-child/g;

function compoundMatcher(text, selector) {
  const match = COMPOUND.exec(text);
  if (!match || (!match[1] && !match[2])) throw new Error(`unsupported selector syntax ${JSON.stringify(selector)}`);
  const tests = [];
  if (match[1]) tests.push(element => element.tag === match[1]);
  for (const part of match[2].match(PART) ?? []) {
    if (part.startsWith('#')) tests.push(element => element.attrs.get('id') === part.slice(1));
    else if (part.startsWith('.')) tests.push(element => (element.attrs.get('class') ?? '').split(/\s+/).includes(part.slice(1)));
    else if (part === ':last-child') tests.push(element => element.parent?.children.at(-1) === element);
    else {
      const [, name, operator, value] = /^\[([a-z-]+)(?:([$]?)="([^"]*)")?\]$/.exec(part);
      tests.push(element => element.attrs.has(name) && (value === undefined
        || (operator === '$' ? element.attrs.get(name).endsWith(value) : element.attrs.get(name) === value)));
    }
  }
  return element => tests.every(check => check(element));
}

function descendants(element) {
  return element.children.flatMap(child => [child, ...descendants(child)]);
}

/** Elements matching a descendant-combinator selector inside `roots`' subtrees. */
function matchAll(roots, selector) {
  let current = roots;
  for (const compound of selector.trim().split(/\s+/)) {
    const matches = compoundMatcher(compound, selector);
    current = [...new Set(current.flatMap(descendants))].filter(matches);
  }
  return current;
}

/** Lists every query whose selector has no match in the parsed markup. */
export function missingSelectors(queries, html) {
  const document = { tag: '#document', attrs: new Map(), parent: null, children: [] };
  for (const element of elementsOf(parseHtml(html))) if (!element.parent) document.children.push(element);
  const missing = [];
  for (const query of queries) {
    let roots = [document];
    if (query.scope !== null) {
      roots = matchAll([document], query.scope);
      if (roots.length !== 1) {
        missing.push(`${query.scope} (scope of ${query.selector}, line ${query.line})`);
        continue;
      }
    }
    // A runtime-created descendant needs only its markup ancestor; the test checks its creator.
    const parts = query.selector.trim().split(/\s+/);
    if (parts.length > 1 && RUNTIME_CREATED.has(parts.at(-1))) parts.pop();
    const found = matchAll(roots, parts.join(' '));
    const present = query.selector.startsWith('#') && parts.length === 1 ? found.length === 1 : found.length > 0;
    if (!present) missing.push(`${query.scope ? `${query.scope} ` : ''}${query.selector} (line ${query.line})`);
  }
  return missing;
}

// The pinned isolation bootstrap is checked only against the page: its `currentScript` fallback
// selector `script[src$="/isolation.js"]` does not match runtime-frame.html's `src="isolation.js"`.
const CONTRACTS = [
  ['app.js', ['index.html']],
  ['runtime-frame.js', ['runtime-frame.html']],
  ['gui-frame.js', ['gui-frame.html']],
  ['isolation.js', ['index.html']],
];

test('every selector queried by the production page modules exists in the markup they run against', async () => {
  let total = 0;
  for (const [module, documents] of CONTRACTS) {
    const queries = collectSelectors(await read(module), `web/site/${module}`);
    assert.ok(queries.length > 0, `${module} queries at least one selector`);
    total += queries.length;
    for (const document of documents) {
      const html = await read(document);
      assert.ok(html.includes(`src="./${module}"`) || html.includes(`src="${module}"`), `${document} loads ${module}`);
      assert.deepEqual(missingSelectors(queries, html), [], `${module} selectors missing from ${document}`);
    }
    for (const query of queries) {
      const created = query.selector.trim().split(/\s+/).at(-1);
      if (!query.selector.includes(' ') || !RUNTIME_CREATED.has(created)) continue;
      const creator = RUNTIME_CREATED.get(created);
      assert.ok((await read(creator)).includes(`createElement("${created}")`), `${query.selector}: ${creator} creates ${created}`);
    }
  }
  assert.ok(total >= 60, `the contract covers the app's controls (${total} queries)`);
});

test('selector contract reports renamed, duplicated and restructured markup', async () => {
  const queries = collectSelectors(await read('app.js'), 'web/site/app.js');
  const html = await read('index.html');
  const mutate = (from, to) => {
    assert.equal(html.split(from).length, 2, `mutation anchor ${from} is unique`);
    return html.replace(from, to);
  };
  const lines = selector => queries.filter(query => query.selector === selector && query.scope === null).map(query => query.line);
  assert.deepEqual(missingSelectors(queries, mutate('id="run-button"', 'id="run-button-renamed"')),
    [...lines('#run-button').map(line => `#run-button (line ${line})`),
      ...queries.filter(query => query.scope === '#run-button').map(query => `#run-button (scope of ${query.selector}, line ${query.line})`)]);
  assert.deepEqual(missingSelectors(queries, mutate('class="run-panel"', 'class="run-pane"')),
    lines('.run-panel').map(line => `.run-panel (line ${line})`));
  assert.deepEqual(missingSelectors(queries, mutate('<span id="loading-progress-amount"></span>', '<span id="loading-progress-amount"></span><span id="loading-progress-amount"></span>')),
    lines('#loading-progress-amount').map(line => `#loading-progress-amount (line ${line})`));
  const scoped = queries.find(query => query.scope === '#run-button');
  assert.deepEqual(missingSelectors(queries, mutate('<span>Loading BLR…</span></button>', '<span>Loading BLR…</span><i></i></button>')),
    [`#run-button span:last-child (line ${scoped.line})`]);
  assert.throws(() => collectSelectors('const $ = (s) => document.querySelector(s); $(name);', 'dynamic.js'),
    /dynamic\.js:1: selector is not a string literal/);
  assert.deepEqual(collectSelectors('const find = (s) => document.querySelector(s); find("#x");', 'alias.js').map(query => query.selector),
    ['#x']);
  assert.throws(() => collectSelectors('const find = (s, root) => document.querySelector(s); find("#x", r);', 'helper.js'),
    /helper\.js:1: selector is not a string literal/);
  assert.throws(() => collectSelectors('const $ = (s) => document.querySelector(s); ids.map(s => document.getElementById(s));', 'mapped.js'),
    /mapped\.js:1: selector is not a string literal/);
  assert.throws(() => collectSelectors('const x = make(); x.querySelector("span");', 'scoped.js'),
    /scoped\.js:1: element-scoped query has no resolvable markup handle/);
});
