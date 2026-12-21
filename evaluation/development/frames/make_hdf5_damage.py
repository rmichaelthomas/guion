"""Writes the small HDF5 fixtures that tests_hdf5_damaged.gu cuts and flips (packages/frames/fixtures/binary/hdf5/damage):
a fixed and a table store from pandas, a store written by Guion's own writer is made inside the tests, and a file whose attribute
is a huge fractal heap object. Run it with the venv of this directory."""
import os
import sys
import warnings

import h5py
import numpy as np
import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402

warnings.simplefilter("ignore")
OUT = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "damage")
os.makedirs(OUT, exist_ok=True)
for f in os.listdir(OUT):
    os.remove(os.path.join(OUT, f))
df = pd.DataFrame({"a": [1, 2, 3], "b": [1.5, np.nan, 2.5], "s": ["x", "yy", None], "t": pd.to_datetime(["2020-01-01", "2020-01-02", None])},
                  index=pd.Index(["r1", "r2", "r3"], name="k"))
df.to_hdf(os.path.join(OUT, "fixed.h5"), key="f", format="fixed", complevel=1, complib="zlib")
df.to_hdf(os.path.join(OUT, "table.h5"), key="t", format="table", data_columns=["a", "s"], complevel=1, complib="zlib")
with h5py.File(os.path.join(OUT, "huge.h5"), "w", libver="latest") as f:
    d = f.create_dataset("d", data=np.arange(5))
    d.attrs["big"] = np.arange(70000, dtype="u1")
    for i in range(12):
        d.attrs["a%d" % i] = np.arange(10) + i
for name, kw in (("cycle_new.h5", {"libver": "latest"}), ("cycle_old.h5", {})):
    with h5py.File(os.path.join(OUT, name), "w", **kw) as f:
        g = f.create_group("g")
        g["x"] = np.arange(3)
        g["loop"] = g
        f["root_again"] = f["/"]
        f["soft"] = h5py.SoftLink("/g/soft2")
        g["soft2"] = h5py.SoftLink("/soft")
        f["ext"] = h5py.ExternalLink("nothing.h5", "/x")
import shutil
shutil.copy(os.path.join(c.PKG, "fixtures", "binary", "hdf5", "raw", "idx_implicit.h5"), OUT)
for f in sorted(os.listdir(OUT)):
    print(f, os.path.getsize(os.path.join(OUT, f)))
