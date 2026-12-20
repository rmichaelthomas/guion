"""Hostile HDF5 structures built by changing a field of a real file (made by h5py) and writing the structure's checksum again:
a fixed array that claims as many elements as the file has bytes, datasets of absurd dimensions, an extensible array with
absurd counts, a fractal heap whose indirect block points at itself, and version 2 B-trees that point at themselves or claim
a great depth. tests_hdf5_hostile.gu reads each: all must come back (an error, or what is really there) at once, with no
memory or time in proportion to what the file claims. The files are packages/frames/fixtures/binary/hdf5/hostile/struct_*.h5."""
import os
import struct
import sys
import warnings

import h5py
import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402
import h5_patch as h  # noqa: E402

warnings.simplefilter("ignore")
OUT = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "hostile")


def path(name):
    return os.path.join(OUT, "struct_%s.h5" % name)


def read(p):
    return bytearray(open(p, "rb").read())


def write(p, b):
    open(p, "wb").write(bytes(b))


def dense_group(p, n=700):
    """A group of many links (stored as a fractal heap and a version 2 B-tree)."""
    with h5py.File(p, "w", libver="latest") as f:
        g = f.create_group("g")
        d = f.create_dataset("one", data=1)
        for i in range(n):
            g["link_with_a_longish_name_%05d" % i] = d


def heap_header(b):
    at = b.find(b"FRHP")
    return at


def main():
    os.makedirs(OUT, exist_ok=True)
    # a fixed array that claims as many elements as the file has bytes, none of its pages written, in a file padded to 3 MB
    p = path("fixed_array")
    with h5py.File(p, "w", libver="latest") as f:
        f.create_dataset("d", shape=(1000,), chunks=(10,), maxshape=(1000,), dtype="i4", data=np.arange(1000))
    b = read(p)
    at = b.find(b"FAHD")
    b += b"\0" * (3_000_000 - len(b))
    h.patch(b, at + 8, 8, len(b) - 8)
    h.set_checksum(b, at, 4 + 1 + 1 + 1 + 1 + 8 + 8 + 4)
    write(p, b)
    # dimensions of a terabyte and more, with nothing stored
    with h5py.File(path("dims_contiguous"), "w") as f:
        f.create_dataset("d", shape=(2 ** 40,), dtype="u1")
    with h5py.File(path("dims_chunked"), "w") as f:
        f.create_dataset("d", shape=(2 ** 40,), chunks=(1000,), dtype="i4")
    with h5py.File(path("dims_wide"), "w") as f:
        f.create_dataset("d", shape=(2 ** 20, 2 ** 20), chunks=(100, 100), dtype="f8")
    with h5py.File(path("dims_latest"), "w", libver="latest") as f:
        f.create_dataset("d", shape=(2 ** 40,), chunks=(1000,), maxshape=(None,), dtype="i4")
        f.create_dataset("e", shape=(2 ** 33,), chunks=(10,), maxshape=(2 ** 33,), dtype="i4")
    # an extensible array with absurd counts
    p = path("extensible_array")
    with h5py.File(p, "w", libver="latest") as f:
        f.create_dataset("d", shape=(3000,), chunks=(10,), maxshape=(None,), dtype="i4", data=np.arange(3000))
    b = read(p)
    at = b.find(b"EAHD")
    length = 4 + 8 + 6 * 8 + 8 + 4
    for k in range(6):
        h.patch(b, at + 12 + 8 * k, 8, 2 ** 40)
    h.set_checksum(b, at, length)
    write(p, b)
    # a fractal heap whose indirect block points at itself, one whose entries point outside the file, and one with absurd rows
    for name in ("heap_cycle", "heap_outside", "heap_rows"):
        dense_group(path(name), 300)
        b = read(path(name))
        hp = b.find(b"FRHP")
        fib = b.find(b"FHIB")
        if fib < 0:
            raise SystemExit("no indirect block in the heap: more links are needed")
        width = struct.unpack_from("<H", b, hp + 110)[0]
        bits = struct.unpack_from("<H", b, hp + 128)[0]
        rows = struct.unpack_from("<H", b, hp + 140)[0]
        entries = fib + 5 + 8 + (bits + 7) // 8
        length = 5 + 8 + (bits + 7) // 8 + rows * width * 8 + 4
        if name == "heap_cycle":
            h.patch(b, entries, 8, fib)
            h.set_checksum(b, fib, length)
        if name == "heap_outside":
            h.patch(b, entries, 8, len(b) + 12345)
            h.set_checksum(b, fib, length)
        if name == "heap_rows":
            h.patch(b, hp + 140, 2, 65535)
            h.set_checksum(b, hp, 142 + 4)
        write(path(name), b)
    # version 2 B-trees: a node that is its own child, a great stated depth, absurd counts
    for name in ("bt2_cycle", "bt2_depth", "bt2_counts"):
        dense_group(path(name), 300)
        b = read(path(name))
        hd = b.find(b"BTHD")
        length = 4 + 1 + 1 + 4 + 2 + 2 + 1 + 1 + 8 + 2 + 8 + 4
        if name == "bt2_depth":
            h.patch(b, hd + 12, 2, 64)
        if name == "bt2_counts":
            h.patch(b, hd + 16 + 8, 2, 65535)
            h.patch(b, hd + 18 + 8, 8, len(b) - 8)
        if name == "bt2_cycle":
            root = struct.unpack_from("<Q", b, hd + 16)[0]
            nd = b.find(b"BTIN")
            if nd >= 0:
                # the first child pointer of the internal node is the node itself
                rec = struct.unpack_from("<H", b, hd + 10)[0]
                nrec = struct.unpack_from("<H", b, hd + 16 + 8)[0]
                p0 = nd + 6 + nrec * rec
                h.patch(b, p0, 8, nd)
                node_size = struct.unpack_from("<I", b, hd + 6)[0]
                body = 6 + nrec * rec + (nrec + 1) * (8 + 1 + 2) + 4
                h.set_checksum(b, nd, body)
        h.set_checksum(b, hd, length)
        write(path(name), b)
    for n in sorted(os.listdir(OUT)):
        if n.startswith("struct_"):
            print(n, os.path.getsize(os.path.join(OUT, n)))


if __name__ == "__main__":
    main()
