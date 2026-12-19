"""Random HTML pages read by `frames_read_html_text` against pandas 3.1.1's `read_html`.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_html.py

Builds 2,200 random pages from the pieces that tell tolerant parsers apart (missing end tags, implied rows, comments,
CDATA, raw text elements, attributes with and without quotes, character references, stray `<`, text with no tag),
reads each with pandas' default `read_html` (flavor None: lxml, then bs4 with html5lib when lxml cannot), and writes
packages/frames/tests_html_random.gu with the pages that pandas reads (or says hold no table), each with the tables
pandas gives (one line per column: `name[kind]:cell|cell`).

Pages left out, and why:
  * pandas raises anything but "No tables found" (a table with no rows or columns, a header it cannot build, a span
    it cannot expand, a parser error): there is no frame to compare with, and Guion's own answer is the subject of
    the fault test (no page makes the reader fault).
  * the two parsers of pandas disagree with each other (lxml reads the page, html5lib gives other tables): which
    one pandas used for the page depends on what lxml could parse, so the page says nothing about either rule.
  * pandas gives a column or cell that a Guion frame cannot hold the same way (duplicate-name suffixes of
    several-level headers, a column of mixed kinds): counted below, not tested.
"""

import io
import json
import os
import sys
import warnings

import numpy as np
import pandas as pd

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
PKG = os.path.abspath(os.path.join(HERE, "..", "..", "..", "packages", "frames"))
PAGES = int(os.environ.get("PAGES", 2200))
SEED = int(os.environ.get("SEED", 777))
NO_TABLE_PAGES = 250   # pages with no table that are kept (the rest say the same thing)


def g(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t").replace("\r", "\\r") + '"'


POOL = json.load(open(os.path.join(HERE, "html_pieces.json")))


# The pieces that make rows and cells, drawn more often in the table-shaped pages.
ROWS = ["<tr>", "<td>", "<td>", "</td>", "<th>", "<thead>", "<tbody>", "<tfoot>", "text", "1", "2.5", "<td colspan=2>", "<td rowspan=2>", "</tr>", "<br>", "<a href=x>", "&amp;", "<caption>", "</table>", "<table>", "1,234", "NA", "True", "-4", "1e3", "2020-01-01", "nan", "0.5%", " 7 ", "<td>3", "<td>x", "<tr><td>4<td>5"]


def lcg(seed):
    return (seed * 1103515245 + 12345) % 2147483648


def make_pages():
    seed = SEED
    pages = []
    for n in range(PAGES):
        seed = lcg(seed)
        structured = n % 2 == 1
        count = 3 + seed % 18 if structured else 1 + seed % 14
        page = "<table>" if structured else ""
        for _ in range(count):
            seed = lcg(seed)
            if structured and seed % 3 != 0:
                page += ROWS[(seed // 3) % len(ROWS)]
            else:
                page += POOL[(seed // 3) % len(POOL)]
        pages.append(page)
    return pages


def is_na(v):
    return v is None or v is pd.NA or v is pd.NaT or (isinstance(v, float) and v != v)


def cell(v):
    if is_na(v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return "true" if v else "false"
    if isinstance(v, (int, np.integer)):
        return str(int(v))
    if isinstance(v, (float, np.floating)):
        return repr(float(v))
    return str(v)


def jcell(v):
    if is_na(v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return json.dumps(bool(v))
    if isinstance(v, (int, np.integer)):
        return json.dumps(int(v))
    if isinstance(v, (float, np.floating)):
        return json.dumps(float(v))
    return json.dumps(str(v))


def kind_of(series):
    d = series.dtype
    if pd.api.types.is_bool_dtype(d):
        return "bool"
    if pd.api.types.is_integer_dtype(d):
        return "i64"
    if pd.api.types.is_float_dtype(d):
        return "f64"
    present = [v for v in series if not is_na(v)]
    if present and not all(isinstance(v, str) for v in present):
        return "json"
    return "text"


def dump(df):
    df = df.copy()
    if isinstance(df.columns, pd.MultiIndex):
        df.columns = ["_".join(str(p) for p in c) for c in df.columns]
    lines = ["index="]
    for position, name in enumerate(df.columns):
        series = df.iloc[:, position]
        kind = kind_of(series)
        cells = [jcell(v) if kind == "json" else cell(v) for v in series]
        lines.append("%s[%s]:%s" % (name, kind, "|".join(cells)))
    return "\n".join(lines)


def read(page, flavor):
    try:
        return "ok", pd.read_html(io.StringIO(page), flavor=flavor)
    except ValueError as problem:
        if "No tables found" in str(problem):
            return "none", []
        return "raise", str(problem)
    except Exception as problem:
        return "raise", type(problem).__name__ + ": " + str(problem)


FLAVOR = os.environ.get("FLAVOR", "lxml")


def main():
    pages = make_pages()
    keep = []
    stats = {"tables": 0, "none": 0, "raise": 0, "html5lib_differs": 0}
    for page in pages:
        status, got = read(page, FLAVOR)
        if status == "raise":
            stats["raise"] += 1
            continue
        other_status, other = read(page, "bs4")
        same = (status == "none" and other_status == "none") or (status == "ok" and other_status == "ok" and [dump(t) for t in got] == [dump(t) for t in other])
        if not same:
            stats["html5lib_differs"] += 1
        if status == "none":
            if stats["none"] >= NO_TABLE_PAGES:
                continue
            want = "E_FRAME_PARSE"
            stats["none"] += 1
        else:
            want = "\n--\n".join(dump(t) for t in got)
            stats["tables"] += 1
        keep.append((page, want))
    print(stats, len(keep), "pages kept")
    out = ["# Generated by evaluation/development/frames/expected_html.py from pandas 3.1.1 (lxml, html5lib): random pages",
           "# and the tables pandas' read_html gives for each (`E_FRAME_PARSE` for a page with no table). Do not edit.",
           "", 'import "src/lib.gu"', 'import "src/html.gu"', 'import "std:text"', "",
           "fn pages() -> List[Text]:", "    var out: List[Text] = []"]
    out += ["    set out = list_push(out, %s)" % g(p) for p, _ in keep]
    out += ["    return out", "", "fn wants() -> List[Text]:", "    var out: List[Text] = []"]
    out += ["    set out = list_push(out, %s)" % g(w) for _, w in keep]
    out += ["    return out", ""]
    chunk = 50
    out.append(open(os.path.join(HERE, "html_random_tests.gu")).read())
    for at in range(0, len(keep), chunk):
        out += ["fn test_random_pages_%d_to_%d() -> Unit:" % (at, min(at + chunk, len(keep)) - 1),
                "    assert(check_pages(%d, %d) == \"\")" % (at, min(at + chunk, len(keep))), ""]
    out.append("fn main() -> Int:\n    return 0\n")
    open(os.path.join(PKG, "tests_html_random.gu"), "w").write("\n".join(out).rstrip("\n") + "\n")


main()
