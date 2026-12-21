"""Writes packages/frames/fixtures/binary/hdf5/preserve/pres.h5: a file with things the Guion writer does not make but must keep when it
changes one key (tests_hdf5_preserve.gu changes copies of it; verify_hdf5_preserved.py compares them with the original): a
PyTables table with a blosc filter and a column index, a fixed store with a blosc VLArray, attributes of variable length, a hard link
and a soft link, object references, a null dataspace, a scale-offset and a fletcher32 dataset, an enum, a compound and lzf data.
Run it with the venv of this directory."""
import os
import sys
import warnings

import h5py
import numpy as np
import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402

warnings.simplefilter("ignore")
OUT = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "preserve")
os.makedirs(OUT, exist_ok=True)


def main():
    path = os.path.join(OUT, "pres.h5")
    if os.path.exists(path):
        os.remove(path)
    n = 500
    rng = np.random.default_rng(1)
    df = pd.DataFrame({"a": rng.integers(0, 100, n), "b": rng.normal(size=n), "s": ["x%d" % (i % 7) for i in range(n)]})
    df.to_hdf(path, key="old", format="table", data_columns=["a", "s"], complib="blosc:lz4", complevel=5)
    with pd.HDFStore(path) as st:
        st.create_table_index("old", columns=["a"], optlevel=9, kind="full")
    df.to_hdf(path, key="zt", format="table", data_columns=["a", "s"], complib="zlib", complevel=4)
    with pd.HDFStore(path) as st:
        st.create_table_index("zt", columns=["a", "s"], optlevel=6, kind="medium")
    df.to_hdf(path, key="fx", format="fixed", complib="blosc:zstd", complevel=3)
    df.iloc[:20].to_hdf(path, key="grp/inner", format="table", data_columns=True)
    with h5py.File(path, "r+") as f:
        f.attrs["file_note"] = "hello"
        g = f.create_group("extra")
        g.attrs["gnote"] = np.arange(3)
        d = g.create_dataset("lzfset", data=np.arange(1000, dtype="i4"), chunks=(100,), compression="lzf")
        d.attrs["u"] = "x"
        g.create_dataset("scale", data=np.linspace(0, 1, 100), chunks=(10,), scaleoffset=3)
        f["hard"] = g["lzfset"]
        f["extra/soft"] = h5py.SoftLink("/extra/lzfset")
        g.create_dataset("vl", data=np.array(["a", "bb", "ccc"], dtype=h5py.string_dtype()))
        g.create_dataset("cmp", data=np.zeros(3, dtype=[("x", "i4"), ("y", "f8")]))
        g.create_dataset("enum", data=np.array([0, 1, 0], dtype="i1"), dtype=h5py.enum_dtype({"A": 0, "B": 1}, basetype="i1"))
        g.create_dataset("fletch", data=np.arange(300, dtype="i8"), chunks=(50,), fletcher32=True, shuffle=True, compression="gzip")
        refs = g.create_dataset("refs", (2,), dtype=h5py.ref_dtype)
        refs[0] = g["lzfset"].ref
        refs[1] = g["scale"].ref
        g.create_dataset("empty", data=h5py.Empty("f8"))
        g.attrs["refattr"] = g["lzfset"].ref
    # a file of the newest format: superblock 3, a group of many links (kept as a dense group), attributes
    latest = os.path.join(OUT, "latest.h5")
    if os.path.exists(latest):
        os.remove(latest)
    with h5py.File(latest, "w", libver="latest") as f:
        g = f.create_group("many")
        g.attrs["note"] = "many links"
        for i in range(30):
            g.create_dataset("d%02d" % i, data=np.arange(i + 1, dtype="i4"))
        g["soft"] = h5py.SoftLink("/many/d03")
        f.create_dataset("top", data=np.arange(5.0))
    print(os.path.getsize(path), os.path.getsize(latest))


if __name__ == "__main__":
    main()
