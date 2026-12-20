"""Writes `packages/frames/tests_style.gu` from pandas 3.1.1 and matplotlib: `DataFrame.style` written as HTML, LaTeX and text,
byte for byte. Run:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_style.py
Each case builds the same frame and the same chain of Styler calls in pandas and in Guion and compares the text. A cell,
label or caption holding markup is not in these cases: pandas writes it as it is and Guion escapes it (tests of that are
written by hand at the top of the file).
"""

import os
import sys

import numpy as np
import pandas as pd

sys.argv_saved = sys.argv
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import expected_display as D  # noqa: E402

q = D.q
Spec = D.Spec
TARGET = os.path.join(HERE, "..", "..", "..", "packages", "frames", "tests_style.gu")
HEADER = '''# Styler, checked against pandas 3.1.1 and matplotlib.
# The cases are written by evaluation/development/frames/expected_style.py; the tests at the top are by hand.

import "std:text"
import "src/lib.gu"

fn main() -> Int:
    return 0

fn big(v: Scalar) -> Text:
    if v.kind == "f64" and v.float > 2.0:
        return "color: red; font-weight: bold;"
    if v.kind == "i64" and v.int > 2:
        return "color: red; font-weight: bold;"
    return ""

fn big5(v: Scalar) -> Text:
    if v.kind == "f64" and v.float > 5.0:
        return "font-weight: bold; color: #ff0000;"
    if v.kind == "i64" and v.int > 5:
        return "font-weight: bold; color: #ff0000;"
    return ""

fn mark_max(column: Column) -> List[Text]:
    var out: List[Text] = []
    var top = -1.0e300
    var row = 0
    while row < column_len(column):
        let v = column_get(column, row)
        if not v.missing and v.kind == "i64" and int_to_float(v.int) > top:
            set top = int_to_float(v.int)
        if not v.missing and v.kind == "f64" and v.float > top:
            set top = v.float
        set row = row + 1
    set row = 0
    while row < column_len(column):
        let v = column_get(column, row)
        var value = -1.0e301
        if not v.missing and v.kind == "i64":
            set value = int_to_float(v.int)
        if not v.missing and v.kind == "f64":
            set value = v.float
        if value == top:
            set out = list_push(out, "font-style: italic;")
        else:
            set out = list_push(out, "")
        set row = row + 1
    return out

fn escapes_what_it_writes() -> Unit:
    let frame = unwrap(frame_new([column_text("t<b>", ["<script>alert(1)</script>", "a & b"]), column_i64("n", [1, 2])]))
    let style = style_set_caption(style_with_uuid(frame_style(frame), "u"), "cap <i>x</i>")
    let html = unwrap(style_to_html(style))
    assert(not text_contains(html, "<script>"))
    assert(text_contains(html, "&lt;script&gt;alert(1)&lt;/script&gt;"))
    assert(text_contains(html, "a &amp; b"))
    assert(text_contains(html, "<caption>cap &lt;i&gt;x&lt;/i&gt;</caption>"))
    assert(text_contains(html, ">t&lt;b&gt;</th>"))

fn test_style_escapes_cells_labels_and_captions() -> Unit:
    escapes_what_it_writes()

fn test_style_css_values_cannot_close_the_style_element() -> Unit:
    let frame = unwrap(frame_new([column_i64("n", [1])]))
    let style = unwrap(style_set_properties(style_with_uuid(frame_style(frame), "u"), [], "color: red</style><script>x</script>; background: url(a);"))
    let html = unwrap(style_to_html(style))
    assert(not text_contains(html, "</style><script>"))
    assert(text_contains(html, "\\\\3c /style\\\\3e \\\\3c script\\\\3e x\\\\3c /script\\\\3e "))
    assert(text_contains(html, "background: url(a);"))

fn test_style_attribute_values_are_quoted() -> Unit:
    let frame = unwrap(frame_new([column_i64("n", [1])]))
    let style = unwrap(style_set_table_attribute(style_with_uuid(frame_style(frame), "u"), "class", "x\\" onload=\\"y"))
    let html = unwrap(style_to_html(style))
    assert(text_contains(html, "<table id=\\"T_u\\" class=\\"x&quot; onload=&quot;y\\">"))
    assert(not is_ok(style_set_table_attribute(frame_style(frame), "on load", "x")))

fn test_style_links_are_escaped_in_the_href() -> Unit:
    let frame = unwrap(frame_new([column_text("u", ["see http://x.com/a?b=1&c=\\"2 now"])]))
    var f = style_format_options()
    set f = StyleFormat([], [], "", "", false, -1, ".", "", "html", "html", [])
    let style = unwrap(style_format_with(style_with_uuid(frame_style(frame), "u"), f))
    let html = unwrap(style_to_html(style))
    assert(not text_contains(html, "href=\\"http://x.com/a?b=1&c=\\"2"))

fn test_style_cells_are_public() -> Unit:
    let frame = unwrap(frame_new([column_f64("a", [1.0, 5.0]), column_f64("b", [3.0, 2.0])]))
    let style = unwrap(style_highlight_max(frame_style(frame), [], 0, "red"))
    let cells = style_cells(style)
    assert(len(cells) == 2)
    assert(cells[0].row == 1 and cells[0].column == "a" and cells[0].property == "background-color" and cells[0].value == "red")
    assert(cells[1].row == 0 and cells[1].column == "b")

fn test_style_unknown_things_are_errors() -> Unit:
    let frame = unwrap(frame_new([column_f64("a", [1.0])]))
    assert(not is_ok(style_highlight_max(frame_style(frame), ["zz"], 0, "red")))
    assert(not is_ok(style_format(frame_style(frame), [], "{:q}")))
    assert(not is_ok(style_format(frame_style(frame), [], "{")))
    assert(not is_ok(style_background_gradient(frame_style(frame), [], gradient_with_cmap(gradient_options(), "nope"))))
    assert(not is_ok(style_highlight_between(frame_style(frame), [], 0.0, 1.0, "sometimes", "red")))
    assert(not is_ok(style_bar(frame_style(frame), [], bar_with_align(bar_options(), "wobble"))))

'''

