"""Writes packages/frames/fixtures/binary/hdf5/v1/v1_*.h5: files with a version 1 superblock, which the library writes when the B-tree
constants are not the defaults (here through H5Pset_istore_k and H5Pset_sym_k, called on the library h5py ships). The chunk B-tree
has many levels (K 2), and a group has many links in a symbol table of small leaves. tests_hdf5_v1.gu reads them and changes a key."""
import ctypes
import glob
import os
import sys

import h5py
import numpy as np
from h5py import h5f, h5p

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402

OUT = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "v1")
LIB = ctypes.CDLL(glob.glob(os.path.join(h5py.__path__[0], ".dylibs", "libhdf5.3*dylib"))[0])


def make(name, istore, sym, userblock=0):
    path = os.path.join(OUT, "v1_%s.h5" % name)
    if os.path.exists(path):
        os.remove(path)
    fcpl = h5p.create(h5p.FILE_CREATE)
    assert LIB.H5Pset_istore_k(ctypes.c_int64(int(fcpl.id)), ctypes.c_uint(istore)) == 0
    assert LIB.H5Pset_sym_k(ctypes.c_int64(int(fcpl.id)), ctypes.c_uint(sym[0]), ctypes.c_uint(sym[1])) == 0
    if userblock:
        fcpl.set_userblock(userblock)
    fapl = h5p.create(h5p.FILE_ACCESS)
    fapl.set_libver_bounds(h5f.LIBVER_EARLIEST, h5f.LIBVER_LATEST)
    fid = h5f.create(path.encode(), h5f.ACC_TRUNC, fcpl=fcpl, fapl=fapl)
    f = h5py.File(fid)
    r = np.random.default_rng(4)
    f.create_dataset("chunked", data=np.arange(3000, dtype="i8"), chunks=(7,), maxshape=(None,))
    f.create_dataset("zipped", data=r.integers(0, 100, 5000).astype("i8"), chunks=(50,), compression="gzip")
    f.create_dataset("plain", data=np.linspace(0, 1, 40))
    g = f.create_group("many")
    for i in range(300):
        g.create_dataset("item_%03d" % i, data=np.array([i, i + 1]))
    f.close()
    return path


def main():
    os.makedirs(OUT, exist_ok=True)
    for name, istore, sym, ub in (("istore2", 2, (2, 2), 0), ("istore20", 20, (8, 6), 0), ("userblock", 3, (4, 4), 1024)):
        p = make(name, istore, sym, ub)
        with open(p, "rb") as fh:
            fh.seek(ub)
            head = fh.read(12)
        assert head[8] == 1, "superblock version %d" % head[8]
        print(os.path.basename(p), os.path.getsize(p))


if __name__ == "__main__":
    main()
