"""Option pairs and triples of `read_spss` (and the pyreadstat options it passes on) against pandas 3.1.1 and pyreadstat 1.3.8.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_spss_options.py

Every combination of convert_categoricals, user_missing and the date conversion, with `usecols` (out of file order), row offsets and limits, an encoding
and the options pyreadstat has beyond those (formats_as_category, formats_as_ordered_category, dates_as_pandas_datetime, metadataonly and the extra
format lists), on files with every kind of variable, missing values, dates and value labels. A case pyreadstat refuses is skipped (and listed).
"""

import itertools
import os
import warnings

import pandas as pd
import pyreadstat

import expected_spss as S
from expected_spss import fx, g, lst, rel

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
SKIPPED = []
_cell_of = S.cell_of


def safe_cell_of(v, kind):
    """As the generator of the other tests, but a timestamp outside the range of nanoseconds (a date of 1582) is written from its microseconds."""
    if kind == "timestamp" and v is not None and v is not pd.NaT and not (isinstance(v, float) and v != v):
        d = pd.Timestamp(v).to_pydatetime()
        text = "%04d-%02d-%02d %02d:%02d:%02d" % (d.year, d.month, d.day, d.hour, d.minute, d.second)
        return text + (".%06d" % d.microsecond if d.microsecond else "")
    return _cell_of(v, kind)


S.cell_of = safe_cell_of


def lines(path, **kw):
    """pandas' read_spss is pyreadstat.read_sav with apply_value_formats=convert_categoricals; `kw` are the options of read_sav."""
    df, meta = pyreadstat.read_sav(path, **kw)
    return S.frame_lines(df, meta if len(df) == 0 else None)


def case(name, file, call_options, **kw):
    try:
        got = lines(fx("in/" + file), **kw)
    except Exception as exc:
        SKIPPED.append((name, str(exc)[:70]))
        return
    S.add(name, 'frame_read_spss_with("%s", %s)' % (rel("in/" + file), call_options), got)


def options_text(cats, missing, dates, columns, offset, limit, extra=""):
    text = "spss_options(%s, %s, %s, %s, %d, %d)" % (str(cats).lower(), str(missing).lower(), str(dates).lower(), lst(columns), offset, limit)
    return extra.replace("O", text) if extra else text


