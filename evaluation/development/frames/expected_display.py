"""Writes `packages/frames/tests_display.gu` from pandas 3.1.1: `repr(frame)`, `to_string`, `to_html`, `to_latex`,
`to_markdown` and `repr(series)`. Run:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_display.py
Each case builds the same frame in pandas and in Guion and compares the text pandas prints with the text Guion writes,
byte for byte.
"""

import os

import numpy as np
import pandas as pd

HERE = os.path.dirname(os.path.abspath(__file__))
TARGET = os.path.join(HERE, "..", "..", "..", "packages", "frames", "tests_display.gu")
HEADER = """# Printing and rendering frames, checked against pandas 3.1.1.
# Written by evaluation/development/frames/expected_display.py: do not edit.

import "src/lib.gu"

fn main() -> Int:
    return 0

"""

TESTS = []


def q(text):
    out = ['"']
    for ch in str(text):
        if ch == '"':
            out.append('\\"')
        elif ch == "\\":
            out.append("\\\\")
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif ch == "\t":
            out.append("\\t")
        elif ord(ch) < 32 or ord(ch) > 126:
            out.append("\\u{%x}" % ord(ch))
        else:
            out.append(ch)
    out.append('"')
    return "".join(out)


def num(v):
    return repr(float(v)) if not float(v).is_integer() or abs(v) >= 1e15 else repr(float(v))


def iso_z(text):
    stamp = pd.Timestamp(text)
    return stamp.strftime("%Y-%m-%dT%H:%M:%S") + (".%06d" % stamp.microsecond if stamp.microsecond else "") + "Z"


def guion_column(name, kind, values):
    if kind == "i64":
        return "column_i64_opt(%s, [%s])" % (q(name), ", ".join("None" if v is None else "Some(%d)" % v for v in values))
    if kind == "f64":
        return "column_f64_opt(%s, [%s])" % (q(name), ", ".join("None" if v is None else "Some(%s)" % num(v) for v in values))
    if kind == "text":
        return "column_text_opt(%s, [%s])" % (q(name), ", ".join("None" if v is None else "Some(%s)" % q(v) for v in values))
    if kind == "bool":
        return "column_bool_opt(%s, [%s])" % (q(name), ", ".join("None" if v is None else "Some(%s)" % ("true" if v else "false") for v in values))
    if kind == "timestamp":
        return "unwrap(column_cast(column_text_opt(%s, [%s]), \"timestamp\"))" % (q(name), ", ".join("None" if v is None else "Some(%s)" % q(iso_z(v)) for v in values))
    raise ValueError(kind)


def pandas_series(kind, values):
    if kind == "i64":
        return pd.array(values, dtype="Int64") if None in values else pd.Series(values, dtype="int64")
    if kind == "f64":
        return pd.Series([np.nan if v is None else v for v in values], dtype="float64")
    if kind == "text":
        return pd.Series(values, dtype="str")
    if kind == "bool":
        return pd.array(values, dtype="boolean") if None in values else pd.Series(values, dtype="bool")
    if kind == "timestamp":
        return pd.to_datetime(pd.Series(values), format="ISO8601").astype("datetime64[us]")
    raise ValueError(kind)


class Spec:
    """A frame: `columns` is a list of (name, kind, values); `index` names the columns that make up the index."""

    def __init__(self, columns, index=()):
        self.columns = columns
        self.index = list(index)

    def pandas(self):
        df = pd.DataFrame({name: pandas_series(kind, values) for name, kind, values in self.columns})
        if self.index:
            df = df.set_index(self.index)
            if len(self.index) == 1 and False:
                pass
        return df

    def guion(self):
        cols = ", ".join(guion_column(n, k, v) for n, k, v in self.columns)
        expr = "unwrap(frame_new([%s]))" % cols
        if self.index:
            expr = "unwrap(frame_with_index(%s, [%s]))" % (expr, ", ".join(q(i) for i in self.index))
        return expr


DEBUG = {}


def case(name, spec, expected, call):
    DEBUG["test_display_" + name] = (spec.guion(), call, expected)
    """`call` is a Guion expression over the frame bound to `f`."""
    body = "    let f = %s\n    assert(%s == %s)" % (spec.guion(), call, q(expected))
    TESTS.append((name, body))


def case_series(name, spec, column, expected, call):
    DEBUG["test_display_" + name] = (spec.guion(), call, expected, column)
    body = "    let f = %s\n    let c = unwrap(frame_column(f, %s))\n    assert(%s == %s)" % (spec.guion(), q(column), call, q(expected))
    TESTS.append((name, body))


def opt_expr(base, setters):
    expr = base
    for fn, value in setters:
        expr = "%s(%s, %s)" % (fn, expr, value)
    return expr