TESTS = []
SEQ = {}


def g_style(spec):
    return "style_with_uuid(frame_style(%s), \"u\")" % spec.guion()


def unwrapped(fn, args):
    return "unwrap(%s(%s))" % (fn, args)


def case(name, spec, pandas_chain, guion_chain, out="html", pandas_kwargs=None, guion_out=None):
    """`pandas_chain(styler)` and `guion_chain(expr)` build the styled frame; `out` is html, latex or string."""
    styler = pandas_chain(spec.pandas().style.set_uuid("u"))
    kwargs = pandas_kwargs or {}
    if out == "html":
        expected = styler.to_html(**kwargs)
        call = guion_out or "unwrap(style_to_html(%s))"
    elif out == "latex":
        expected = styler.to_latex(**kwargs)
        call = guion_out or "unwrap(style_to_latex(%s))"
    else:
        expected = styler.to_string(**kwargs)
        call = guion_out or "unwrap(style_to_string(%s))"
    expr = guion_chain(g_style(spec))
    D.TESTS.clear()
    body = "    assert(%s == %s)" % (call % expr, q(expected))
    D.DEBUG["style_" + name] = (spec.guion(), call % expr, expected)
    TESTS.append((name, body, call % expr, expected, spec))


NUM = Spec([("a", "f64", [1.0, 2.5, None]), ("b", "i64", [10, 20, 30]), ("t", "text", ["x", "y", "z"])])
NUM2 = Spec([("a", "f64", [1.5, -2.0, 3.25, None]), ("b", "f64", [10.0, 20.0, -30.0, 40.0]), ("c", "i64", [5, 1, 9, 3])])
NAMED = Spec([("nm", "text", ["x", "y", "z"]), ("a", "f64", [1.0, 2.5, None]), ("b", "i64", [10, 20, 30])], index=["nm"])
MULTI = Spec([("k", "text", ["a", "a", "b"]), ("j", "i64", [1, 2, 1]), ("v", "f64", [1.5, 2.0, 3.0]), ("w", "text", ["x", "y", "z"])], index=["k", "j"])
SMALL = Spec([("a", "f64", [1.0, 2.5]), ("b", "i64", [10, 20])])

