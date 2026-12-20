"""Writes the plain HDF5 files (no pandas layout) the file-layer tests read: h5py (libver earliest and latest) for every
object header, group, datatype and chunk-index kind. The expected content is written by expected_hdf5.py."""
import os
import sys
import numpy as np
import h5py

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "..", "..", "packages", "frames", "fixtures", "binary", "hdf5", "raw")
os.makedirs(OUT, exist_ok=True)


def p(name):
    return os.path.join(OUT, name)


def fill(f, tag):
    rng = np.random.default_rng(7)
    g = f.create_group("ints")
    for dt in ["i1", "u1", "i2", "u2", "i4", "u4", "i8", "u8", ">i2", ">u4", ">i8", ">u8"]:
        info = np.iinfo(np.dtype(dt))
        g.create_dataset(dt.replace(">", "be_"), data=np.array([info.min, -1 if info.min < 0 else 0, 0, 7, info.max], dtype=dt))
    g = f.create_group("floats")
    g.create_dataset("f2", data=np.array([0.5, -2.0, 65504.0, np.nan, np.inf], dtype="f2"))
    g.create_dataset("f4", data=np.array([0.1, -2.5, 3.4e38, np.nan, -np.inf], dtype="f4"))
    g.create_dataset("f8", data=np.array([0.1, -2.5, 1e308, np.nan, np.inf], dtype="f8"))
    g.create_dataset("be_f4", data=np.array([0.1, -2.5, 7.0], dtype=">f4"))
    g.create_dataset("be_f8", data=np.array([0.1, -2.5, 7.0], dtype=">f8"))
    g = f.create_group("strings")
    g.create_dataset("fixed", data=np.array([b"abc", b"de", b""], dtype="S5"))
    g.create_dataset("fixed_utf8", data=np.array(["h\u00e9".encode(), "\u4e2d\u6587".encode(), b""], dtype=h5py.string_dtype("utf-8", 8)))
    g.create_dataset("vlen_utf8", data=np.array(["alpha", "b\u00e9ta", "", "gamma gamma"], dtype=object), dtype=h5py.string_dtype())
    g.create_dataset("vlen_ascii", data=np.array([b"x", b"yy", b"zzz"], dtype=object), dtype=h5py.string_dtype("ascii"))
    g.create_dataset("scalar_str", data="hello", dtype=h5py.string_dtype())
    g = f.create_group("misc")
    g.create_dataset("bool", data=np.array([True, False, True]))
    g.create_dataset("scalar", data=np.float64(3.25))
    g.create_dataset("scalar_int", data=np.int32(-9))
    g.create_dataset("empty", shape=(0,), dtype="i4")
    g.create_dataset("empty2", shape=(0, 3), dtype="f8")
    g.create_dataset("two_d", data=np.arange(12, dtype="i4").reshape(3, 4))
    g.create_dataset("three_d", data=np.arange(24, dtype="f8").reshape(2, 3, 4))
    comp = np.dtype([("a", "<i4"), ("b", "<f8"), ("c", "S4"), ("d", ">u2")])
    g.create_dataset("compound", data=np.array([(1, 2.5, b"xy", 7), (-3, 0.25, b"abcd", 65535), (0, -1.0, b"", 0)], dtype=comp))
    nested = np.dtype([("p", [("x", "<i2"), ("y", "<i2")]), ("q", "<f4", (2,))])
    g.create_dataset("nested", data=np.array([((1, 2), (0.5, 1.5)), ((3, 4), (2.5, 3.5))], dtype=nested))
    ad = g.create_dataset("array_dt", shape=(3,), dtype=np.dtype(("<i2", (4,))))
    ad[...] = np.arange(12, dtype="i2").reshape(3, 4)
    g.create_dataset("enum", data=np.array([0, 2, 1, 2], dtype="u1"), dtype=h5py.enum_dtype({"red": 0, "green": 1, "blue": 2}, basetype="u1"))
    g.create_dataset("opaque", data=np.array([b"\x01\x02\x03", b"\xff\x00\x01"], dtype="V3"))
    g.create_dataset("vlen_int", data=np.array([np.arange(3, dtype="i4"), np.arange(0, dtype="i4"), np.arange(5, dtype="i4")], dtype=object), dtype=h5py.vlen_dtype(np.dtype("i4")))
    g.create_dataset("complex", data=np.array([1 + 2j, 3 - 1j], dtype="c16"))
    g.create_dataset("ref", data=np.array([f["ints"].ref], dtype=h5py.ref_dtype))
    # layouts
    g = f.create_group("layouts")
    data = rng.integers(-1000, 1000, size=(40, 6)).astype("i4")
    g.create_dataset("contig", data=data)
    g.create_dataset("chunk_plain", data=data, chunks=(7, 4))
    g.create_dataset("chunk_gzip", data=data, chunks=(10, 6), compression="gzip", compression_opts=4)
    g.create_dataset("chunk_shuffle_gzip", data=data, chunks=(10, 3), compression="gzip", shuffle=True)
    g.create_dataset("chunk_fletcher", data=data, chunks=(8, 6), fletcher32=True)
    g.create_dataset("chunk_fletcher_gzip", data=data, chunks=(8, 6), fletcher32=True, compression="gzip", shuffle=True)
    g.create_dataset("chunk_scaleoffset", data=data, chunks=(8, 6), scaleoffset=0)
    fl = (rng.normal(size=(40, 6)) * 100).astype("f8")
    g.create_dataset("chunk_scaleoffset_f", data=fl, chunks=(8, 6), scaleoffset=3)
    g.create_dataset("chunk_unlimited", data=data, chunks=(6, 6), maxshape=(None, 6))
    g.create_dataset("chunk_2d_unl", data=data, chunks=(6, 4), maxshape=(None, None), compression="gzip")
    g.create_dataset("chunk_edge", data=np.arange(1, 14, dtype="i8"), chunks=(5,), compression="gzip")
    g.create_dataset("chunk_str", data=np.array([b"a%d" % i for i in range(30)], dtype="S4"), chunks=(8,), compression="gzip", shuffle=True)
    g.create_dataset("chunk_vlen", data=np.array(["s%d" % i for i in range(20)], dtype=object), dtype=h5py.string_dtype(), chunks=(6,))
    g.create_dataset("fill", shape=(10,), dtype="i4", fillvalue=-5, chunks=(4,))
    d = g.create_dataset("fill_partial", shape=(12,), dtype="f8", fillvalue=1.5, chunks=(4,))
    d[4:8] = [1, 2, 3, 4]
    g.create_dataset("fill_contig", shape=(6,), dtype="i4", fillvalue=9)
    g.create_dataset("compact", data=np.arange(6, dtype="i4"), track_times=False)
    # attributes
    f.attrs["i"] = np.int32(5)
    f.attrs["f"] = 2.5
    f.attrs["s"] = "text value"
    f.attrs["sb"] = np.bytes_(b"bytes value")
    f.attrs["arr"] = np.arange(5, dtype="i8")
    f.attrs["arr2"] = np.arange(6, dtype="f4").reshape(2, 3)
    f.attrs["strs"] = np.array(["a", "bb", "ccc"], dtype=h5py.string_dtype())
    f.attrs["fixed"] = np.array([b"xy", b"z"], dtype="S3")
    f.attrs["empty"] = h5py.Empty("f8")
    f.attrs["bool"] = np.bool_(True)
    f["ints"].attrs["unit"] = "m"
    f["floats/f8"].attrs["scale"] = 2.0
    # links
    f["alias"] = f["ints/i4"]
    f["soft"] = h5py.SoftLink("/ints/i8")
    f["ext"] = h5py.ExternalLink("other.h5", "/x")
    f["dangling"] = h5py.SoftLink("/nowhere")
    f.create_group("empty_group")
    g = f.create_group("deep/er/est")
    g.create_dataset("leaf", data=np.arange(3))