def show_case(name, spec, setters=(), kw=None, ctx=None):
    kw = kw or {}
    df = spec.pandas()
    options = {"display.width": 80, "display.max_columns": 20, "display.max_rows": 60, "display.min_rows": 10}
    options.update(ctx or {})
    flat = []
    for k, v in options.items():
        flat += [k, v]
    with pd.option_context(*flat):
        text = repr(df)
    case("show_" + name, spec, text, "frame_show_with(f, %s)" % opt_expr("show_options()", setters))


def string_case(name, spec, setters=(), **kw):
    df = spec.pandas()
    text = df.to_string(**kw)
    case("string_" + name, spec, text, "frame_to_string(f, %s)" % opt_expr("show_with_max_rows(show_options(), 0)", setters))


def html_case(name, spec, setters=(), **kw):
    df = spec.pandas()
    text = df.to_html(**kw)
    if kw.get("render_links"):
        # pandas writes the address into `href` as it is; Guion escapes it for the attribute (a documented difference)
        import re
        text = re.sub(r'href="([^"]*)"', lambda m: 'href="%s"' % m.group(1).replace("&", "&amp;"), text)
    case("html_" + name, spec, text, "frame_to_html(f, %s)" % opt_expr("html_options()", setters))


def latex_case(name, spec, setters=(), **kw):
    df = spec.pandas()
    kw.setdefault("escape", True)
    kw["escape"] = bool(kw["escape"])
    kw = dict(kw)
    case("latex_" + name, spec, df.to_latex(**kw), "frame_to_latex(f, %s)" % opt_expr("latex_options()", setters))


def markdown_case(name, spec, fmt):
    df = spec.pandas()
    case("markdown_" + name, spec, df.to_markdown(tablefmt=fmt), "unwrap(frame_to_markdown(f, %s))" % q(fmt))


# ---- frames --------------------------------------------------------------------------------------------------------

BASIC = Spec([("i", "i64", [1, 22, 333]), ("f", "f64", [1.5, 2.25, None]), ("t", "text", ["a", "bb", None]), ("b", "bool", [True, False, None]), ("d", "timestamp", ["2024-03-01", "2024-03-02", None])])
NUMS = Spec([("a", "f64", [0.000012, 123456789.5, 1.0]), ("b", "f64", [1.0, 2.0, 3.0]), ("c", "f64", [-1.5, 0.25, 100.0]), ("n", "i64", [1, None, 3])])
SMALL = Spec([("i", "i64", [1, 22]), ("f", "f64", [1.5, None]), ("t", "text", ["a<b", 'c&"d']), ("b", "bool", [True, False])])
NAMED = Spec([("nm", "text", ["p", "q", "r"]), ("v", "f64", [1.5, 2.0, 3.0])], index=["nm"])
MULTI = Spec([("k", "text", ["a", "a", "b"]), ("j", "i64", [1, 2, 1]), ("v", "f64", [1.5, 2.0, 3.0]), ("w", "text", ["x", "y", "z"])], index=["k", "j"])
MULTI3 = Spec([("a", "text", ["x", "x", "x", "y"]), ("b", "text", ["p", "p", "q", "q"]), ("c", "i64", [1, 2, 3, 4]), ("v", "i64", [10, 20, 30, 40])], index=["a", "b", "c"])
WIDE = Spec([(("c%02d" % i), "i64", [i * 1000 + r for r in range(4)]) for i in range(30)])
LONG = Spec([("a", "i64", list(range(100))), ("b", "f64", [x / 7 for x in range(100)])])
WORDS = Spec([("w", "text", ["short", "a much longer value than the others here", "mid"]), ("n", "i64", [1, 2, 3])])
EMPTY = Spec([("a", "i64", []), ("b", "text", [])])
MIXED = Spec([("x", "f64", [1e-9, 1.0, 1e9]), ("y", "f64", [0.1, 0.22, 0.333]), ("z", "f64", [1e20, 1.0, None])])
INFS = Spec([("x", "f64", [float("inf"), -float("inf"), 1.5, None])])
STAMPS = Spec([("t", "timestamp", ["2024-03-01 10:20:30", "2024-03-02 00:00:00", None]), ("n", "i64", [1, 2, 3])])
FRACS = Spec([("t", "timestamp", ["2024-03-01 10:20:30.123456", "2024-03-02 00:00:00", "2024-03-03 01:02:03.5"])])
NEG = Spec([("a", "i64", [-1, 20, -300]), ("b", "f64", [-1.5, 20.25, -300.125])])
TEXTNL = Spec([("t", "text", ["a\nb", "c\td", "e"])])

