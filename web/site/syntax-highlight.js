// Deliberately lexical: editing incomplete code never requires a parser or execution.
const RUST_KEYWORDS = new Set("as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while abstract become box do final macro override priv typeof unsized virtual yield try union".split(" "));
const PYTHON_KEYWORDS = new Set("False None True and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield match case".split(" "));
const identifier = /[A-Za-z_][A-Za-z_0-9]*/y;
const number = /(?:0[xX][\da-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+|(?:\d[\d_]*(?:\.(?!\.)[\d_]*)?|\.\d[\d_]*)(?:[eE][+-]?[\d_]+)?)(?:[A-Za-z][A-Za-z_0-9]*)?/y;
const rustRaw = /(?:br|cr|r)(#{0,255})"/y;
const pythonString = /(?:[rRuUbBfF]{0,2})("""|'''|"|')/y;
const rustChar = /(?:b)?'(?:\\(?:u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|[^\r\n])|[^'\\\r\n])'/uy;
const lifetime = /'[A-Za-z_][A-Za-z_0-9]*/y;
function matchAt(pattern, source, index) {
  pattern.lastIndex = index;
  return pattern.exec(source);
}

export function tokenizeSource(source, language = "rust") {
  const python = language === "python";
  const tokens = [];
  let index = 0;
  let plainStart = 0;
  const emit = (type, end) => {
    if (plainStart < index) tokens.push({ type: "plain", text: source.slice(plainStart, index) });
    tokens.push({ type, text: source.slice(index, end) });
    index = end;
    plainStart = end;
  };
  // Bound DOM work for adversarial, token-dense drafts at the 256 KiB editor limit.
  // Remaining text stays visible and editable, with no loss of source characters.
  while (index < source.length && tokens.length < 12000) {
    const char = source[index];
    if ((python && char === "#") || (!python && source.startsWith("//", index))) {
      const end = source.indexOf("\n", index);
      emit("comment", end < 0 ? source.length : end);
    } else if (!python && source.startsWith("/*", index)) {
      let end = index + 2;
      let depth = 1;
      while (end < source.length && depth) {
        if (source.startsWith("/*", end)) { depth++; end += 2; }
        else if (source.startsWith("*/", end)) { depth--; end += 2; }
        else end++;
      }
      emit("comment", end);
    } else {
      const raw = !python && (char === "r" || char === "b" || char === "c") && matchAt(rustRaw, source, index);
      const string = python && matchAt(pythonString, source, index);
      const character = !python && (char === "b" || char === "'") && matchAt(rustChar, source, index);
      if (raw) {
        const close = source.indexOf(`"${raw[1]}`, index + raw[0].length);
        emit("string", close < 0 ? source.length : close + 1 + raw[1].length);
      } else if (character) {
        emit("string", index + character[0].length);
      } else if (string || (!python && (char === '"' || ((char === "b" || char === "c") && source[index + 1] === '"')))) {
        const delimiter = string ? string[1] : '"';
        let end = index + (string ? string[0].length : char === '"' ? 1 : 2);
        while (end < source.length) {
          if (source[end] === "\\") { end = Math.min(source.length, end + 2); }
          else if (source.startsWith(delimiter, end)) { end += delimiter.length; break; }
          else if (delimiter.length === 1 && source[end] === "\n") break;
          else end++;
        }
        emit("string", end);
      } else {
        const life = !python && char === "'" && matchAt(lifetime, source, index);
        const numeric = (/[0-9]/.test(char) || (python && char === "." && /[0-9]/.test(source[index + 1] ?? ""))) && matchAt(number, source, index);
        const word = /[A-Za-z_]/.test(char) && matchAt(identifier, source, index);
        if (life) emit("lifetime", index + life[0].length);
        else if (numeric) emit("number", index + numeric[0].length);
        else if (python && char === "@" && /[A-Za-z_]/.test(source[index + 1] ?? "")) {
          let end = index + 1;
          while (/[A-Za-z_0-9.]/.test(source[end] ?? "")) end++;
          emit("decorator", end);
        } else if (word) {
          if ((python ? PYTHON_KEYWORDS : RUST_KEYWORDS).has(word[0])) emit("keyword", index + word[0].length);
          else index += word[0].length;
        } else index++;
      }
    }
  }
  if (plainStart < source.length) tokens.push({ type: "plain", text: source.slice(plainStart) });
  return tokens;
}

export function renderSourceHighlight(element, source, language) {
  const document = element.ownerDocument;
  const nodes = tokenizeSource(source, language).map(token => {
    if (token.type === "plain") return document.createTextNode(token.text);
    const span = document.createElement("span");
    span.className = `syntax-${token.type}`;
    span.textContent = token.text;
    return span;
  });
  // A final empty line needs a line box, just as it does in the textarea.
  if (source.endsWith("\n")) nodes.push(document.createTextNode(" "));
  element.replaceChildren(...nodes);
}
