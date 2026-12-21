import sys, os, subprocess, resource, time, shutil, struct, glob
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import h5_patch as h, h5py, numpy as np
G = os.environ.get("GUION_BINARY", os.path.abspath("../../../target/release/guion"))
PKG = os.path.abspath("../../../packages/frames")
TMP = PKG + "/fixtures/binary/hdf5/_written/fz.h5"

def run(name, timeout=25):
    t = time.time()
    try:
        r = subprocess.run([G, "run", "--file-root", ".", "zz_probe.gu", "fixtures/binary/hdf5/_written/fz.h5", name], cwd=PKG, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return "TIMEOUT", timeout
    out = (r.stdout + r.stderr).strip().replace("\n", " | ")
    return out[:150], time.time() - t

def fuzz(src, sig, hdr_len, dsname, values=(2**40, 2**31, 2**63 - 1)):
    base = bytearray(open(src, "rb").read())
    bad = []
    for at in h.find(base, sig)[:1]:
        for off in range(5, hdr_len - 4):
            for width in (4, 8):
                if off + width > hdr_len - 4:
                    continue
                for v in values:
                    if v >= 1 << (8 * width):
                        continue
                    b = bytearray(base)
                    h.patch(b, at + off, width, v)
                    h.set_checksum(b, at, hdr_len)
                    open(TMP, "wb").write(b)
                    out, t = run(dsname)
                    if t > 3 or "TIMEOUT" in out or "error" in out.lower() and "ERR" not in out:
                        bad.append((off, width, hex(v), out, round(t, 1)))
                        print("BAD", sig, off, width, hex(v), out, round(t, 1), flush=True)
    return bad

if __name__ == "__main__":
    which = sys.argv[1]
    if which == "fa":
        p = "/tmp/fa.h5"
        with h5py.File(p, "w", libver="latest") as f:
            f.create_dataset("d", shape=(1000,), chunks=(10,), maxshape=(1000,), dtype="i4", data=np.arange(1000))
        fuzz(p, b"FAHD", 4 + 1 + 1 + 1 + 1 + 8 + 8 + 4, "d")
    if which == "ea":
        p = "/tmp/ea.h5"
        with h5py.File(p, "w", libver="latest") as f:
            f.create_dataset("d", shape=(3000,), chunks=(10,), maxshape=(None,), dtype="i4", data=np.arange(3000))
        base = open(p, "rb").read()
        at = base.find(b"EAHD")
        # header: sig4 ver1 cls1 esize1 maxbits1 idxblk1 dmin1 smin1 pagebits1 + 6 lengths + idx addr + checksum
        fuzz(p, b"EAHD", 4 + 1 + 1 + 1 + 1 + 1 + 1 + 1 + 1 + 6 * 8 + 8 + 4, "d")
