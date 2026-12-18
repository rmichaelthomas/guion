#!/usr/bin/env python3
"""Writes the nested, bytes, LZO and encrypted Parquet fixtures of packages/frames.

Needs pyarrow (the reference reader and writer) and python-lzo (to compress the LZO pages; pyarrow
cannot write LZO, so those two files are written by the small Parquet writer below). Run it as
    python3 evaluation/development/frames/generate_parquet_nested.py
Every file is a few kilobytes. The encrypted files are written with the key tools of pyarrow and an
in-memory KMS client; the data keys it generates are recorded in `encrypted.keys.json` beside them,
so a test can open the files with the keys themselves.
"""
import base64
import datetime
import json
import struct
import sys
from pathlib import Path

import pyarrow as pa
import pyarrow.parquet as pq

sys.path.insert(0, str(Path(__file__).resolve().parent))
import parquet_reference

OUT = Path(__file__).resolve().parents[3] / "packages" / "frames" / "fixtures" / "parquet"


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


def lzo1x(data):
    import lzo
    return lzo.compress(data, 1, False)  # raw LZO1X stream with no header


def hadoop_frame(data, block=64 * 1024):
    """Hadoop's block format: a big-endian uncompressed size, then chunks of big-endian compressed size and the raw stream."""
    out = bytearray(struct.pack(">I", len(data)))
    for start in range(0, len(data), block):
        chunk = lzo1x(data[start:start + block])
        out += struct.pack(">I", len(chunk)) + chunk
    return bytes(out)