case("plain", NUM, lambda s: s, lambda e: e)
case("plain_named_index", NAMED, lambda s: s, lambda e: e)
case("plain_multi_index", MULTI, lambda s: s, lambda e: e)
case("caption", NUM, lambda s: s.set_caption("A caption"), lambda e: "style_set_caption(%s, \"A caption\")" % e)
case("format_fixed", NUM, lambda s: s.format("{:.2f}", subset=["a"]), lambda e: unwrapped("style_format", "%s, [\"a\"], \"{:.2f}\"" % e))
case("format_all_na", NUM2, lambda s: s.format("{:.1f}", na_rep="-"), lambda e: unwrapped("style_format_with", "%s, StyleFormat([], [], \"{:.1f}\", \"-\", true, -1, \".\", \"\", \"html\", \"\", [])" % e))
case("format_thousands", NUM2, lambda s: s.format("{:,.1f}", subset=["b"]), lambda e: unwrapped("style_format", "%s, [\"b\"], \"{:,.1f}\"" % e))
case("format_percent", NUM2, lambda s: s.format("{:.1%}", subset=["a"]), lambda e: unwrapped("style_format", e + ", [\"a\"], \"{:.1%}\""))
case("format_prefix", NUM2, lambda s: s.format("#{}", subset=["c"]), lambda e: unwrapped("style_format", "%s, [\"c\"], \"#{}\"" % e))
case("format_sign_exp", NUM2, lambda s: s.format("{:+.2e}", subset=["b"]), lambda e: unwrapped("style_format", "%s, [\"b\"], \"{:+.2e}\"" % e))
case("format_width", NUM2, lambda s: s.format("{:>8.1f}", subset=["a"]), lambda e: unwrapped("style_format", "%s, [\"a\"], \"{:>8.1f}\"" % e))
case("format_zero_pad", NUM2, lambda s: s.format("{:08.2f}", subset=["b"]), lambda e: unwrapped("style_format", "%s, [\"b\"], \"{:08.2f}\"" % e))
case("format_int_d", NUM2, lambda s: s.format("{:03d}", subset=["c"]), lambda e: unwrapped("style_format", "%s, [\"c\"], \"{:03d}\"" % e))
case("format_precision", NUM2, lambda s: s.format(precision=2), lambda e: "style_set_precision(%s, 2)" % e)
case("format_index_columns", NAMED, lambda s: s.format_index("{}?", axis=0).format_index("[{}]", axis=1), lambda e: unwrapped("style_format_index", "%s, 1, \"[{}]\"" % unwrapped("style_format_index", "%s, 0, \"{}?\"" % e)))
case("hide_index", NUM, lambda s: s.hide(axis="index"), lambda e: "style_hide_index(%s)" % e)
case("hide_columns", NUM, lambda s: s.hide(axis="columns", subset=["b"]), lambda e: "style_hide_columns(%s, [\"b\"])" % e)
case("hide_rows", NAMED, lambda s: s.hide(axis=0, subset=["y"]), lambda e: "style_hide_rows(%s, [1])" % e)
case("hide_names", NAMED, lambda s: s.hide(axis="index", names=True), lambda e: "style_hide_names(%s, 0)" % e)
case("highlight_max", NUM2, lambda s: s.highlight_max(color="green"), lambda e: unwrapped("style_highlight_max", "%s, [], 0, \"green\"" % e))
case("highlight_max_axis1", NUM2, lambda s: s.highlight_max(axis=1), lambda e: unwrapped("style_highlight_max", "%s, [], 1, \"yellow\"" % e))
case("highlight_max_all", NUM2, lambda s: s.highlight_max(axis=None), lambda e: unwrapped("style_highlight_max", "%s, [], -1, \"yellow\"" % e))
case("highlight_min_props", NUM2, lambda s: s.highlight_min(props="color: red;"), lambda e: unwrapped("style_highlight_min_with", "%s, [], 0, \"color: red;\"" % e))
case("highlight_null", NUM, lambda s: s.highlight_null(color="red"), lambda e: unwrapped("style_highlight_null", "%s, [], \"red\"" % e))
case("highlight_between", NUM2, lambda s: s.highlight_between(left=1, right=15, color="blue"), lambda e: unwrapped("style_highlight_between", "%s, [], 1.0, 15.0, \"both\", \"blue\"" % e))
case("highlight_between_neither", NUM2, lambda s: s.highlight_between(left=1.5, right=10.0, inclusive="neither"), lambda e: unwrapped("style_highlight_between", "%s, [], 1.5, 10.0, \"neither\", \"yellow\"" % e))
case("highlight_quantile", NUM2, lambda s: s.highlight_quantile(q_left=0.25, q_right=0.75, axis=0, color="#fffd75"), lambda e: unwrapped("style_highlight_quantile", "%s, [], 0, 0.25, 0.75, \"#fffd75\"" % e))
case("highlight_quantile_all", NUM2, lambda s: s.highlight_quantile(q_left=0.5, axis=None), lambda e: unwrapped("style_highlight_quantile", "%s, [], -1, 0.5, 1.0, \"yellow\"" % e))
case("properties", NUM2, lambda s: s.set_properties(**{"border": "1px solid", "color": "red"}), lambda e: unwrapped("style_set_properties", "%s, [], \"border: 1px solid; color: red;\"" % e))
case("properties_subset", NUM2, lambda s: s.set_properties(subset=["a"], **{"font-weight": "bold"}), lambda e: unwrapped("style_set_properties", "%s, [\"a\"], \"font-weight: bold;\"" % e))
case("table_styles", NUM2, lambda s: s.set_table_styles([{"selector": "th", "props": [("color", "red"), ("font-size", "12px")]}, {"selector": "td:hover", "props": "color: blue;"}]), lambda e: "style_set_table_styles(%s, [style_rule(\"th\", \"color: red; font-size: 12px\"), style_rule(\"td:hover\", \"color: blue;\")], false)" % e)
case("sticky_index", NUM2, lambda s: s.set_sticky(axis=0), lambda e: "style_set_sticky(%s, 0, 75)" % e)
case("sticky_columns", NUM2, lambda s: s.set_sticky(axis=1), lambda e: "style_set_sticky(%s, 1, 25)" % e)
case("attributes", NUM2, lambda s: s.set_table_attributes('class="x"'), lambda e: unwrapped("style_set_table_attribute", "%s, \"class\", \"x\"" % e))
case("map", NUM2, lambda s: s.map(lambda v: "color: red; font-weight: bold;" if v > 2 else ""), lambda e: unwrapped("style_map", "%s, [], big" % e))
case("apply", NUM2, lambda s: s.apply(lambda c: ["font-style: italic;" if x == c.max() else "" for x in c]), lambda e: unwrapped("style_apply", "%s, [], mark_max" % e))
case("export_string", NUM, lambda s: s, lambda e: e, out="string")
case("string_named", NAMED, lambda s: s, lambda e: e, out="string")
case("string_multi", MULTI, lambda s: s, lambda e: e, out="string")
case("html_doctype_bold", SMALL, lambda s: s.set_caption("C").highlight_max(), lambda e: unwrapped("style_highlight_max", "style_set_caption(%s, \"C\"), [], 0, \"yellow\"" % e), pandas_kwargs={"doctype_html": True, "bold_headers": True}, guion_out="unwrap(style_to_html_with(%s, style_html_with_bold_headers(style_html_with_doctype_html(style_html_options(), true), true)))")
case("html_exclude_styles", SMALL, lambda s: s.highlight_max(), lambda e: unwrapped("style_highlight_max", "%s, [], 0, \"yellow\"" % e), pandas_kwargs={"exclude_styles": True}, guion_out="unwrap(style_to_html_with(%s, style_html_with_exclude_styles(style_html_options(), true)))")
case("concat", NAMED, lambda s: s.concat(pd.DataFrame({"a": [3.5], "b": [60]}, index=["sum"]).style), lambda e: "style_concat(%s, style_with_uuid(frame_style(unwrap(frame_with_index(unwrap(frame_new([column_text(\"nm\", [\"sum\"]), column_f64(\"a\", [3.5]), column_i64(\"b\", [60])])), [\"nm\"]))), \"u\"))" % e)