show_case("basic", BASIC)
show_case("numbers", NUMS)
show_case("named_index", NAMED)
show_case("multi_index", MULTI)
show_case("multi_index3", MULTI3)
show_case("wide_wrap", WIDE)
show_case("wide_columns_cut", WIDE, [("show_with_max_columns", "6")], ctx={"display.max_columns": 6})
show_case("long_rows_cut", LONG)
show_case("long_rows_cut_4", LONG, [("show_with_max_rows", "4"), ("show_with_min_rows", "4")], ctx={"display.max_rows": 4, "display.min_rows": 4})
show_case("long_dimensions_true", LONG, [("show_with_show_dimensions", '"true"'), ("show_with_max_rows", "8"), ("show_with_min_rows", "6")], ctx={"display.show_dimensions": True, "display.max_rows": 8, "display.min_rows": 6})
show_case("colwidth", WORDS, [("show_with_max_colwidth", "10")], ctx={"display.max_colwidth": 10})
show_case("precision", MIXED, [("show_with_precision", "3")], ctx={"display.precision": 3})
show_case("mixed_floats", MIXED)
show_case("empty", EMPTY)
show_case("timestamps", STAMPS)
show_case("fraction_timestamps", FRACS)
show_case("negative", NEG)
show_case("escapes", TEXTNL)
show_case("justify_left", WORDS, [("show_with_colheader_justify", '"left"')], ctx={"display.colheader_justify": "left"})
string_case("basic", BASIC)
string_case("no_index", BASIC, [("show_with_index", "false")], index=False)
string_case("no_header", BASIC, [("show_with_header", "false")], header=False)
string_case("na_rep", BASIC, [("show_with_na_rep", '"-"')], na_rep="-")
string_case("float_format", NUMS, [("show_with_float_format", '"%.2f"')], float_format="{:.2f}".format)
string_case("multi", MULTI)
string_case("line_width", WIDE, [("show_with_line_width", "60")], line_width=60)
string_case("max_rows", LONG, [("show_with_max_rows", "6")], max_rows=6)
string_case("max_cols", WIDE, [("show_with_max_cols", "6")], max_cols=6)
string_case("justify", WORDS, [("show_with_colheader_justify", '"left"')], justify="left")

html_case("basic", SMALL)
html_case("missing", BASIC)
html_case("no_index", SMALL, [("html_with_index", "false")], index=False)
html_case("options", SMALL, [("html_with_index", "false"), ("html_with_border", "2"), ("html_with_classes", '["x"]'), ("html_with_na_rep", '"-"'), ("html_with_escape", "false"), ("html_with_header", "false")], index=False, border=2, classes="x", na_rep="-", escape=False, header=False)
html_case("justify_dimensions", SMALL, [("html_with_justify", '"left"'), ("html_with_max_rows", "1"), ("html_with_show_dimensions", '"true"'), ("html_with_table_id", '"tid"'), ("html_with_col_space", "5"), ("html_with_bold_rows", "false")], justify="left", max_rows=1, show_dimensions=True, table_id="tid", col_space=5, bold_rows=False)
html_case("named_index", NAMED)
html_case("multi_index", MULTI)
html_case("multi_index3", MULTI3)
html_case("truncated", Spec([(("c%d" % i), "i64", [i * 10 + r for r in range(4)]) for i in range(10)]), [("html_with_max_rows", "2"), ("html_with_max_cols", "4"), ("html_with_show_dimensions", '"true"')], max_rows=2, max_cols=4, show_dimensions=True)
html_case("links", Spec([("u", "text", ["http://x.com/a?b=1&c=2", "plain", "https://y.org"])]), [("html_with_render_links", "true")], render_links=True)
html_case("float_format", NUMS, [("html_with_float_format", '"%.2f"')], float_format="{:.2f}".format)
html_case("timestamps", STAMPS)
html_case("sparsify_off", MULTI, [("html_with_sparsify", "false")], sparsify=False)
html_case("empty", EMPTY)
SPACES = Spec([("a  b", "text", ["a  b", " x", "y ", "p   q r", "<i>  </i>", None]), ("n", "i64", [1, 2, 3, 4, 5, 6])], index=["a  b"])
html_case("runs_of_spaces", SPACES)
html_case("runs_of_spaces_unescaped", SPACES, [("html_with_escape", "false"), ("html_with_na_rep", '"n  a"')], escape=False, na_rep="n  a")

