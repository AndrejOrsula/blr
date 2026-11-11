import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const siteRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', 'site');
const css = await readFile(path.join(siteRoot, 'app.css'), 'utf8');
const html = await readFile(path.join(siteRoot, 'index.html'), 'utf8');

// Smallest pixel size any text rule in the playground may set. Desktop and
// mobile rules share the floor so labels, buttons and footers stay legible.
const MIN_TEXT_PX = 11;

function textSizes(source) {
  const sizes = [];
  const pattern = /([^{}]+)\{([^{}]*)\}/g;
  for (const [, selector, body] of source.matchAll(pattern)) {
    for (const declaration of body.split(';')) {
      const match = declaration.match(/^\s*(font-size|font)\s*:\s*(.+)$/);
      if (!match) continue;
      for (const [, value] of match[2].matchAll(/(?<![\w.-])(\d+(?:\.\d+)?)px/g)) {
        sizes.push({ selector: selector.trim().replace(/\s+/g, ' '), px: Number(value) });
        if (match[1] === 'font') break;
      }
    }
  }
  return sizes;
}

test('every text size in the playground stylesheet meets the legibility floor', () => {
  const sizes = textSizes(css);
  assert.ok(sizes.length > 40, `expected the stylesheet to declare text sizes, found ${sizes.length}`);
  const small = sizes.filter(({ px }) => px < MIN_TEXT_PX).map(({ selector, px }) => `${selector}: ${px}px`);
  assert.deepEqual(small, []);
});

test('the size scanner reads font-size, font shorthand and clamp minimums', () => {
  assert.deepEqual(textSizes('a { font-size: 9px; } b { font: 10px/1.5 var(--demo-mono); } c { font-size: clamp(25px, 7.2vw, 32px); } d { line-height: 4px; }')
    .map(({ selector, px }) => `${selector}=${px}`), ['a=9', 'b=10', 'c=25', 'c=32']);
});

function meta(attribute, name) {
  const pattern = new RegExp(`<meta\\s+${attribute}="${name.replace(/[.:]/g, '\\$&')}"\\s+content="([^"]*)">`, 'g');
  return [...html.matchAll(pattern)].map((match) => match[1]);
}

test('the page carries one complete social card that points at the published demo', () => {
  assert.deepEqual(meta('property', 'og:type'), ['website']);
  assert.deepEqual(meta('property', 'og:url'), ['https://andrejorsula.github.io/blr/']);
  assert.deepEqual(meta('property', 'og:title'), ['BLR · Runnable Rust and Blender playground']);
  assert.deepEqual(meta('property', 'og:description'), meta('name', 'description'));
  assert.deepEqual(meta('property', 'og:image'), ['https://andrejorsula.github.io/img/social-cards/blr.webp']);
  assert.deepEqual(meta('property', 'og:image:width'), ['1200']);
  assert.deepEqual(meta('property', 'og:image:height'), ['630']);
  assert.equal(meta('property', 'og:image:alt').length, 1);
  assert.deepEqual(meta('name', 'twitter:card'), ['summary_large_image']);
  assert.match(html, /<title>BLR · Runnable Rust and Blender playground<\/title>/);
});

test('the favicon is the portfolio-wide demo-kit icon', () => {
  const icons = [...html.matchAll(/<link\s+rel="icon"[^>]*>/g)].map(([tag]) => tag);
  assert.deepEqual(icons, ['<link rel="icon" type="image/svg+xml" href="/img/favicon.svg">']);
});
