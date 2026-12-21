"""Generates packages/frames/tests_hdf5_where.gu: the `where` selections of tables, evaluated by pandas (PyTables) on tables with
missing values, zones, categories, periods, durations and a multi-index, and by Guion's own evaluator. Every expression pandas
accepts must give the rows pandas gives; the file it writes is packages/frames/fixtures/binary/hdf5/where/where.h5. Run it with the
venv of this directory."""
import os
import sys
import warnings

import numpy as np
import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402
import expected_hdf5_pandas as base  # noqa: E402

warnings.simplefilter("ignore")
DIR = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "where")
PATH = os.path.join(DIR, "where.h5")
REL = "fixtures/binary/hdf5/where/where.h5"
cases = c.Cases("pandas where selections", "expected_hdf5_where.py")


def q(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def frames():
    n = 60
    r = np.random.default_rng(3)
    t = pd.DataFrame({
        "i": r.integers(-5, 10, n),
        "f": np.where(r.random(n) < .2, np.nan, np.round(r.normal(size=n), 1)),
        "s": [["a", "b", "c d", "é", "", "B"][j] for j in r.integers(0, 6, n)],
        "sn": [None if r.random() < .2 else ["u", "v"][j] for j in r.integers(0, 2, n)],
        "d": pd.date_range("2020-01-01", periods=n, freq="D"),
        "dz": pd.date_range("2020-01-01", periods=n, freq="D", tz="US/Eastern"),
        "td": pd.to_timedelta(np.arange(n), unit="h"),
        "b": r.random(n) < .5,
        "c": pd.Categorical([["x", "y", "z"][j] for j in r.integers(0, 3, n)]),
    }, index=pd.date_range("2021-01-01", periods=n, freq="12h", name="when"))
    t.loc[t.index[3], "d"] = pd.NaT
    t.loc[t.index[5], "td"] = pd.NaT
    mi = pd.DataFrame({
        "x": np.where(r.random(30) < .2, np.nan, np.round(r.normal(size=30), 1)),
        "s": [None if r.random() < .2 else ["p", "q"][j] for j in r.integers(0, 2, 30)],
    }, index=pd.MultiIndex.from_arrays([[["a", "b", "c"][j] for j in r.integers(0, 3, 30)], r.integers(0, 6, 30)], names=["lv", "num"]))
    pt = pd.DataFrame({
        "per": pd.period_range("2020-01", periods=24, freq="M"),
        "dur": pd.to_timedelta(np.arange(24) * 7, unit="h"),
        "k": np.arange(24),
    })
    pt.loc[4, "dur"] = pd.NaT
    es = pd.DataFrame({"s": ["x\\y", "a\nb", "A", "\u00f1", "a\tb", "a'b", 'q"r', "x\\", "\x07", "é", "xy"], "k": np.arange(11)})
    return {"t": t, "mi": mi, "pt": pt, "es": es}


T_WHERE = ["i>3", "i>=3 & i<7", "i==4 | i==5", "i!=4", "~(i>3)", "(i>3) & ~(i>6)", "i>3 & i<7 | i==-2", "i in [1,2,3]", "i not in [1,2,3]",
           "f>0", "f<0.5", "f==0.1", "f!=0.1", "f>0 | f<0", "f<=0.1", "f>=-0.1", "f in [0.1,0.2]",
           "s=='a'", "s!='a'", "s=='c d'", "s=='é'", "s==''", "s in ['a','B']", "s>'b'", "s<'b'", "s>='b'", "s<='b'", 's=="a"',
           "sn=='u'", "sn!='u'", "sn>'a'", "sn<'u'", "sn=='nan'", "sn in ['u','v']", "sn not in ['u']",
           "d>'2020-01-10'", "d>=Timestamp('2020-01-10')", "d>20200110", "d<'20200105'", "d==Timestamp('2020-01-04')", "d!=Timestamp('2020-01-04')",
           "d>pd.Timestamp('2020-02-01')", "d==NaT", "d>=pd.Timestamp(2020,1,10)", "d>'2020-01-10 05:00'", "d<'2020-01-05'", "d!='2020-01-05'",
           "dz>Timestamp('2020-01-10',tz='US/Eastern')", "dz>'2020-01-10'", "dz<Timestamp('2020-01-10 05:00',tz='UTC')", "dz>Timestamp('2020-01-10')",
           "td>Timedelta('2 days')", "td<'1 days'", "td>=pd.Timedelta(hours=10)", "td>'05:00:00'", "td==Timedelta('3 hours')", "td<Timedelta('2 days 05:00:00')",
           "b==True", "b==False", "b!=True", "b>0", "b==1", "i>True",
           "c=='x'", "c in ['x','y']", "c!='x'", "c not in ['x']",
           "index>'2021-01-10'", "index<Timestamp('2021-01-05')", "index>=Timestamp('2021-01-05') & index<'2021-01-07'", "when>'2021-01-10'",
           "when==Timestamp('2021-01-02 12:00')", "when<=pd.Timestamp('2021-01-03')",
           "i>3 & s=='a'", "(i>3 | s=='a') & b==True", "(d>'2020-01-10') & (index<'2021-01-20')", "i>100", "i<-100", "i>3 & i<3",
           "i>3 and i<7", "i>3 or i<2", "i=3", "i>0x3", "i>1e1", "i>-3", "i>-3.5", "i==4 or i==5 and s=='a'", "(i>3)", "((i>3))",
           "i>3 & i<7 & i!=5", "i>3 & ~(s=='a')", "columns=['i']", "columns=['i','f']", "s in ('a','b')", "i in (1,2)", "i == [1,2]", "s=='a' | s=='b'",
           "f>1e0", "f<-0.5", "f>.5"]
MI_WHERE = ["lv=='a'", "lv!='a'", "num>2", "lv in ['a','b']", "lv=='a' & num>2", "lv=='a' | num==0", "x>0", "x!=0.1", "x<0 | x>0", "s=='p'", "s!='p'",
            "s>'a'", "lv>'a'", "lv<'c'", "num in [1,2,3]", "(lv=='b') & (x>0)", "~(lv=='a')", "num==3 & lv>='b'", "index>2", "lv=='z'", "num>=5 & s=='q'"]
PT_WHERE = ["k>10", "dur>Timedelta('2 days')", "dur<'2 days'", "dur==NaT", "dur!='1 days'", "dur>='30:00:00'", "dur>0", "per>5", "per>'2020-06'", "per==Period('2020-03')",
            "k>5 & dur>'1 days'", "index>3", "index<10 & k>2", "dur in [Timedelta('7 hours')]", "dur<Timedelta(hours=100)"]


ES_WHERE = [r"s=='x\\y'", r"s=='x\y'", r"s=='a\nb'", r"s=='\x41'", r"s=='\u00f1'", r"s=='a\tb'", r"s=='a\'b'", r's=="a\'b"', r's=="q\"r"', r"s=='x\\'",
            r"s=='\a'", r"s=='\007'", r"s=='\101'", r"s=='\U000000f1'", r"s in ['x\y','A']", r"s!='\y'", r"s=='\xZ'",
            r"s=='\u12'", r"s=='\z'",
            r"s==r'x\y'", r"s!=r'x\y'", r's==r"x\y"', r"s in [r'x\y','A']", r"s==R'x\y'", r"s==r'a\'b'", r"s==r'a\nb'", r"s==r'\x41'"]
TZ_WHERE = ["dz>Timestamp('2020-01-10 05:00+00:00')", "dz>Timestamp('2020-01-10 05:00:00-05:00')", "dz>Timestamp('2020-01-10T05:00:00Z')", "dz==Timestamp('2020-01-04 05:00+00:00')",
            "dz>'2020-01-10 05:00+00:00'", "dz>='2020-01-10 05:00:00-05:00'", "d>Timestamp('2020-01-10 05:00+00:00')", "dz>NaT", "dz<NaT", "dz==NaT", "dz!=NaT",
            "d>NaT", "d<NaT", "d>=NaT", "d!=NaT", "td>NaT", "td!=NaT", "td==NaT", "f==nan", "f!=nan", "f>nan", "i==nan", "sn==nan", "s==nan", "i>NaT", "f>NaT",
            "d<=NaT", "dz<=NaT", "td<=NaT", "d>Timestamp('NaT')", "d==Timestamp('NaT')", "d!=Timestamp('NaT')", "d<=Timestamp('NaT')", "d>='NaT'", "d>'NaT'", "d<='NaT'",
            "d=='NaT'", "d!='NaT'", "dz>'NaT'", "dz<='NaT'", "dz==Timestamp('NaT')", "td>Timedelta('NaT')", "td<=Timedelta('NaT')", "td=='NaT'", "d in ['NaT']",
            "d in [Timestamp('NaT')]", "d in [NaT, '2020-01-04']", "d not in ['NaT']",
            "dz>Timestamp('2020-01-10',tz='UTC')", "dz>pd.Timestamp('2020-01-10 05:00', tz='Asia/Tokyo')", "index>Timestamp('2021-01-10 05:00+00:00')"]


def main():
    os.makedirs(DIR, exist_ok=True)
    if os.path.exists(PATH):
        os.remove(PATH)
    fr = frames()
    with pd.HDFStore(PATH, mode="w") as s:
        for k, df in fr.items():
            s.put(k, df, format="table", data_columns=True)
    n = 0
    for key, wheres, cols in (("t", T_WHERE + TZ_WHERE, ["i", "f"]), ("mi", MI_WHERE, ["x", "s"]), ("pt", PT_WHERE, ["k", "dur"]), ("es", ES_WHERE, ["k"])):
        for w in wheres:
            columns = None if w.startswith("columns=") else cols
            try:
                got = pd.read_hdf(PATH, key, where=w, columns=columns)
            except Exception as e:  # pandas does not accept it: no case (Guion may answer or refuse)
                print("pandas refuses", key, repr(w), type(e).__name__)
                continue
            call_cols = "[%s]" % ", ".join(q(x) for x in (columns or []))
            cases.case_lines("where_%s_%03d" % (key, n), 'frame_read_hdf_with("%s", "%s", HdfReadOptions(%s, None, None, %s, ""))' % (REL, key, call_cols, q(w)),
                             base.lines_of(got))
            n += 1
    # an index level named like a column (pandas allows it in `fixed`, and for one index in `table`) is read as NAME_level
    dup = pd.DataFrame({"b": [1, 2, 3], "v": [1.5, 2.5, 3.5]}, index=pd.MultiIndex.from_arrays([["x", "y", "z"], [1, 2, 3]], names=["a", "b"]))
    one = pd.DataFrame({"b": [1, 2, 3]}, index=pd.Index(["x", "y", "z"], name="b"))
    path = os.path.join(DIR, "dups.h5")
    if os.path.exists(path):
        os.remove(path)
    dup.to_hdf(path, key="multi_fixed", format="fixed")
    one.to_hdf(path, key="one_fixed", format="fixed")
    one.to_hdf(path, key="one_table", format="table")
    ren_multi = pd.DataFrame({"b": [1, 2, 3], "v": [1.5, 2.5, 3.5]}, index=pd.MultiIndex.from_arrays([["x", "y", "z"], [1, 2, 3]], names=["a", "b_level"]))
    ren_one = pd.DataFrame({"b": [1, 2, 3]}, index=pd.Index(["x", "y", "z"], name="b_level"))
    for key, want in (("multi_fixed", ren_multi), ("one_fixed", ren_one), ("one_table", ren_one)):
        cases.case_lines("dup_level_%s" % key, 'frame_read_hdf("fixtures/binary/hdf5/where/dups.h5", "%s")' % key, base.lines_of(want))
    cases.write(os.path.join(c.PKG, "tests_hdf5_where.gu"), imports=("src/lib.gu", "std:text", "std:fs"))


if __name__ == "__main__":
    main()
