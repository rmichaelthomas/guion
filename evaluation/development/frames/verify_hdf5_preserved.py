"""Compares each file tests_hdf5_preserve.gu changed (fixtures/binary/hdf5/_written/preserve_*.h5) with the original it was made from
(fixtures/binary/hdf5/preserve/pres.h5) through h5py: every object the change did not name must have the same attributes (also those
of variable length and the references), the same shape, type, chunks, filters, data and links; the file must open with pandas and
PyTables; and the column indexes of the tables that were not changed must still be there. Run it after the Guion tests with the venv of
this directory."""
import glob
import os
import sys
import warnings

import h5py
import numpy as np
import pandas as pd
import tables

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402

warnings.simplefilter("ignore")
BASE = os.path.join(c.PKG, "fixtures", "binary", "hdf5")
ORIGINAL = os.path.join(BASE, "preserve", "pres.h5")
CHANGED = {"newkey": ["newkey"], "nested": ["grp/second"], "replace": ["fx"], "append": ["zt"], "remove": ["grp/inner"]}
bad = []


def plain(x):
    if isinstance(x, h5py.Reference):
        return "ref"
    return np.asarray(x).tolist()


def dump(path):
    out = {}
    with h5py.File(path, "r") as f:
        out["/@"] = {k: plain(v) for k, v in f.attrs.items()}

        def visit(name, o):
            e = {"attrs": {k: plain(v) for k, v in o.attrs.items()}}
            if isinstance(o, h5py.Dataset):
                p = o.id.get_create_plist()
                e.update(shape=o.shape, dtype=str(o.dtype), chunks=o.chunks, filters=[p.get_filter(i)[:1] + tuple(p.get_filter(i)[2]) for i in range(p.get_nfilters())])
                ids = [p.get_filter(i)[0] for i in range(p.get_nfilters())]
                if not any(i in (307, 305, 32001) for i in ids):
                    try:
                        x = o[()]
                        e["data"] = repr(x)[:4000] if o.dtype.kind != "O" else repr(list(x))[:400]
                    except Exception as ex:  # noqa: BLE001
                        e["data"] = "ERR " + str(ex)[:60]
            out[name] = e

        f.visititems(visit)
        for k in ["hard", "extra/soft"]:
            if k in f:
                out["link:" + k] = str(f.get(k, getclass=True, getlink=True))
        # a hard link shares its object
        out["same:hard"] = f["hard"].id == f["extra/lzfset"].id if "hard" in f and "extra/lzfset" in f else None
    return out


def dump_all(path):
    out = {}
    with h5py.File(path, "r") as f:
        def visit(name, o):
            e = {"attrs": {k: plain(v) for k, v in o.attrs.items()}}
            if isinstance(o, h5py.Dataset):
                e.update(shape=o.shape, dtype=str(o.dtype), data=o[()].tolist() if o.dtype.kind != "O" else None)
            else:
                e["group"] = True
                e["members"] = sorted(m for m in o.keys() if not (name + "/" + m).startswith("many/new"))
                e["soft"] = [str(o.get(m, getlink=True)) for m in sorted(o.keys()) if m == "soft"]
            out[name] = e

        f.visititems(visit)
    return out


def main():
    before = dump(ORIGINAL)
    for name, touched in CHANGED.items():
        path = os.path.join(BASE, "_written", "preserve_%s.h5" % name)
        if not os.path.exists(path):
            bad.append((name, "missing"))
            continue
        after = dump(path)
        old = open(ORIGINAL, "rb").read()
        new = open(path, "rb").read()
        if new[96:len(old)] != old[96:]:
            bad.append((name, "bytes of the old file changed after the superblock"))
        for k in sorted(before):
            if any(k == t or k.startswith(t + "/") for t in touched):
                continue
            if k in ("/@",) or not k.startswith(("old", "fx", "zt", "grp")) or True:
                if k not in after:
                    bad.append((name, "lost " + k))
                elif before[k] != after[k]:
                    bad.append((name, "changed " + k + ": " + str(before[k])[:100] + " -> " + str(after[k])[:100]))
        for t in touched:
            if name != "remove" and not any(k == t or k.startswith(t + "/") for k in after):
                bad.append((name, "missing new key " + t))
            if name == "remove" and any(k == t or k.startswith(t + "/") for k in after):
                bad.append((name, "still there " + t))
        # pandas and PyTables
        with pd.HDFStore(path, "r") as st:
            for k in st.keys():
                st.get(k)
        with tables.open_file(path) as t:
            for nm, cols in [("old", ["a"]), ("zt", ["a", "s"])]:
                if nm in touched:
                    continue
                tb = t.get_node("/%s/table" % nm)
                for col in cols:
                    if not tb.cols._f_col(col).is_indexed:
                        bad.append((name, "index of %s.%s lost" % (nm, col)))
    latest = os.path.join(BASE, "preserve", "latest.h5")
    for name, touched in [("below", "many/new"), ("top", "new")]:
        path = os.path.join(BASE, "_written", "preserve_latest_%s.h5" % name)
        a, b = dump_all(latest), dump_all(path)
        for k in a:
            if not (touched.startswith(k + "/") and a[k].get("group")) and (k not in b or a[k] != b[k]):
                bad.append(("latest_" + name, "changed " + k))
        if touched not in b:
            bad.append(("latest_" + name, "missing " + touched))
        pd.read_hdf(path, touched)
    for k in ["old", "fx", "zt", "grp/inner"]:
        pd.read_hdf(ORIGINAL, k)
    print("%d files, %d failed" % (len(CHANGED), len(bad)))
    for b in bad:
        print(" ", b)


main()
