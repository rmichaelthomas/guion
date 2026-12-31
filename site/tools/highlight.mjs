const KEYWORDS = new Set(['fn', 'let', 'var', 'set', 'return', 'if', 'else', 'while', 'for', 'in', 'match', 'record', 'import', 'pub', 'and', 'or', 'not', 'true', 'false', 'external', 'continue', 'break']);
const escapeHtml = (text) => text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
const wrap = (kind, text) => `<span class="${kind}">${escapeHtml(text)}</span>`;

/** The index after the text literal whose opening quote is at `quote`, or null when it has none. */
function textEnd(source, quote) {
  const format = source[quote - 1] === 'f' && !/[A-Za-z0-9_]/.test(source[quote - 2] ?? '');
  let braces = 0;
  for (let at = quote + 1; at < source.length && source[at] !== '\n'; at += 1) {
    const character = source[at];
    if (character === '\\') {
      const unicode = /^u\{[^}]*\}/.exec(source.slice(at + 1, at + 11));
      at += unicode ? unicode[0].length : 1;
    } else if (character === '"') {
      if (braces === 0) return at + 1;
      const inner = textEnd(source, at);
      if (inner === null) return null;
      at = inner - 1;
    } else if (format && character === '{') {
      if (braces === 0 && source[at + 1] === '{') at += 1;
      else braces += 1;
    } else if (character === '}' && braces > 0) {
      braces -= 1;
    }
  }
  return null;
}

/** Minimal, dependency-free highlighter for Guion source. Output text equals the input once tags are removed. */
export function highlightGuion(source) {
  const pattern = /(#[^\n]*)|("(?:\\.|[^"\\\n])*")|(\b0[xX][0-9A-Fa-f_]+\b|\b0[oO][0-7_]+\b|\b0[bB][01_]+\b|\b\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d[\d_]*)?\b)|([A-Za-z_][A-Za-z0-9_]*)/g;
  let output = '';
  let last = 0;
  let match;
  while ((match = pattern.exec(source)) !== null) {
    output += escapeHtml(source.slice(last, match.index));
    let [text, comment, string, number, word] = match;
    let at = match.index;
    // f-text ends past the strings in its holes, not at the first quote.
    const end = word === 'f' && source[at + 1] === '"' ? textEnd(source, at + 1) : null;
    if (end !== null) {
      output += 'f';
      at += 1;
      text = string = source.slice(at, end);
      word = undefined;
      pattern.lastIndex = end;
    }
    if (comment) output += wrap('c', text);
    else if (string) output += wrap('s', text);
    else if (number) output += wrap('n', text);
    else if (KEYWORDS.has(word)) output += wrap('k', text);
    else if (/^[A-Z]/.test(word)) output += wrap('t', text);
    else output += escapeHtml(text);
    last = at + text.length;
  }
  return output + escapeHtml(source.slice(last));
}