def main_cases():
    files = ["base_c0l.sav", "base_c1b.sav", "base_c2l.sav", "missing_labelled.sav", "formats_c0.sav", "labels_on_date.sav", "pyreadstat_zsav.zsav", "labels_text_sorted.sav"]
    for file in files:
        stem = file.split(".")[0]
        path = fx("in/" + file)
        _, meta0 = pyreadstat.read_sav(path, metadataonly=True)
        names = list(meta0.column_names)
        picked = [names[-1], names[0]] + ([names[len(names) // 2]] if len(names) > 2 else [])
        for cats, missing, dates in itertools.product((True, False), repeat=3):
            for columns, (offset, limit) in itertools.product(((), picked), ((0, 0), (2, 3))):
                if file != "base_c0l.sav" and (offset, limit) == (0, 0) and columns == () and (cats, missing, dates) == (True, False, True):
                    continue
                if file != "base_c0l.sav" and not (cats == missing or dates):
                    continue  # the full cross only on the first file; the others take a spread
                name = "o_%s_%s%s%s%s%s" % (stem, "c" if cats else "", "m" if missing else "", "d" if dates else "", "_cols" if columns else "", "_rows" if limit else "")
                case(name, file, options_text(cats, missing, dates, columns, offset, limit), apply_value_formats=cats, usecols=list(columns) if columns else None,
                     user_missing=missing, disable_datetime_conversion=not dates, row_offset=offset, row_limit=limit)
    for file, enc in (("encoding_1252.sav", "latin-1"), ("encoding_1252.sav", "utf-8"), ("encoding_1251.sav", "cp1251"), ("encoding_932.sav", "shift_jis"), ("enc_opt_1252.sav", "windows-1252")):
        for cats, columns, (offset, limit) in itertools.product((True, False), ((), None), ((0, 0), (1, 2))):
            if columns is None:
                path = fx("in/" + file)
                try:
                    _, m = pyreadstat.read_sav(path, metadataonly=True, encoding=enc)
                    columns = tuple(m.column_names[:1])
                except Exception:
                    columns = ()
            name = "o_enc_%s_%s_%s%s%s" % (file.split(".")[0], enc.replace("-", ""), "c" if cats else "n", "_cols" if columns else "", "_rows" if limit else "")
            case(name, file, "spss_read_with_encoding(%s, %s)" % (options_text(cats, False, True, columns, offset, limit), g(enc)), apply_value_formats=cats,
                 usecols=list(columns) if columns else None, row_offset=offset, row_limit=limit, encoding=enc)


def json_lines(df, meta=None):
    """Like S.frame_lines, with a column of text and numbers (a labelled column read as text) as a `json` column."""
    import json
    import numpy as np
    out = ["index="]
    for name in df.columns:
        col = df[name]
        vals = [v for v in col.tolist() if not (v is None or (isinstance(v, float) and np.isnan(v)) or v is pd.NaT)]
        if col.dtype == object and any(isinstance(v, str) for v in vals) and any(isinstance(v, float) for v in vals):
            cells = ["NA" if (v is None or (isinstance(v, float) and np.isnan(v))) else (json.dumps(v, ensure_ascii=False) if isinstance(v, str) else repr(float(v))) for v in col.tolist()]
            out.append("%s[json]:%s" % (name, "|".join(cells)))
        else:
            out.append(S.frame_lines(df[[name]], meta if len(df) == 0 else None)[1])
    return out


def ext_text(base, as_cat=True, ordered=False, pandas_dates=False, meta_only=False, dates=(), datetimes=(), times=()):
    return "ext_options(%s, %s, %s, %s, %s, %s, %s, %s)" % (base, str(as_cat).lower(), str(ordered).lower(), str(pandas_dates).lower(), str(meta_only).lower(), lst(dates), lst(datetimes), lst(times))


def run_one(path, kw):
    """The frame pyreadstat gives for `kw`, read in a process of its own (pyreadstat keeps the extra format lists from call to call)."""
    import subprocess, sys, json
    code = ("import pyreadstat, sys, json, pickle\nkw = json.loads(sys.argv[2])\ndf, m = pyreadstat.read_sav(sys.argv[1], **kw)\n"
            "sys.stdout.buffer.write(pickle.dumps((df, m.original_variable_types)))")
    done = subprocess.run([sys.executable, "-W", "ignore", "-c", code, path, json.dumps(kw)], capture_output=True)
    if done.returncode != 0:
        raise RuntimeError(done.stderr.decode().strip().splitlines()[-1])
    import pickle
    return pickle.loads(done.stdout)


def case_ext(name, file, base, kw, **o):
    try:
        df, types = run_one(fx("in/" + file), kw)
    except Exception as exc:
        SKIPPED.append((name, str(exc)[:70]))
        return
    class Meta:
        original_variable_types = types
    try:
        lines_ = json_lines(df, Meta)
    except Exception as exc:
        SKIPPED.append((name, "expected " + str(exc)[:50]))
        return
    S.add(name, 'frame_read_spss_with("%s", %s)' % (rel("in/" + file), ext_text(base, **o)), lines_)


def extra_cases():
    files = ["base_c0l.sav", "missing_labelled.sav", "labels_shared.sav", "labels_on_date.sav", "labels_text_sorted.sav", "formats_c0.sav", "formats_c2.sav"]
    for file in files:
        stem = file.split(".")[0]
        names = list(pyreadstat.read_sav(fx("in/" + file), metadataonly=True)[1].column_names)
        picked = [names[-1], names[0]]
        for cats, missing, dates, offset, limit in ((True, False, True, 0, 0), (True, True, True, 1, 3), (False, False, True, 0, 0), (True, False, False, 0, 2)):
            for as_cat, pandas_dates in itertools.product((True, False), repeat=2):
                for columns in ((), picked):
                    base = options_text(cats, missing, dates, columns, offset, limit)
                    kw = dict(apply_value_formats=cats, user_missing=missing, disable_datetime_conversion=not dates, row_offset=offset, row_limit=limit,
                              formats_as_category=as_cat, dates_as_pandas_datetime=pandas_dates)
                    if columns:
                        kw["usecols"] = list(columns)
                    name = "o_x_%s_%s%s%s%s%s%s" % (stem, "c" if cats else "", "m" if missing else "", "d" if dates else "", "" if as_cat else "_text", "_pd" if pandas_dates else "", "_cols" if columns else "")
                    name += "_r%d_%d" % (offset, limit)
                    case_ext(name, file, base, kw, as_cat=as_cat, pandas_dates=pandas_dates)
        # metadata only, alone and with other options
        for columns, (offset, limit) in itertools.product(((), picked), ((0, 0), (1, 2))):
            base = options_text(True, False, True, columns, offset, limit)
            kw = dict(metadataonly=True, apply_value_formats=True, row_offset=offset, row_limit=limit)
            if columns:
                kw["usecols"] = list(columns)
            case_ext("o_meta_only_%s%s_r%d_%d" % (stem, "_cols" if columns else "", offset, limit), file, base, kw, meta_only=True)
    # ordered categories (the sort of the frame by the column shows the order of the categories)
    import expected_spss as X
    cases = {
        "all": ([1, 2, 3, 2], {3.0: "high", 1.0: "low", 2.0: "mid"}),
        "unlabelled": ([1, 9, 5, 2], {2.0: "x", 1.0: "y", 10.0: "z"}),
        "negative": ([1, -3, 5, 2], {2.0: "x", 1.0: "y", 10.0: "z"}),
        "fraction": ([1, 2.5, 1, 2], {2.0: "x", 1.0: "y"}),
        "duplicate": ([1, 2, 1, 2], {1.0: "same", 2.0: "same"}),
        "unused": ([1, 2, 1, 2], {2.0: "x", 1.0: "y", 10.0: "z"}),
        "missing": ([1, None, 3, 2], {3.0: "high", 1.0: "low", 2.0: "mid"}),
    }
    for label, (vals, labels) in cases.items():
        variables = [X.Var("G", 0, vals, "g", ("F", 2, 0)), X.Var("N", 0, list(range(len(vals))), "n", ("F", 2, 0))]
        fname = "ordered_num_%s.sav" % label
        S.write(fname, X.craft_sav(variables, len(vals), 0, False, value_label_sets=[([0], labels, False)]))
        ordered_case("o_ordered_num_" + label, fname)
    scases = {
        "all": (["OSLO", "ROME", "OSLO", "ROME"], {"OSLO": "Oslo", "ROME": "Roma"}),
        "swapped": (["a", "b", "a", "b"], {"a": "Zed", "b": "Alpha"}),
        "unlabelled": (["a", "c", "a", "b"], {"a": "Zed", "b": "Alpha"}),
        "unlabelled_zero": (["a", "0", "a", "b"], {"a": "Zed", "b": "Alpha"}),
        "empty": (["OSLO", "", "OSLO", "ROME"], {"OSLO": "Oslo", "ROME": "Roma"}),
        "duplicate": (["a", "b", "a", "b"], {"a": "Same", "b": "Same"}),
    }
    for label, (vals, labels) in scases.items():
        variables = [X.Var("G", 6, vals, "g", ("A", 6, 0)), X.Var("N", 0, list(range(len(vals))), "n", ("F", 2, 0))]
        fname = "ordered_str_%s.sav" % label
        S.write(fname, X.craft_sav(variables, len(vals), 0, False, value_label_sets=[([0], labels, True)]))
        ordered_case("o_ordered_str_" + label, fname)
    # extra formats: the formats of base_c0l (DATE, DATETIME, TIME, MOYR) and a file with the date-like formats the library does not read as dates
    formats = [("WK", "WKYR"), ("QT", "QYR"), ("MO", "MONTH"), ("WD", "WKDAY"), ("MY", "MOYR"), ("DT", "DTIME"), ("MT", "MTIME"), ("ED", "EDATE")]
    variables = [X.Var(n, 0, [13797216000.0, 13797302400.0, None, 13800000000.5], n.lower(), (f, 10, 0)) for n, f in formats]
    S.write("extra_formats.sav", X.craft_sav(variables, 4, 0, False))
    pairs = [(), ("MOYR",), ("MOYR8",), ("WKYR", "QYR"), ("MONTH", "WKDAY", "DTIME"), ("MTIME", "EDATE", "TIME"), ("DATE", "DATETIME"), ("moyr",), ("F8",), ("A",)]
    for file in ("base_c0l.sav", "extra_formats.sav"):
        stem = file.split(".")[0]
        for kind in ("dates", "datetimes", "times"):
            for names in pairs:
                kwname = {"dates": "extra_date_formats", "datetimes": "extra_datetime_formats", "times": "extra_time_formats"}[kind]
                kw = {kwname: list(names)} if names else {}
                kw["apply_value_formats"] = True
                case_ext("o_extra_%s_%s_%s" % (stem, kind, "_".join(names) or "none"), file, options_text(True, False, True, (), 0, 0), kw, **{kind: names})
        # all three lists, one name in two of them, with pandas datetimes and a column choice
        for dates, datetimes, times in ((("MOYR",), ("TIME",), ("WKYR",)), (("MOYR", "QYR"), ("MOYR",), ()), (("MONTH",), (), ("MONTH",)), ((), ("WKYR", "QYR"), ("MOYR",))):
            for pandas_dates in (False, True):
                kw = dict(extra_date_formats=list(dates), extra_datetime_formats=list(datetimes), extra_time_formats=list(times), dates_as_pandas_datetime=pandas_dates, apply_value_formats=True)
                case_ext("o_extra_%s_all_%s%s" % (stem, "_".join(dates + datetimes + times), "_pd" if pandas_dates else ""), file, options_text(True, False, True, (), 0, 0), kw,
                         pandas_dates=pandas_dates, dates=dates, datetimes=datetimes, times=times)


def ordered_case(name, fname):
    """pyreadstat's ordered categories: the frame sorted by the column (which sorts by the categories) and the cells, or its error."""
    try:
        df, m = pyreadstat.read_sav(fx("in/" + fname), apply_value_formats=True, formats_as_ordered_category=True)
    except Exception as exc:
        S.CASES.append((name, 'frame_read_spss_with("%s", %s)' % (rel("in/" + fname), ext_text(options_text(True, False, True, (), 0, 0), ordered=True)), None, "E_FRAME_VALUE"))
        return
    assert df["G"].cat.ordered
    S.add(name, 'sorted_by_g(frame_read_spss_with("%s", %s))' % (rel("in/" + fname), ext_text(options_text(True, False, True, (), 0, 0), ordered=True)),
          json_lines(df.sort_values("G", kind="stable"), None))


EXTRA_HEADER = '''
fn ext_options(base: SpssReadOptions, as_category: Bool, ordered: Bool, pandas_dates: Bool, metadata_only: Bool, dates: List[Text], datetimes: List[Text], times: List[Text]) -> SpssReadOptions:
    var o = spss_read_with_as_category(base, as_category)
    set o = spss_read_with_ordered(o, ordered)
    set o = spss_read_with_pandas_dates(o, pandas_dates)
    set o = spss_read_with_metadata_only(o, metadata_only)
    return spss_read_with_extra_formats(o, dates, datetimes, times)

# The frame sorted by the column `G` (a category column sorts by the order of its categories).
fn sorted_by_g(got: Result[Frame, StdError]) -> Result[Frame, StdError]:
    match got:
        Ok(frame):
            return frame_sort(frame, ["G"], [true])
        Err(problem):
            return Err(problem)
'''


def emit():
    header = open(os.path.join(HERE, "spss_tests_header.gu")).read().split("\n")
    header[0] = "# Generated by evaluation/development/frames/expected_spss_options.py from pandas 3.1.1 (pyreadstat 1.3.8): option pairs of read_spss. Regenerate with the script; do not edit."
    header[1] = "# (the files are those of fixtures/binary/spss made by expected_spss.py)"
    out = list(header) + EXTRA_HEADER.split("\n")
    seen = set()
    for name, call, lines_, code in S.CASES:
        if name in seen:
            continue
        seen.add(name)
        out.append("")
        out.append("fn test_%s() -> Unit:" % name)
        if code == "meta":
            out.append("    expect_meta(%s, %s, %s)" % (g(name), call, lst(lines_)))
        elif code is not None:
            out.append("    expect_code(%s, %s, %s)" % (g(name), call, g(code)))
        else:
            out.append("    expect(%s, %s, %s)" % (g(name), call, lst(lines_)))
    open(os.path.join(S.PKG, "tests_spss_options.gu"), "w").write("\n".join(out) + "\n")
    print(len(seen), "cases;", len(SKIPPED), "skipped:", SKIPPED[:8])


if __name__ == "__main__":
    S.CASES.clear()
    main_cases()
    extra_cases()
    emit()
