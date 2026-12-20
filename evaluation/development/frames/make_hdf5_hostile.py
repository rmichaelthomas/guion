"""Writes the HDF5 fixtures of tests_hdf5_hostile.gu (packages/frames/fixtures/binary/hdf5/hostile): files whose structures are
hostile by design: pickles that copy a list again and again, pop or append a hundred thousand times, or name a memo slot near
the end of the file, and the structures of make_hdf5_hostile_structures (huge dimensions, counts and loops). Run it with the venv
of this directory."""
import os
import shutil
import sys
import warnings

import h5py
import numpy as np
import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402

warnings.simplefilter("ignore")
OUT = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "hostile")
os.makedirs(OUT, exist_ok=True)


def pickled(name, src):
    """A fixed store with an object column whose pickle is replaced by `src`."""
    path = os.path.join(OUT, name + ".h5")
    pd.DataFrame({"o": pd.Series(["a", "b", None], dtype=object)}, index=pd.Index(["r1", "r2", "r3"], name="k")).to_hdf(path, key="k", format="fixed")
    with h5py.File(path, "r+") as f:
        f["k/block0_values"][0] = np.frombuffer(src, dtype=np.uint8)


def main():
    for f in os.listdir(OUT):
        os.remove(os.path.join(OUT, f))
    # DUP of a list of a thousand items, a hundred thousand times: a copy each made gigabytes
    pickled("pickle_dup", b"\x80\x02(" + b"K\x00" * 1000 + b"l" + b"2" * 100000 + b".")
    pickled("pickle_pop", b"\x80\x02" + b"N" * 200000 + b"0N" * 20000 + b".")
    pickled("pickle_append", b"\x80\x02]" + b"K\x00a" * 40000 + b".")
    pickled("pickle_nest", b"\x80\x02" + b"]" * 100000 + b"a" * 99999 + b".")
    pickled("pickle_memo", b"\x80\x02N" + b"r\xfe\xff\xff\x7f" + b".")
    pickled("pickle_text_escapes", b"\x80\x02V" + b"\\u00e9" * 30000 + b"\n.")
    # an infinity in the second float column: the error must name the column by its name
    inf = pd.DataFrame({"y": [1.0, 2.0], "x": [1.0, float("inf")]}, index=pd.Index(["r1", "r2"], name="k"))
    inf.to_hdf(os.path.join(OUT, "inf_fixed.h5"), key="k", format="fixed")
    inf.to_hdf(os.path.join(OUT, "inf_table.h5"), key="k", format="table", data_columns=True)
    for f in sorted(os.listdir(OUT)):
        print(f, os.path.getsize(os.path.join(OUT, f)))


if __name__ == "__main__":
    main()
