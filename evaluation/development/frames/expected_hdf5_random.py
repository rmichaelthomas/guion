"""Generates the random HDF5 fixtures (packages/frames/fixtures/binary/hdf5/random) and packages/frames/tests_hdf5_random.gu: seeded
random frames (every integer width, floats with NaN, text with missing cells, times, durations, categories, and the index kinds) that
pandas 3.1.1 writes in the fixed and the table format. Each test reads a key and compares it with pandas, then writes it with the
Guion writer and reads that back. Run it with the venv of this directory."""
import os
import sys
import warnings

import numpy as np
import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402
import expected_hdf5_pandas as base  # noqa: E402
import expected_hdf5_write as w  # noqa: E402,F401  (its EXTRA helper text)

warnings.simplefilter("ignore")
OUT = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "random")
cases = c.Cases("the random HDF5 fixtures", "expected_hdf5_random.py")
WORDS = ["", "a", "bb", "ccc", "héllo", "中文", "x y", "q" * 20]


def column(rng, kind, n, fixed):
    if kind == "i8":
        return rng.integers(-128, 128, n).astype("int8")
    if kind == "i16":
        return rng.integers(-30000, 30000, n).astype("int16")
    if kind == "i32":
        return rng.integers(-2**31, 2**31 - 1, n).astype("int32")
    if kind == "i64":
        return rng.integers(-2**62, 2**62, n).astype("int64")
    if kind == "u8":
        return rng.integers(0, 256, n).astype("uint8")
    if kind == "u16":
        return rng.integers(0, 65536, n).astype("uint16")
    if kind == "u32":
        return rng.integers(0, 2**32, n).astype("uint32")
    if kind == "f32":
        return (rng.random(n) * 1000 - 500).astype("float32")
    if kind == "f64":
        v = rng.random(n) * 1e6 - 5e5
        v[rng.random(n) < 0.2] = np.nan
        return v
    if kind == "bool":
        return rng.random(n) < 0.5
    if kind == "str":
        v = np.array([WORDS[i] for i in rng.integers(0, len(WORDS), n)], dtype=object)
        v[rng.random(n) < 0.2] = None
        return pd.array(v, dtype="str") if n else pd.array([], dtype="str")
    if kind == "dt":
        v = pd.to_datetime(rng.integers(0, 2 * 10**9, n), unit="s").astype("datetime64[us]")
        return pd.Series(v).mask(pd.Series(rng.random(n) < 0.2)).values
    if kind == "td":
        v = pd.to_timedelta(rng.integers(0, 10**6, n), unit="s").astype("timedelta64[us]")
        return pd.Series(v).mask(pd.Series(rng.random(n) < 0.2)).values
    if kind == "cat":
        return pd.Categorical(np.array(["u", "v", "w", None], dtype=object)[rng.integers(0, 4, n)], categories=["u", "v", "w"])
    raise SystemExit(kind)


def index(rng, kind, n):
    if kind == "range":
        return None
    if kind == "int":
        return pd.Index(rng.permutation(10**6)[:n].astype("int64"), name="i")
    if kind == "str":
        return pd.Index(["k%d" % v for v in rng.permutation(10**4)[:n]], name="s")
    if kind == "dt":
        return pd.DatetimeIndex(pd.to_datetime(np.sort(rng.integers(0, 10**9, n)), unit="s")).as_unit("us").rename("t")
    if kind == "float":
        return pd.Index(rng.random(n))
    if kind == "multi":
        return pd.MultiIndex.from_arrays([["g%d" % (i % 3) for i in range(n)], np.arange(n)], names=["g", "j"])
    raise SystemExit(kind)


KINDS = ["i8", "i16", "i32", "i64", "u8", "u16", "u32", "f32", "f64", "bool", "str", "dt", "td", "cat"]
INDEXES = ["range", "int", "str", "dt", "float", "multi"]


def make(seed, fixed):
    rng = np.random.default_rng(seed)
    n = int(rng.integers(0, 25))
    pick = [k for k in KINDS if not (fixed and k == "cat")]
    kinds = list(rng.choice(pick, size=int(rng.integers(1, 6)), replace=False))
    data = {"c%d_%s" % (i, k): column(rng, k, n, fixed) for i, k in enumerate(kinds)}
    df = pd.DataFrame(data)
    ix = index(rng, str(rng.choice(INDEXES)), n)
    if ix is not None:
        df.index = ix
    return df


def main():
    counter = [0]
    os.makedirs(OUT, exist_ok=True)
    os.makedirs(os.path.join(c.PKG, "fixtures", "binary", "hdf5", "_written"), exist_ok=True)
    for f in os.listdir(OUT):
        os.remove(os.path.join(OUT, f))
    for fmt in ("fixed", "table"):
        path = os.path.join(OUT, fmt + ".h5")
        with pd.HDFStore(path, mode="w", complevel=9, complib="zlib") as s:
            for seed in range(1, 41):
                df = make(seed * 7 + (1 if fmt == "table" else 0), fmt == "fixed")
                if fmt == "table" and len(df) == 0:
                    continue  # pandas writes nothing for a table without rows
                kw = dict(index=False) if fmt == "table" else {}
                try:
                    s.put("r%02d" % seed, df, format=fmt, **kw)
                except (TypeError, ValueError, NotImplementedError) as e:
                    print("skip", fmt, seed, type(e).__name__)
                    s.remove("r%02d" % seed) if "r%02d" % seed in s else None
        print(fmt, os.path.getsize(path))
        with pd.HDFStore(path, mode="r") as s:
            for k in s.keys():
                if "/meta/" in k:
                    continue
                obj = s.get(k)
                name = k.strip("/")
                rel = "fixtures/binary/hdf5/random/%s.h5" % fmt
                cases.case_lines("read_%s_%s" % (fmt, name), 'frame_read_hdf("%s", "%s")' % (rel, name), base.lines_of(obj))
                cases.case_assert("write_%s_%s" % (fmt, name), '    round_trip("random_%s", "%s", "%s", "%s", false, "%s", %d, %s)' % (
                    name, rel, name, fmt, *w.ROTATION[counter[0] % len(w.ROTATION)], c.lst(base.lines_of(obj))))
                counter[0] += 1
    cases.write(os.path.join(c.PKG, "tests_hdf5_random.gu"), imports=("src/lib.gu", "std:text", "std:fs"), extra=w.EXTRA)


main()