SPECS_F = ["{:.0f}", "{:10.3f}", "{:<10.2f}", "{:^10.2f}", "{:*^12.1f}", "{:+.3f}", "{: .2f}", "{:,.2f}", "{:_.2f}", "{:.3e}", "{:E}", "{:g}", "{:.3g}", "{:G}", "{:%}", "{:.0%}", "{:010.3f}", "{:-.1f}", "{:#.0f}", "{:=+10.2f}", "{}", "{:f}", "{:n}", "{:.10g}", "{:,}", "x={:.2f}!", "{{{:.1f}}}", "{0:.2f}", "{0:>8}"]
for at, spec in enumerate(SPECS_F):
    case("fmt_float_%d" % at, NUM2, lambda s, spec=spec: s.format(spec, subset=["a", "b"]), lambda e, spec=spec: unwrapped("style_format", e + ", [\"a\", \"b\"], " + q(spec)))
SPECS_I = ["{:d}", "{:5d}", "{:<5d}", "{:^7d}", "{:05d}", "{:+d}", "{:,d}", "{:x}", "{:X}", "{:o}", "{:b}", "{:#x}", "{:#b}", "{:#o}", "{:c}", "{:.2f}", "{:e}", "{:%}", "{}", "{:_d}", "{:>+6,d}"]
for at, spec in enumerate(SPECS_I):
    case("fmt_int_%d" % at, NUM2, lambda s, spec=spec: s.format(spec, subset=["c"]), lambda e, spec=spec: unwrapped("style_format", e + ", [\"c\"], " + q(spec)))