def write_lzo_file(path, ids, names, framing):
    """Two columns: `id` INT64 required, `name` BYTE_ARRAY (UTF8) optional; one row group, one page each."""
    compress = hadoop_frame if framing == "hadoop" else lzo1x
    pages = []
    # id: PLAIN int64
    id_data = b"".join(struct.pack("<q", v) for v in ids)
    # name: definition levels (bit width 1, RLE/bit-packed hybrid) then PLAIN byte arrays
    levels = bytearray()
    present = [n is not None for n in names]
    # hybrid: bit-packed runs of 8 values: header (groups << 1) | 1
    groups = (len(present) + 7) // 8
    head = Thrift()
    head.varint((groups << 1) | 1)
    levels += head.out
    packed = bytearray(groups)
    for i, p in enumerate(present):
        if p:
            packed[i // 8] |= 1 << (i % 8)
    levels += packed
    name_data = struct.pack("<I", len(levels)) + bytes(levels) + b"".join(
        struct.pack("<I", len(n.encode())) + n.encode() for n in names if n is not None)
    out = bytearray(b"PAR1")
    chunks = []
    for name, data, optional, ptype, converted, count in (
            ("id", id_data, False, 2, None, len(ids)), ("name", name_data, True, 6, 0, len(names))):
        compressed = compress(data)
        header = Thrift()
        header.i32(1, 0)                      # DATA_PAGE
        header.i32(2, len(data))
        header.i32(3, len(compressed))
        header.begin_struct(5)
        header.i32(1, count)
        header.i32(2, 0)                      # PLAIN
        header.i32(3, 3)                      # RLE definition levels
        header.i32(4, 3)
        header.end_struct()
        header.out.append(0)
        offset = len(out)
        out += header.out + compressed
        chunks.append((name, ptype, optional, offset, len(header.out) + len(compressed), len(header.out) + len(data), count))
    footer = Thrift()
    footer.i32(1, 1)
    footer.list_header(2, 12, 3)
    footer.list_struct_begin()
    footer.text(4, "schema")
    footer.i32(5, 2)
    footer.list_struct_end()
    for name, ptype, optional, offset, size, plain, count in chunks:
        footer.list_struct_begin()
        footer.i32(1, ptype)
        footer.i32(3, 1 if optional else 0)
        footer.text(4, name)
        if ptype == 6:
            footer.i32(6, 0)
        footer.list_struct_end()
    footer.i64(3, len(ids))
    footer.list_header(4, 12, 1)
    footer.list_struct_begin()
    footer.list_header(1, 12, 2)
    for name, ptype, optional, offset, size, plain, count in chunks:
        footer.list_struct_begin()
        footer.i64(2, offset)
        footer.begin_struct(3)
        footer.i32(1, ptype)
        footer.list_header(2, 5, 2)
        # encodings: PLAIN (0), RLE (3), zigzag varints
        footer.out += bytes([0, 6])
        footer.list_header(3, 8, 1)
        footer.varint(len(name))
        footer.out += name.encode()
        footer.i32(4, 3)                      # LZO
        footer.i64(5, count)
        footer.i64(6, plain)
        footer.i64(7, size)
        footer.i64(9, offset)
        footer.end_struct()
        footer.list_struct_end()
    footer.i64(2, sum(c[5] for c in chunks))
    footer.i64(3, len(ids))
    footer.list_struct_end()
    footer.text(6, "guion fixture writer")
    footer.out.append(0)
    out += footer.out + struct.pack("<I", len(footer.out)) + b"PAR1"
    Path(path).write_bytes(bytes(out))


# ---- the pyarrow files -----------------------------------------------------------------------

def nested_deep():
    struct_t = pa.struct([("a", pa.int64()), ("b", pa.list_(pa.string())), ("c", pa.struct([("d", pa.float64())]))])
    rows = 3000
    ids = list(range(rows))
    deep = []
    lists = []
    maps = []
    nests = []
    blobs = []
    for k in ids:
        deep.append(None if k % 7 == 0 else {
            "a": None if k % 5 == 0 else k,
            "b": None if k % 11 == 0 else [f"s{k}", None, f"t{k}"][: k % 4],
            "c": None if k % 13 == 0 else {"d": None if k % 3 == 0 else k / 4},
        })
        lists.append(None if k % 9 == 0 else [None if (k + j) % 6 == 0 else k * j for j in range(k % 5)])
        maps.append(None if k % 8 == 0 else [(f"k{j}", None if (k + j) % 4 == 0 else [k, j][: j % 3]) for j in range(k % 4)])
        nests.append(None if k % 10 == 0 else [[None if j == 2 else f"{k}-{i}-{j}" for j in range(i % 3)] if i != 1 else None for i in range(k % 4)])
        blobs.append(None if k % 6 == 0 else bytes([k % 256, 255, 0, k % 7]))
    table = pa.table({
        "id": pa.array(ids, pa.int64()),
        "deep": pa.array(deep, struct_t),
        "ints": pa.array(lists, pa.list_(pa.int64())),
        "by_name": pa.array(maps, pa.map_(pa.string(), pa.list_(pa.int64()))),
        "nest": pa.array(nests, pa.list_(pa.list_(pa.string()))),
        "blob": pa.array(blobs, pa.binary()),
    })
    pq.write_table(table, OUT / "nested_deep.zstd.parquet", compression="zstd", row_group_size=1000, data_page_size=2048)
    pq.write_table(table.slice(0, 700), OUT / "nested_deep.v2.parquet", compression="snappy", row_group_size=300,
                   data_page_size=1024, data_page_version="2.0", use_dictionary=False)
    pq.write_table(table.slice(0, 200), OUT / "nested_deep.gzip.parquet", compression="gzip")
    pq.write_table(table.slice(0, 0), OUT / "nested_deep.empty.parquet")
    expect("nested_deep.zstd", table)
    expect("nested_deep.v2", table.slice(0, 700))
    expect("nested_deep.gzip", table.slice(0, 200))
    expect("nested_deep.empty", table.slice(0, 0))


def expect(name, table):
    """What pyarrow reads from the file of this name, as text (see parquet_reference.py)."""
    folder = OUT / "expected"
    folder.mkdir(exist_ok=True)
    (folder / f"{name}.txt").write_text("\n".join(parquet_reference.render_table(table)) + "\n")


def lzo_files():
    ids = list(range(5000))
    names = [None if k % 9 == 0 else f"name-{k % 40}" for k in ids]
    write_lzo_file(OUT / "lzo_raw.parquet", ids, names, "raw")
    write_lzo_file(OUT / "lzo_hadoop.parquet", ids, names, "hadoop")
    expect("lzo", pa.table({"id": pa.array(ids, pa.int64()), "name": pa.array(names)}))


def encrypted_files():
    import pyarrow.parquet.encryption as pe

    recorded = []
    masters = {"footer": b"0123456789abcdef", "column": b"fedcba9876543210"}

    class InMemoryKms(pe.KmsClient):
        def __init__(self, config):
            pe.KmsClient.__init__(self)

        def wrap_key(self, key_bytes, master_key_identifier):
            recorded.append(bytes(key_bytes))
            key = masters[master_key_identifier]
            return base64.b64encode(bytes(a ^ b for a, b in zip(key_bytes, key * 4)))

        def unwrap_key(self, wrapped_key, master_key_identifier):
            raw = base64.b64decode(wrapped_key)
            return bytes(a ^ b for a, b in zip(raw, masters[master_key_identifier] * 4))

    factory = pe.CryptoFactory(lambda config: InMemoryKms(config))
    connection = pe.KmsConnectionConfig()
    small = pa.table({
        "id": pa.array(range(100), pa.int64()),
        "v": pa.array([float(k) for k in range(100)]),
        "tags": pa.array([[f"t{k}", f"u{k}"][: k % 3] for k in range(100)], pa.list_(pa.string())),
        "pt": pa.array([{"x": k, "y": str(k)} for k in range(100)], pa.struct([("x", pa.int64()), ("y", pa.string())])),
    })
    keys = {}
    expect("encrypted", small)
    cases = {
        "encrypted.parquet": dict(footer_key="footer", column_keys={"column": ["id"]}, encryption_algorithm="AES_GCM_V1"),
        "encrypted_plain_footer.parquet": dict(footer_key="footer", column_keys={"column": ["id"]}, encryption_algorithm="AES_GCM_V1", plaintext_footer=True),
        "encrypted_ctr.parquet": dict(footer_key="footer", column_keys={"column": ["id", "tags"]}, encryption_algorithm="AES_GCM_CTR_V1"),
        "encrypted_nested.parquet": dict(footer_key="footer", column_keys={"column": ["tags", "pt.x"]}, encryption_algorithm="AES_GCM_V1"),
        "encrypted_uniform.parquet": dict(footer_key="footer", uniform_encryption=True, encryption_algorithm="AES_GCM_V1"),
    }
    for name, config in cases.items():
        recorded.clear()
        encryption = pe.EncryptionConfiguration(cache_lifetime=datetime.timedelta(minutes=1), data_key_length_bits=128, double_wrapping=False, **config)
        properties = factory.file_encryption_properties(connection, encryption)
        with pq.ParquetWriter(OUT / name, small.schema, encryption_properties=properties, data_page_size=512) as writer:
            writer.write_table(small, row_group_size=40)
        # The data keys, in the order the key tools wrapped them: the footer key first, then one per column key.
        keys[name] = [key.hex() for key in recorded]
    (OUT / "encrypted.keys.json").write_text(json.dumps(keys, indent=2) + "\n")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    nested_deep()
    lzo_files()
    encrypted_files()
    return 0


if __name__ == "__main__":
    sys.exit(main())
