"""Fixtures for tests_review_5a_d.gu (review D of stage 5a): compressed Arrow files with a buffer over 16 MiB, and a file with
bytes that are not UTF-8 under a null text slot."""
import os
import pyarrow as pa
import pyarrow.ipc as ipc

out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "packages", "frames", "fixtures", "binary", "review_d")
os.makedirs(out, exist_ok=True)

big = pa.table({"s": pa.array(["a" * (17 * 1024 * 1024), "b"])})
for codec in ["zstd", "lz4"]:
    with ipc.new_file(os.path.join(out, "big_buffer_%s.arrow" % codec), big.schema, options=ipc.IpcWriteOptions(compression=codec)) as writer:
        writer.write_table(big)

# a string column of three rows whose middle slot is null and holds the bytes 0xff 0xfe
validity = pa.py_buffer(bytes([0b101]))
offsets = pa.py_buffer(pa.array([0, 1, 3, 4], pa.int32()).buffers()[1].to_pybytes())
data = pa.py_buffer(b"a\xff\xfeb")
column = pa.Array.from_buffers(pa.string(), 3, [validity, offsets, data], null_count=1)
table = pa.table({"t": column})
with ipc.new_file(os.path.join(out, "garbage_under_null.arrow"), table.schema) as writer:
    writer.write_table(table)


# Feather V1 files built by hand: `n` columns that all point at one 128 KiB array (16,384 int64 rows). An honest file whose columns
# share a buffer (3 of them) reads; a crafted file that makes 2,000 columns read it again each is refused.
class Flat:
    def __init__(self):
        self.buf = bytearray(4)
        self.patches = []
        self.labels = {}

    def align(self, n):
        while len(self.buf) % n:
            self.buf.append(0)

    def table(self, label, fields):
        # fields: {id: (size, value)} for scalars or {id: ("ref", label)}
        self.align(4)
        count = max(fields) + 1 if fields else 0
        sizes = {i: (4 if f[0] == "ref" else f[0]) for i, f in fields.items()}
        # table layout: soffset then the fields in id order, each aligned to its size
        at = 4
        place = {}
        for i in sorted(fields):
            sz = sizes[i]
            at = (at + sz - 1) // sz * sz
            place[i] = at
            at += sz
        table_size = at
        vt = bytearray()
        vt += (4 + 2 * count).to_bytes(2, "little") + table_size.to_bytes(2, "little")
        for i in range(count):
            vt += (place.get(i, 0)).to_bytes(2, "little")
        vpos = len(self.buf)
        self.buf += vt
        self.align(8) if False else None
        # the table must start at a multiple of 4
        while len(self.buf) % 4:
            self.buf.append(0)
        tpos = len(self.buf)
        self.labels[label] = tpos
        body = bytearray(table_size)
        body[0:4] = (tpos - vpos).to_bytes(4, "little", signed=True)
        for i, f in fields.items():
            if f[0] == "ref":
                self.patches.append((tpos + place[i], f[1]))
            else:
                body[place[i]:place[i] + f[0]] = f[1].to_bytes(f[0], "little", signed=True)
        self.buf += body
        return tpos

    def string(self, label, text):
        self.align(4)
        self.labels[label] = len(self.buf)
        raw = text.encode()
        self.buf += len(raw).to_bytes(4, "little") + raw + b"\0"

    def vector(self, label, refs):
        self.align(4)
        self.labels[label] = len(self.buf)
        self.buf += len(refs).to_bytes(4, "little")
        for r in refs:
            self.patches.append((len(self.buf), r))
            self.buf += bytes(4)

    def finish(self, root):
        self.patches.append((0, root))
        for pos, label in self.patches:
            target = self.labels[label]
            self.buf[pos:pos + 4] = (target - pos).to_bytes(4, "little")
        return bytes(self.buf)


def feather_v1(path, names, rows=16384):
    data = bytes(range(256)) * (rows * 8 // 256)
    f = Flat()
    f.table("root", {1: (8, rows), 2: ("ref", "cols")})
    f.vector("cols", ["c%d" % i for i in range(len(names))])
    for i, name in enumerate(names):
        f.table("c%d" % i, {0: ("ref", "n%d" % i), 1: ("ref", "arr")})
    for i, name in enumerate(names):
        f.string("n%d" % i, name)
    # PrimitiveArray: type 4 = int64, encoding 0, offset 4, length rows, null_count 0, total_bytes
    f.table("arr", {0: (1, 4), 2: (8, 4), 3: (8, rows), 4: (8, 0), 5: (8, len(data))})
    meta = f.finish("root")
    with open(path, "wb") as handle:
        handle.write(b"FEA1" + data + meta + len(meta).to_bytes(4, "little") + b"FEA1")


feather_v1(os.path.join(out, "v1_shared_3.feather"), ["a", "b", "c"])
feather_v1(os.path.join(out, "v1_shared_2000.feather"), ["c%d" % i for i in range(2000)])


# A BIFF5 workbook in code page 950 whose cell holds the pair F9 FE: Python's cp950 reads U+2593.
import struct
import biffwriter as bw

pair = b"a" + bytes([0xF9, 0xFE]) + b"b"
body = bw.label3(0, 0, "h") + bw.rec(0x204, struct.pack("<HHHH", 1, 0, 0, len(pair)) + pair)
with open(os.path.join(out, "xls_biff5_cp950_f9fe.xls"), "wb") as handle:
    handle.write(bw.ole_file({"Book": bw.workbook5([("S", body)], codepage=950, enc="cp950")}))