latex_case("basic", SMALL)
latex_case("escaped", Spec([("a", "f64", [1.0, 2.5]), ("b", "text", ["x_y", "50% & more"]), ("c", "text", ["{a}", "~^\\"])]), [("latex_with_index", "false"), ("latex_with_na_rep", '"-"')], index=False, na_rep="-")
latex_case("not_escaped", SMALL, [("latex_with_escape", "false")], escape=False)
latex_case("caption", SMALL, [("latex_with_index", "false"), ("latex_with_caption", '"cap"'), ("latex_with_label", '"tab:x"'), ("latex_with_position", '"h"'), ("latex_with_column_format", '"lrrr"')], index=False, caption="cap", label="tab:x", position="h", column_format="lrrr")
latex_case("longtable", Spec([("a", "i64", [1, 2])]), [("latex_with_longtable", "true"), ("latex_with_caption", '"c"'), ("latex_with_label", '"l"')], longtable=True, caption="c", label="l")
latex_case("short_caption", Spec([("a", "i64", [1, 2])]), [("latex_with_headers", '["A"]'), ("latex_with_caption", '"long"'), ("latex_with_short_caption", '"short"')], header=["A"], caption=("long", "short"))
latex_case("float_format", Spec([("a", "f64", [1.0, 2.5])]), [("latex_with_float_format", '"%.1f"')], float_format="%.1f")
latex_case("multi", MULTI)
latex_case("multi3", MULTI3)
latex_case("timestamps", STAMPS)
latex_case("no_header", SMALL, [("latex_with_header", "false")], header=False)
latex_case("bold_rows", SMALL, [("latex_with_bold_rows", "true")], bold_rows=True)

SMALLNUM = Spec([("i", "i64", [1, 22]), ("f", "f64", [1.5, None]), ("t", "text", ["a<b", 'c&"d']), ("b", "bool", [True, False])])
for fmt in ["pipe", "github", "grid", "simple"]:
    markdown_case(fmt, SMALLNUM, fmt)
markdown_case("wide_numbers_pipe", Spec([("x", "f64", [1.0, 123456.789, 0.000123]), ("y", "i64", [10, 2000, 30])]), "pipe")
markdown_case("text_pipe", Spec([("w", "text", ["alpha", "b", "gamma delta"])]), "pipe")

# ---- series --------------------------------------------------------------------------------------------------------


def series_case(name, spec, column, max_rows=None):
    s = spec.pandas()[column]
    opts = {}
    if max_rows is not None:
        opts = {"display.max_rows": max_rows, "display.min_rows": max_rows}
    flat = []
    for k, v in opts.items():
        flat += [k, v]
    with pd.option_context("display.width", 80, *flat):
        text = repr(s)
    case_series("series_" + name, spec, column, text, "column_show(c, %d)" % (max_rows if max_rows is not None else 60))


series_case("ints", BASIC, "i")
series_case("floats", BASIC, "f")
series_case("text", BASIC, "t")
series_case("bool", BASIC, "b")
series_case("timestamps", BASIC, "d")
series_case("long", LONG, "a", 10)
series_case("long_floats", LONG, "b", 6)
series_case("mixed_floats", MIXED, "x")

kinds = {"i64": "int64", "f64": "float64", "bool": "bool", "text": "str"}
for kind, name in kinds.items():
    TESTS.append(("kind_name_" + kind, "    assert(kind_pandas_name(%s) == %s)" % (q(kind), q(name))))


def emit():
    out = []
    names = set()
    for name, body in TESTS:
        fn = "test_display_" + name
        assert fn not in names, fn
        names.add(fn)
        out.append("fn %s() -> Unit:\n%s\n" % (fn, body))
    return "\n".join(out)


def debug(name):
    import difflib
    import subprocess
    entry = DEBUG["test_display_" + name]
    spec, call, expected = entry[0], entry[1], entry[2]
    body = "import \"src/lib.gu\"\nfn main() -> Unit:\n    let f = %s\n" % spec
    if len(entry) > 3:
        body += "    let c = unwrap(frame_column(f, %s))\n" % q(entry[3])
    body += "    print(%s)\n" % call
    path = os.path.join(HERE, "..", "..", "..", "packages", "frames", "dbg_scratch.gu")
    open(path, "w").write(body)
    guion = os.path.join(HERE, "..", "..", "..", "target", "release", "guion")
    done = subprocess.run([guion, "run", "dbg_scratch.gu"], cwd=os.path.dirname(path), capture_output=True, text=True)
    os.remove(path)
    got = done.stdout[:-1] if done.stdout.endswith("\n") else done.stdout
    print(done.stderr[:500])
    if got == expected:
        print("same")
    for line in difflib.unified_diff(expected.split("\n"), got.split("\n"), "pandas", "guion", lineterm="", n=2):
        print(line)


if __name__ == "__main__":
    import sys
    if len(sys.argv) > 1:
        debug(sys.argv[1])
        sys.exit(0)
    with open(TARGET, "w") as handle:
        handle.write(HEADER + emit())
    print("wrote", len(TESTS), "cases to", TARGET)