SPECS_T = ["{:>6}", "{:<6}", "{:^6}", "{:-^9}", "{:.1}", "{:s}", "{:6.2}", "<{}>", "{!r}", "{!s:>5}"]
for at, spec in enumerate(SPECS_T):
    case("fmt_text_%d" % at, NUM, lambda s, spec=spec: s.format(spec, subset=["t"]), lambda e, spec=spec: unwrapped("style_format", e + ", [\"t\"], " + q(spec)))

for cmap in ["viridis", "plasma", "RdYlGn", "Blues", "magma", "coolwarm", "cividis", "inferno", "Greys", "PuBu"]:
    case("gradient_" + cmap, NUM2, lambda s, cmap=cmap: s.background_gradient(cmap=cmap), lambda e, cmap=cmap: unwrapped("style_background_gradient", "%s, [], gradient_with_cmap(gradient_options(), \"%s\")" % (e, cmap)))
case("gradient_reversed", NUM2, lambda s: s.background_gradient(cmap="viridis_r"), lambda e: unwrapped("style_background_gradient", "%s, [], gradient_with_cmap(gradient_options(), \"viridis_r\")" % e))
case("gradient_axis", NUM2, lambda s: s.background_gradient(cmap="Blues", axis=1), lambda e: unwrapped("style_background_gradient", "%s, [], gradient_with_axis(gradient_with_cmap(gradient_options(), \"Blues\"), 1)" % e))
case("gradient_all", NUM2, lambda s: s.background_gradient(cmap="Blues", axis=None), lambda e: unwrapped("style_background_gradient", "%s, [], gradient_with_axis(gradient_with_cmap(gradient_options(), \"Blues\"), -1)" % e))
case("gradient_low_high", NUM2, lambda s: s.background_gradient(cmap="Blues", low=0.2, high=0.3), lambda e: unwrapped("style_background_gradient", "%s, [], gradient_with_high(gradient_with_low(gradient_with_cmap(gradient_options(), \"Blues\"), 0.2), 0.3)" % e))
case("gradient_vmin_vmax", NUM2, lambda s: s.background_gradient(cmap="viridis", vmin=-50, vmax=50), lambda e: unwrapped("style_background_gradient", "%s, [], gradient_with_vmax(gradient_with_vmin(gradient_with_cmap(gradient_options(), \"viridis\"), -50.0), 50.0)" % e))
case("gradient_threshold", NUM2, lambda s: s.background_gradient(cmap="viridis", text_color_threshold=0.9), lambda e: unwrapped("style_background_gradient", "%s, [], gradient_with_text_color_threshold(gradient_with_cmap(gradient_options(), \"viridis\"), 0.9)" % e))
case("gradient_subset", NUM2, lambda s: s.background_gradient(cmap="Blues", subset=["c"]), lambda e: unwrapped("style_background_gradient", "%s, [\"c\"], gradient_with_cmap(gradient_options(), \"Blues\")" % e))
case("gradient_gmap", NUM2, lambda s: s.background_gradient(cmap="Blues", gmap=[1, 2, 3, 4], axis=0), lambda e: unwrapped("style_background_gradient", "%s, [], gradient_with_gmap(gradient_with_cmap(gradient_options(), \"Blues\"), [1.0, 2.0, 3.0, 4.0])" % e))
case("text_gradient", NUM2, lambda s: s.text_gradient(cmap="viridis"), lambda e: unwrapped("style_text_gradient", "%s, [], gradient_with_cmap(gradient_options(), \"viridis\")" % e))
case("bar_default", NUM2, lambda s: s.bar(subset=["c"]), lambda e: unwrapped("style_bar", "%s, [\"c\"], bar_options()" % e))
case("bar_mid", NUM2, lambda s: s.bar(subset=["b"], color="#d65f5f"), lambda e: unwrapped("style_bar", "%s, [\"b\"], bar_options()" % e))
case("bar_two_colors", NUM2, lambda s: s.bar(subset=["a", "b"], color=["#d65f5f", "#5fba7d"]), lambda e: unwrapped("style_bar", "%s, [\"a\", \"b\"], bar_with_color(bar_options(), \"#d65f5f,#5fba7d\")" % e))
case("bar_left", NUM2, lambda s: s.bar(subset=["b"], align="left"), lambda e: unwrapped("style_bar", "%s, [\"b\"], bar_with_align(bar_options(), \"left\")" % e))
case("bar_zero", NUM2, lambda s: s.bar(subset=["b"], align="zero"), lambda e: unwrapped("style_bar", "%s, [\"b\"], bar_with_align(bar_options(), \"zero\")" % e))
case("bar_mean", NUM2, lambda s: s.bar(subset=["b"], align="mean"), lambda e: unwrapped("style_bar", "%s, [\"b\"], bar_with_align(bar_options(), \"mean\")" % e))
case("bar_number", NUM2, lambda s: s.bar(subset=["b"], align=5), lambda e: unwrapped("style_bar", "%s, [\"b\"], bar_with_align(bar_options(), \"5\")" % e))
case("bar_width_height", NUM2, lambda s: s.bar(subset=["c"], width=50, height=60), lambda e: unwrapped("style_bar", "%s, [\"c\"], bar_with_height(bar_with_width(bar_options(), 50.0), 60.0)" % e))
case("bar_vmin_vmax", NUM2, lambda s: s.bar(subset=["c"], vmin=0, vmax=20), lambda e: unwrapped("style_bar", "%s, [\"c\"], bar_with_vmax(bar_with_vmin(bar_options(), 0.0), 20.0)" % e))
case("bar_cmap", NUM2, lambda s: s.bar(subset=["c"], cmap="viridis", color=None), lambda e: unwrapped("style_bar", "%s, [\"c\"], bar_with_cmap(bar_options(), \"viridis\")" % e))
case("bar_props", NUM2, lambda s: s.bar(subset=["c"], props="width: 5em; border: 1px solid;"), lambda e: unwrapped("style_bar", "%s, [\"c\"], bar_with_props(bar_options(), \"width: 5em; border: 1px solid;\")" % e))

