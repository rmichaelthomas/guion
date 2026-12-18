"""Writes the small Parquet files that hold a group with no fields, for the reader's tests.

A group with no child has no leaf, so its rows carry no levels. The reader refuses such a file
(E_PARQUET_UNSUPPORTED) wherever the empty group is: as a top-level column, first, in the middle
or last in a struct. `plain_ids.parquet` is the same writer's file with no empty group.

    python3 craft_parquet_edges.py OUTPUT_DIRECTORY
"""
import os, struct, sys

# ---- a small Parquet writer (flat columns, PLAIN, version 1 pages), for the LZO files ----------

class Thrift:
    """Thrift compact protocol writer, only what Parquet metadata needs."""

    def __init__(self):
        self.out = bytearray()
        self.last = [0]

    def varint(self, n):
        while True:
            byte = n & 0x7F
            n >>= 7
            if n:
                self.out.append(byte | 0x80)
            else:
                self.out.append(byte)
                return

    def zigzag(self, n):
        self.varint((n << 1) ^ (n >> 63))

    def field(self, ident, kind):
        delta = ident - self.last[-1]
        if 0 < delta <= 15:
            self.out.append((delta << 4) | kind)
        else:
            self.out.append(kind)
            self.zigzag(ident)
        self.last[-1] = ident

    def i32(self, ident, value):
        self.field(ident, 5)
        self.zigzag(value)

    def i64(self, ident, value):
        self.field(ident, 6)
        self.zigzag(value)

    def binary(self, ident, value):
        self.field(ident, 8)
        self.varint(len(value))
        self.out += value

    def text(self, ident, value):
        self.binary(ident, value.encode())

    def begin_struct(self, ident):
        self.field(ident, 12)
        self.last.append(0)

    def end_struct(self):
        self.out.append(0)
        self.last.pop()

    def list_header(self, ident, kind, count):
        self.field(ident, 9)
        if count < 15:
            self.out.append((count << 4) | kind)
        else:
            self.out.append(0xF0 | kind)
            self.varint(count)

    def list_struct_begin(self):
        self.last.append(0)

    def list_struct_end(self):
        self.out.append(0)
        self.last.pop()

import struct, sys
# schema: list of dicts: name, type(physical or None), rep, nchildren(or None), converted(or None)
def write(path, schema, leaves, nrows):
    """leaves: list of (name, ptype, page_bytes_plain, num_values, has_def_rle) single page each"""
    out = bytearray(b"PAR1"); chunks=[]
    for name, ptype, data, count in leaves:
        header = Thrift()
        header.i32(1, 0); header.i32(2, len(data)); header.i32(3, len(data))
        header.begin_struct(5); header.i32(1, count); header.i32(2, 0); header.i32(3, 3); header.i32(4, 3); header.end_struct()
        header.out.append(0)
        offset=len(out); out += header.out + data
        chunks.append((name, ptype, offset, len(header.out)+len(data), count))
    f=Thrift(); f.i32(1,1)
    f.list_header(2,12,len(schema))
    for el in schema:
        f.list_struct_begin()
        if el.get("type") is not None: f.i32(1, el["type"])
        if el.get("rep") is not None: f.i32(3, el["rep"])
        f.text(4, el["name"])
        if el.get("n") is not None: f.i32(5, el["n"])
        if el.get("conv") is not None: f.i32(6, el["conv"])
        f.list_struct_end()
    f.i64(3, nrows)
    f.list_header(4,12,1); f.list_struct_begin()
    f.list_header(1,12,len(chunks))
    for name, ptype, offset, size, count in chunks:
        f.list_struct_begin(); f.i64(2, offset); f.begin_struct(3)
        f.i32(1, ptype); f.list_header(2,5,2); f.out += bytes([0,6])
        f.list_header(3,8,1); f.varint(len(name)); f.out += name.encode()
        f.i32(4, 0); f.i64(5, count); f.i64(6, size); f.i64(7, size); f.i64(9, offset)
        f.end_struct(); f.list_struct_end()
    f.i64(2, sum(c[3] for c in chunks)); f.i64(3, nrows); f.list_struct_end()
    f.out.append(0)
    out += f.out + struct.pack("<I", len(f.out)) + b"PAR1"
    open(path,"wb").write(bytes(out))
ids = b"".join(struct.pack("<q", v) for v in (1, 2, 3))
out = sys.argv[1] if len(sys.argv) > 1 else "."
os.makedirs(out, exist_ok=True)
def at(name): return os.path.join(out, name)
# A top-level optional group with no field, then an ordinary column.
write(at("empty_group_top.parquet"), [dict(name="schema", n=2), dict(name="e", rep=1, n=0), dict(name="id", type=2, rep=0)], [("id", 2, ids, 3)], 3)
# A struct s{a: int64, e: group with no field}: the empty group is last.
write(at("empty_group_last.parquet"), [dict(name="schema", n=1), dict(name="s", rep=0, n=2), dict(name="a", type=2, rep=0), dict(name="e", rep=0, n=0)], [("a", 2, ids, 3)], 3)
# A struct s{e: group with no field, a: int64}: the empty group is first.
write(at("empty_group_first.parquet"), [dict(name="schema", n=1), dict(name="s", rep=0, n=2), dict(name="e", rep=0, n=0), dict(name="a", type=2, rep=0)], [("a", 2, ids, 3)], 3)
# A struct s{a: int64, e: group with no field, b: int64}: the empty group is in the middle.
write(at("empty_group_middle.parquet"), [dict(name="schema", n=1), dict(name="s", rep=0, n=3), dict(name="a", type=2, rep=0), dict(name="e", rep=0, n=0), dict(name="b", type=2, rep=0)], [("a", 2, ids, 3), ("b", 2, ids, 3)], 3)
# No empty group, for comparison.
write(at("plain_ids.parquet"), [dict(name="schema", n=1), dict(name="id", type=2, rep=0)], [("id", 2, ids, 3)], 3)