def many(f):
    g = f.create_group("many")
    for i in range(60):
        g.create_dataset("ds%02d" % i, data=np.array([i], dtype="i4"))
    for i in range(30):
        g.attrs["attr%02d" % i] = i
    g.attrs["long"] = np.arange(5000, dtype="i4")
    h = f.create_group("many_groups")
    for i in range(40):
        h.create_group("g%02d" % i)


def make(name, **kw):
    path = p(name)
    if os.path.exists(path):
        os.remove(path)
    f = h5py.File(path, "w", **kw)
    return f


def chunk_index_files():
    for name, kwargs in [("idx_v1.h5", dict(libver="earliest")), ("idx_new.h5", dict(libver="latest"))]:
        f = make(name, **kwargs)
        rng = np.random.default_rng(3)
        d1 = rng.integers(0, 100, size=(30, 5)).astype("i4")
        f.create_dataset("single", data=d1, chunks=d1.shape)
        f.create_dataset("single_gzip", data=d1, chunks=d1.shape, compression="gzip")
        f.create_dataset("fixed", data=d1, chunks=(4, 5))
        f.create_dataset("fixed_gzip", data=d1, chunks=(4, 5), compression="gzip", shuffle=True)
        big = np.arange(6000, dtype="i4")
        f.create_dataset("fixed_paged", data=big, chunks=(2,))
        f.create_dataset("fixed_paged_gzip", data=big, chunks=(2,), compression="gzip")
        f.create_dataset("ext", data=d1, chunks=(2, 5), maxshape=(None, 5))
        f.create_dataset("ext_gzip", data=d1, chunks=(2, 5), maxshape=(None, 5), compression="gzip")
        f.create_dataset("ext_many", data=big, chunks=(3,), maxshape=(None,))
        f.create_dataset("ext_many_gzip", data=big, chunks=(3,), maxshape=(None,), compression="gzip")
        f.create_dataset("bt2", data=d1, chunks=(4, 2), maxshape=(None, None))
        f.create_dataset("bt2_gzip", data=d1, chunks=(4, 2), maxshape=(None, None), compression="gzip", shuffle=True)
        bt2big = np.arange(4000, dtype="i2").reshape(100, 40)
        f.create_dataset("bt2_many", data=bt2big, chunks=(2, 2), maxshape=(None, None))
        f.create_dataset("bt2_many_gzip", data=bt2big, chunks=(2, 2), maxshape=(None, None), compression="gzip")
        f.close()
    # implicit index: early allocation, no filters, libver latest
    f = make("idx_implicit.h5", libver="latest")
    dcpl = h5py.h5p.create(h5py.h5p.DATASET_CREATE)
    dcpl.set_chunk((4, 5))
    dcpl.set_alloc_time(h5py.h5d.ALLOC_TIME_EARLY)
    space = h5py.h5s.create_simple((30, 5))
    did = h5py.h5d.create(f.id, b"implicit", h5py.h5t.NATIVE_INT32, space, dcpl)
    ds = h5py.Dataset(did)
    ds[...] = np.arange(150, dtype="i4").reshape(30, 5)
    f.close()


def main():
    for name, kw in [("old_basic.h5", dict(libver="earliest")), ("new_basic.h5", dict(libver="latest")),
                     ("v108_basic.h5", dict(libver=("v108", "v108"))), ("user_block.h5", dict(libver="earliest", userblock_size=512))]:
        f = make(name, **kw)
        fill(f, name)
        many(f)
        f.close()
    f = make("old_many.h5", libver="earliest")
    many(f)
    f.close()
    chunk_index_files()


main()
print(sorted(os.listdir(OUT)))