LATEX = lambda **kw: kw
case("latex_plain", NUM, lambda s: s, lambda e: e, out="latex")
case("latex_named", NAMED, lambda s: s, lambda e: e, out="latex")
case("latex_multi", MULTI, lambda s: s, lambda e: e, out="latex")
case("latex_caption", NUM, lambda s: s.set_caption("cap"), lambda e: "style_set_caption(%s, \"cap\")" % e, out="latex")
case("latex_options", NUM, lambda s: s.set_caption("cap"), lambda e: "style_set_caption(%s, \"cap\")" % e, out="latex", pandas_kwargs={"hrules": True, "label": "lab", "position": "h", "position_float": "centering", "column_format": "lrr"}, guion_out="unwrap(style_to_latex_with(%s, style_latex_with_column_format(style_latex_with_position_float(style_latex_with_position(style_latex_with_label(style_latex_with_hrules(style_latex_options(), true), \"lab\"), \"h\"), \"centering\"), \"lrr\")))")
case("latex_longtable", NUM, lambda s: s, lambda e: e, out="latex", pandas_kwargs={"environment": "longtable", "hrules": True}, guion_out="unwrap(style_to_latex_with(%s, style_latex_with_hrules(style_latex_with_environment(style_latex_options(), \"longtable\"), true)))")
case("latex_css", NUM2, lambda s: s.highlight_max(color="red"), lambda e: unwrapped("style_highlight_max", "%s, [], 0, \"red\"" % e), out="latex")
case("latex_css_convert", NUM2, lambda s: s.highlight_max(color="red").map(lambda v: "font-weight: bold; color: #ff0000;" if v > 5 else ""), lambda e: unwrapped("style_map", "%s, [], big5" % unwrapped("style_highlight_max", "%s, [], 0, \"red\"" % e)), out="latex", pandas_kwargs={"convert_css": True}, guion_out="unwrap(style_to_latex_with(%s, style_latex_with_convert_css(style_latex_options(), true)))")
case("latex_clines", MULTI, lambda s: s, lambda e: e, out="latex", pandas_kwargs={"clines": "all;index", "multirow_align": "t"}, guion_out="unwrap(style_to_latex_with(%s, style_latex_with_multirow_align(style_latex_with_clines(style_latex_options(), \"all;index\"), \"t\")))")
case("latex_escape_format", Spec([("t", "text", ["a_b", "50%"]), ("n", "i64", [1, 2])]), lambda s: s.format(escape="latex"), lambda e: unwrapped("style_format_with", "%s, StyleFormat([], [], \"\", \"\", false, -1, \".\", \"\", \"latex\", \"\", [])" % e), out="latex")
case("latex_hidden", NAMED, lambda s: s.hide(axis="index"), lambda e: "style_hide_index(%s)" % e, out="latex")


