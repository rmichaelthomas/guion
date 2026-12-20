"""Writes packages/frames/fixtures/binary/hdf5/hard/hl_*.h5: files in which a group is hard-linked under two names (and a dataset too), for
both object header versions, a user block, and a file in which the group's parent is hard-linked as well. tests_hdf5_hardlinks.gu writes a
key below one name; verify_hdf5_written.py checks that it shows under every name and that the names are still one object."""
import os
import sys

import h5py
import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402

OUT = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "hard")


def make(name, **kw):
    path = os.path.join(OUT, "hl_%s.h5" % name)
    if os.path.exists(path):
        os.remove(path)
    with h5py.File(path, "w", **kw) as f:
        foreign = f.create_group("foreign")
        sub = foreign.create_group("sub01")
        sub.create_dataset("inner", data=np.arange(5))
        f["hard"] = sub
        f["hard_again"] = sub
        f.create_dataset("d", data=[1, 2, 3])
        f["d2"] = f["d"]
        a = f.create_group("a")
        b = a.create_group("b")
        b.create_group("c")
        f["alias_b"] = b          # a group whose parent is /a, hard-linked at the top as well
        f["alias_a"] = a          # and its parent hard-linked too
    return path


def make_self(name, **kw):
    """A group that holds a hard link to itself (`/x/self` is `/x`), next to a plain group and a group with a cycle through its parent."""
    path = os.path.join(OUT, "hl_%s.h5" % name)
    if os.path.exists(path):
        os.remove(path)
    with h5py.File(path, "w", **kw) as f:
        x = f.create_group("x")
        x["self"] = x
        x["d"] = [0, 1, 2]
        f.create_group("plain")["d"] = [3, 4]
    return path


def main():
    os.makedirs(OUT, exist_ok=True)
    make_self("self_earliest", libver="earliest")
    make_self("self_latest", libver="latest")
    make("earliest", libver="earliest")
    make("latest", libver="latest")
    make("userblock", libver="earliest", userblock_size=512)
    make("v3", libver=("v110", "v110"))
    for n in sorted(os.listdir(OUT)):
        print(n, os.path.getsize(os.path.join(OUT, n)))


if __name__ == "__main__":
    main()
