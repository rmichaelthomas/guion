"""Prints Guion tests (for packages/frames/tests.gu) checking the string methods of `text.gu`
against pandas 3.1.1 (and Python's `textwrap` for `wrap`). Run:

    .venv/bin/python3 expected_text.py > /tmp/text_tests.gu
"""

import textwrap
import pandas as pd

S = ["Hello World", "foo-bar baz", "  padded  ", "straße", "ǆ x", "ABC", "", None, "a1b2c3", "éa", "x,y,z", "123", "²", "٣", " \t", "Ab Cd-eF", "ΑΣ", "a,b,,c"]
SER = pd.Series(S, dtype="str")
CASES = []
raw = pd.Series(S, dtype="object")  # Python str semantics for case mapping (pyarrow uses simple mappings)


def g(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"').replace("\t", "\\t").replace("\n", "\\n") + '"'


def shown(v):
    if v is None or v is pd.NA or (isinstance(v, float) and v != v):
        return "NA"
    if isinstance(v, bool):
        return "true" if v else "false"
    return str(v)


def lit(values):
    return "[" + ", ".join(g(shown(v)) for v in values) + "]"


COL = 'column_text_opt("s", [%s])' % ", ".join("None" if v is None else "Some(%s)" % g(v) for v in S)


def sub(call):
    return call.replace("(C,", "(" + COL + ",").replace("(C)", "(" + COL + ")")


def text_case(name, call, result):
    CASES.append((name, "cells(unwrap(%s))" % sub(call), lit(list(result))))


def mask_case(name, call, result):
    CASES.append((name, "cells_of_mask(unwrap(%s))" % sub(call), lit([bool(x) if x == x else False for x in result])))


def list_case(name, call, result):
    joined = [None if r is None or (isinstance(r, float)) else "|".join(r) for r in result]
    CASES.append((name, 'cells(unwrap(column_list_join(unwrap(%s), "|")))' % sub(call), lit(joined)))


def frame_case(name, call, frame):
    cols = "[" + ", ".join('"%s"' % c for c in frame.columns) + "]"
    parts = []
    for c in frame.columns:
        parts.append('cells(gcol(frame, "%s")) == %s' % (c, lit(list(frame[c]))))
    CASES.append((name, None, (sub(call), parts)))


# TEXT-01 / TEXT-16
mask_case("contains_regex", 'column_contains_with(C, "[a-c]\\\\d", text_options())', SER.str.contains(r"[a-c]\d"))
mask_case("contains_literal", 'column_contains_with(C, "o-b", text_with_regex(text_options(), false))', SER.str.contains("o-b", regex=False))
mask_case("contains_nocase", 'column_contains_with(C, "hello", text_with_case_sensitive(text_options(), false))', SER.str.contains("hello", case=False))
mask_case("contains_na_true", 'column_contains_with(C, "a", text_with_na(text_options(), true))', SER.str.contains("a", na=True))
mask_case("contains_text_nocase", 'column_contains_text_with(C, "ABC", false)', SER.str.contains("ABC", case=False, regex=False))
mask_case("starts_nocase", 'column_starts_with_with(C, "HE", false)', SER.str.lower().str.startswith("he"))
mask_case("ends_nocase", 'column_ends_with_with(C, "D", false)', SER.str.lower().str.endswith("d"))
mask_case("equals_nocase", 'column_equals_with(C, "abc", false)', SER.str.lower() == "abc")
mask_case("starts_any", 'column_starts_with_any(C, ["He", "fo"])', SER.str.startswith(("He", "fo")))
mask_case("ends_any", 'column_ends_with_any(C, ["ld", "z"])', SER.str.endswith(("ld", "z")))
# TEXT-02
mask_case("match", 'column_match(C, "[a-z]+")', SER.str.match(r"[a-z]+"))
mask_case("fullmatch", 'column_fullmatch(C, "[a-z]+")', SER.str.fullmatch(r"[a-z]+"))
# TEXT-03
text_case("replace_literal", 'column_replace_text(C, "o", "0", -1)', SER.str.replace("o", "0", regex=False))
text_case("replace_literal_n", 'column_replace_text(C, "o", "0", 1)', SER.str.replace("o", "0", n=1, regex=False))
text_case("replace_empty_old", 'column_replace_text(C, "", "-", -1)', pd.Series([None if v is None else v.replace("", "-") for v in S]))
text_case("replace_pattern", 'column_replace_pattern(C, "(\\\\w)(\\\\d)", "\\\\2\\\\1", -1)', SER.str.replace(r"(\w)(\d)", r"\2\1", regex=True))
text_case("replace_pattern_n", 'column_replace_pattern(C, "[aeiou]", "_", 1)', SER.str.replace(r"[aeiou]", "_", n=1, regex=True))
# TEXT-04
list_case("split_sep", 'column_split(C, ",", -1)', SER.str.split(","))
list_case("split_limit", 'column_split(C, ",", 1)', SER.str.split(",", n=1))
list_case("split_ws", 'column_split(C, "", -1)', SER.str.split())
list_case("rsplit_limit", 'column_rsplit(C, ",", 1)', SER.str.rsplit(",", n=1))
list_case("rsplit_ws_limit", 'column_rsplit(C, "", 1)', SER.str.rsplit(n=1))
list_case("split_pattern", 'column_split_pattern(C, "[,-]", -1)', SER.str.split(r"[,-]", regex=True))
frame_case("split_expand", 'column_split_expand(C, ",", -1)', SER.str.split(",", expand=True))
frame_case("partition", 'column_partition(C, ",")', SER.str.partition(","))
frame_case("rpartition", 'column_rpartition(C, ",")', SER.str.rpartition(","))
# TEXT-05
frame_case("extract_groups", 'column_extract(C, "([a-z])(\\\\d)")', SER.str.extract(r"([a-z])(\d)"))
frame_case("extract_named", 'column_extract(C, "(?P<letter>[a-z])(?P<digit>\\\\d)")', SER.str.extract(r"(?P<letter>[a-z])(?P<digit>\d)"))
list_case("findall", 'column_findall(C, "\\\\d")', SER.str.findall(r"\d"))
CASES.append(("count_pattern", 'cells(unwrap(column_count_pattern(%s, "[aeiou]")))' % COL, lit([None if x != x else int(x) for x in SER.str.count("[aeiou]")])))
# TEXT-06 / 07
for name, call, res in [
    ("find", 'column_find(C, "o", None, None)', SER.str.find("o")),
    ("find_range", 'column_find(C, "o", Some(5), Some(9))', SER.str.find("o", 5, 9)),
    ("find_negative", 'column_find(C, "a", Some(-3), None)', SER.str.find("a", -3)),
    ("rfind", 'column_rfind(C, "o", None, None)', SER.str.rfind("o")),
    ("text_len", 'column_text_len(C)', SER.str.len()),
]:
    CASES.append((name, "cells(unwrap(%s))" % sub(call), lit([None if x != x else int(x) for x in res])))
text_case("slice", 'column_slice_text(C, Some(1), Some(4), 1)', SER.str.slice(1, 4))
text_case("slice_step", 'column_slice_text(C, None, None, 2)', SER.str.slice(None, None, 2))
text_case("slice_reverse", 'column_slice_text(C, None, None, -1)', SER.str.slice(None, None, -1))
text_case("slice_negative", 'column_slice_text(C, Some(-4), Some(-1), 1)', SER.str.slice(-4, -1))
text_case("char_at", 'column_char_at(C, 2)', SER.str.get(2))
text_case("char_at_negative", 'column_char_at(C, -1)', SER.str.get(-1))
text_case("slice_replace", 'column_slice_replace(C, Some(1), Some(3), "XX")', SER.str.slice_replace(1, 3, "XX"))
# TEXT-08
text_case("lstrip", 'column_lstrip(C)', SER.str.lstrip())
text_case("rstrip", 'column_rstrip(C)', SER.str.rstrip())
text_case("strip_chars", 'column_strip_chars(C, "ad ")', SER.str.strip("ad "))
text_case("lstrip_chars", 'column_lstrip_chars(C, "Hx")', SER.str.lstrip("Hx"))
text_case("rstrip_chars", 'column_rstrip_chars(C, "dz,")', SER.str.rstrip("dz,"))
text_case("remove_prefix", 'column_remove_prefix(C, "Hel")', SER.str.removeprefix("Hel"))
text_case("remove_suffix", 'column_remove_suffix(C, "z")', SER.str.removesuffix("z"))
# TEXT-09
text_case("title", 'column_title(C)', raw.str.title())
text_case("capitalize", 'column_capitalize(C)', raw.str.capitalize())
text_case("swapcase", 'column_swapcase(C)', raw.str.swapcase())
text_case("casefold", 'column_casefold(C)', SER.str.casefold())
# TEXT-10
text_case("pad_left", 'column_pad(C, 8, "left", "*")', SER.str.pad(8, "left", "*"))
text_case("pad_right", 'column_pad(C, 8, "right", "*")', SER.str.pad(8, "right", "*"))
text_case("pad_both", 'column_pad(C, 8, "both", "*")', SER.str.pad(8, "both", "*"))
text_case("center_odd", 'column_center(C, 9, "-")', SER.str.center(9, "-"))
text_case("ljust", 'column_ljust(C, 7, ".")', SER.str.ljust(7, "."))
text_case("rjust", 'column_rjust(C, 7, ".")', SER.str.rjust(7, "."))
text_case("zfill", 'column_zfill(C, 6)', SER.str.zfill(6))
# TEXT-11
for cls in ["isalnum", "isalpha", "isdigit", "isspace", "islower", "isupper", "istitle", "isnumeric", "isdecimal", "isascii"]:
    mask_case("class_" + cls, 'column_is_text_class(C, "%s")' % cls, getattr(SER.str, cls)())
# TEXT-12
text_case("repeat", 'column_repeat(C, 2)', SER.str.repeat(2))
other = pd.Series(["1", None, "3"] * 6, dtype="str")
OTHER = 'column_text_opt("o", [%s])' % ", ".join("None" if pd.isna(v) else "Some(%s)" % g(v) for v in other)
CASES.append(("concat_text", "cells(unwrap(column_concat_text([%s, %s], \"-\", None)))" % (COL, OTHER), lit(list(SER.str.cat(other, sep="-")))))
CASES.append(("concat_text_na_rep", "cells(unwrap(column_concat_text([%s, %s], \"-\", Some(\"?\"))))" % (COL, OTHER), lit(list(SER.str.cat(other, sep="-", na_rep="?")))))
CASES.append(("cat_all", "unwrap(column_cat_all(%s, \"+\")) == %s" % (COL, g(SER.str.cat(sep="+"))), None))
# TEXT-14
text_case("normalize_nfkc", 'column_normalize(C, "NFKC")', SER.str.normalize("NFKC"))
text_case("normalize_nfd", 'column_normalize(C, "NFD")', SER.str.normalize("NFD"))
tab = {"o": "0", "-": "", "a": "AA"}
text_case("translate", 'column_translate(C, {"o": "0", "-": "", "a": "AA"})', pd.Series([None if v is None else v.translate(str.maketrans(tab)) for v in S]))
WRAP = ["The quick brown fox jumps over the lazy dog", "a-well-known state-of-the-art thing", "supercalifragilisticexpialidocious word", "tab\there  two  spaces", "  leading and trailing  ", "em--dash and-- more", None, ""]
WCOL = 'column_text_opt("w", [%s])' % ", ".join("None" if v is None else "Some(%s)" % g(v) for v in WRAP)
for width in (10, 16, 25):
    expected = [None if v is None else "\n".join(textwrap.wrap(v, width)) for v in WRAP]
    CASES.append(("wrap_%d" % width, "cells(unwrap(column_wrap(%s, %d)))" % (WCOL, width), lit(expected)))
# TEXT-15
dummies = SER.str.get_dummies(",")
CASES.append(("dummies", None, (COL, ['cells(gcol(frame, "%s")) == %s' % (c, lit([int(x) for x in dummies[c]])) for c in dummies.columns])))
CASES[-1] = ("dummies", None, ("column_text_dummies(%s, \",\")" % COL, CASES[-1][2][1]))

if __name__ == "__main__":
    out = []
    for name, expr, expected in CASES:
        if expr is None:
            call, parts = expected
            body = "    let frame = unwrap(%s)\n" % call + "".join("    assert(%s)\n" % p for p in parts)
            out.append("fn test_text_pandas_%s() -> Unit:\n%s" % (name, body))
        elif expected is None:
            out.append("fn test_text_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))
        else:
            out.append("fn test_text_pandas_%s() -> Unit:\n    assert(%s == %s)\n" % (name, expr, expected))
    print("\n".join(out))