def emit():
    out = []
    for name, body, call, expected, spec in TESTS:
        out.append("fn test_style_%s() -> Unit:\n%s\n" % (name, body))
    return "\n".join(out)


def debug(name):
    import difflib
    import subprocess
    for n, body, call, expected, spec in TESTS:
        if n == name:
            src = "import \"std:text\"\nimport \"src/lib.gu\"\n"
            src += open(TARGET).read().split("import \"src/lib.gu\"\n", 1)[1].split("fn test_style_escapes", 1)[0] if os.path.exists(TARGET) else ""
            src += "fn dbg() -> Unit:\n    print(%s)\n" % call
            src = src.replace("fn main() -> Int:\n    return 0\n", "fn main() -> Int:\n    dbg()\n    return 0\n")
            path = os.path.join(HERE, "..", "..", "..", "packages", "frames", "dbg_scratch.gu")
            open(path, "w").write(src)
            guion = os.path.join(HERE, "..", "..", "..", "target", "release", "guion")
            done = subprocess.run([guion, "run", "dbg_scratch.gu"], cwd=os.path.dirname(path), capture_output=True, text=True)
            os.remove(path)
            got = done.stdout[:-1] if done.stdout.endswith("\n") else done.stdout
            print(done.stderr[:600])
            if got == expected:
                print("same")
            else:
                for line in difflib.unified_diff(expected.split("\n"), got.split("\n"), "pandas", "guion", lineterm="", n=2):
                    print(line)
            return
    print("no case", name)


if __name__ == "__main__":
    args = sys.argv_saved[1:]
    if args:
        debug(args[0])
    else:
        with open(TARGET, "w") as handle:
            handle.write(HEADER + "\n" + emit())
        print("wrote", len(TESTS), "cases to", TARGET)
