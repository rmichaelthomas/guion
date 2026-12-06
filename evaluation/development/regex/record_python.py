"""Records every re call that CPython's own test_re.py makes, with CPython's answer, for lane B.

usage: python3 record_python.py <out.tsv>      (run from this directory; needs python3 with `test.support`)

Each line: kind, flags, pattern, subject, extra, result. Fields use the escapes of the other
fixtures (backslash, tab, newline, carriage return and control characters as \\u{..}). Only str
patterns are recorded. Kinds: `reject` (the pattern does not compile), `search`, `match`,
`fullmatch` (extra is `pos`), `all` (every match of finditer), `sub` and `split` (extra is
`count` or `maxsplit`, then the template). Results are group spans in code point indexes.
"""
import os
import re
import sys
import unittest

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(here, "vendor", "cpython"))

SUPPORTED = re.IGNORECASE | re.MULTILINE | re.DOTALL | re.VERBOSE | re.ASCII
rows = {}


def esc(text):
    out = []
    for c in text:
        o = ord(c)
        if c == "\\":
            out.append("\\\\")
        elif c == "\t":
            out.append("\\t")
        elif c == "\n":
            out.append("\\n")
        elif c == "\r":
            out.append("\\r")
        elif o < 0x20 or o == 0x7F or 0xD800 <= o <= 0xDFFF:
            out.append("\\u{%x}" % o)
        else:
            out.append(c)
    return "".join(out)


def spans(m):
    if m is None:
        return "-"
    return ";".join("%d:%d" % r if r != (-1, -1) else "n" for r in m.regs)


def note(kind, flags, pattern, subject, extra, result):
    if len(pattern) > 2000 or len(subject) > 2000 or len(result) > 20000:
        return
    flags = int(flags)
    key = (kind, flags, pattern, subject, extra)
    rows.setdefault(key, result)


real_compile = re._compile


class Proxy:
    def __init__(self, pat, source, flags):
        object.__setattr__(self, "_pat", pat)
        object.__setattr__(self, "_src", source)
        object.__setattr__(self, "_flags", flags)

    def __getattr__(self, name):
        if name in ("_pat", "_src", "_flags"):
            raise AttributeError(name)
        return getattr(self._pat, name)

    def _ok(self, subject):
        return isinstance(subject, str) and isinstance(self._src, str)

    def _one(self, kind, subject, args, kwargs):
        result = getattr(self._pat, kind)(subject, *args, **kwargs)
        if self._ok(subject) and not kwargs and len(args) <= 1:
            pos = args[0] if args else 0
            if isinstance(pos, int):
                note(kind, int(self._flags), self._src, subject, str(pos), spans(result))
        return result

    def search(self, subject, *args, **kwargs):
        return self._one("search", subject, args, kwargs)

    def match(self, subject, *args, **kwargs):
        return self._one("match", subject, args, kwargs)

    def fullmatch(self, subject, *args, **kwargs):
        return self._one("fullmatch", subject, args, kwargs)

    def finditer(self, subject, *args, **kwargs):
        result = list(self._pat.finditer(subject, *args, **kwargs))
        if self._ok(subject) and not args and not kwargs:
            note("all", self._flags, self._src, subject, "", "|".join(spans(m) for m in result) or "-")
        return iter(result)

    def findall(self, subject, *args, **kwargs):
        if self._ok(subject) and not args and not kwargs:
            ms = list(self._pat.finditer(subject))
            note("all", self._flags, self._src, subject, "", "|".join(spans(m) for m in ms) or "-")
        return self._pat.findall(subject, *args, **kwargs)

    def _sub(self, name, repl, subject, count):
        result = getattr(self._pat, name)(repl, subject, count)
        if self._ok(subject) and isinstance(repl, str) and type(count) is int:
            text = result[0] if name == "subn" else result
            note("sub", self._flags, self._src, subject, "%d\t%s" % (count, esc(repl)), esc(text))
        return result

    def sub(self, repl, subject, count=0, *rest):
        if rest:
            return self._pat.sub(repl, subject, count, *rest)
        return self._sub("sub", repl, subject, count)

    def subn(self, repl, subject, count=0, *rest):
        if rest:
            return self._pat.subn(repl, subject, count, *rest)
        return self._sub("subn", repl, subject, count)

    def split(self, subject, maxsplit=0, *rest):
        result = self._pat.split(subject, maxsplit, *rest)
        if self._ok(subject) and not rest and type(maxsplit) is int:
            note("split", self._flags, self._src, subject, str(maxsplit), "\x1f".join("N" if p is None else "S" + esc(p) for p in result))
        return result


def patched(pattern, flags=0):
    try:
        pat = real_compile(pattern, flags)
    except re.error:
        if isinstance(pattern, str) and isinstance(flags, int):
            note("reject", int(int(flags) & SUPPORTED), pattern, "", "", "-")
        raise
    if not isinstance(pattern, str) or not isinstance(flags, int):
        return pat
    if int(flags) & ~(SUPPORTED | re.UNICODE):
        return pat
    return Proxy(pat, pattern, int(flags) & SUPPORTED)


re._compile = patched
import test_re  # noqa: E402

suite = unittest.defaultTestLoader.loadTestsFromModule(test_re)
unittest.TextTestRunner(stream=open(os.devnull, "w")).run(suite)

with open(sys.argv[1], "w", encoding="utf-8", newline="\n") as out:
    for (kind, flags, pattern, subject, extra), result in sorted(rows.items()):
        out.write("\t".join([kind, str(int(flags)), esc(pattern), esc(subject), extra, result]) + "\n")
print(len(rows), "cases", file=sys.stderr)
