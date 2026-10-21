import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';

const source = await readFile(new URL('../site/syntax-highlight.js', import.meta.url), 'utf8');
const { tokenizeSource, renderSourceHighlight } = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);
const styled = (source, language) => tokenizeSource(source, language).filter(token => token.type !== 'plain').map(token => [token.type, token.text]);

test('Rust keywords, escaped and raw strings, nested comments, numbers, lifetimes and characters', () => {
  assert.deepEqual(styled('pub fn scene() { let x = 0xff_u32; }', 'rust'), [
    ['keyword', 'pub'], ['keyword', 'fn'], ['keyword', 'let'], ['number', '0xff_u32'],
  ]);
  for (const text of ['"a\\\"b"', 'r###"a"#b"###', 'br#"raw"#', 'b"bytes"', "'a'", "'\\n'", "'\\u{1f600}'", "'😀'"]) {
    assert.deepEqual(styled(text, 'rust'), [['string', text]]);
  }
  assert.deepEqual(styled("&'a str // note\n/* outer /* nested */ end */ 'static", 'rust'), [
    ['lifetime', "'a"], ['comment', '// note'], ['comment', '/* outer /* nested */ end */'], ['lifetime', "'static"],
  ]);
  assert.deepEqual(styled('1..2 3.5e-2_f32', 'rust'), [['number', '1'], ['number', '2'], ['number', '3.5e-2_f32']]);
});

test('Python keywords, raw and escaped strings, triple quotes, decorators, comments and numbers', () => {
  assert.deepEqual(styled('@pkg.decorator\ndef scene():\n\treturn True # note\n', 'python'), [
    ['decorator', '@pkg.decorator'], ['keyword', 'def'], ['keyword', 'return'], ['keyword', 'True'], ['comment', '# note'],
  ]);
  for (const text of ['r"raw\\path"', '"a\\\"b"', "'''multi\n# not a comment\n'''", 'f"""hello\nworld"""']) {
    assert.deepEqual(styled(text, 'python'), [['string', text]]);
  }
  assert.deepEqual(styled('0xFF 0b10 0o77 1_024 3.14e-2 .25 2j', 'python'), [
    ['number', '0xFF'], ['number', '0b10'], ['number', '0o77'], ['number', '1_024'],
    ['number', '3.14e-2'], ['number', '.25'], ['number', '2j'],
  ]);
});

test('incomplete code, tabs, long lines, trailing newline and maximum-size drafts preserve every character', () => {
  for (const language of ['rust', 'python']) {
    for (const text of ['', '\tlet\tx = 1;\n\n', 'x'.repeat(256 * 1024), 'let x=1;'.repeat(32768), '/* unclosed', 'r#"unclosed', '"""unclosed']) {
      const tokens = tokenizeSource(text, language);
      assert.equal(tokens.map(token => token.text).join(''), text);
      assert.ok(tokens.length <= 12002, 'token-dense source has a fixed DOM work bound');
    }
  }
});

test('renderer uses text nodes and spans with an inert final line box', () => {
  const document = {
    createTextNode: text => ({ textContent: text }),
    createElement: tagName => ({ tagName }),
  };
  const element = { ownerDocument: document, replaceChildren(...nodes) { this.children = nodes; } };
  const text = 'let x = "<script>unsafe</script>";\n';
  renderSourceHighlight(element, text, 'rust');
  assert.equal(element.children.map(node => node.textContent).join(''), text + ' ');
  assert.ok(element.children.some(node => node.className === 'syntax-keyword'));
  assert.ok(element.children.some(node => node.className === 'syntax-string' && node.textContent.includes('<script>')));
  assert.ok(element.children.every(node => !node.tagName || node.tagName === 'span'));
  assert.ok(element.children.every(node => node.innerHTML === undefined));
});
