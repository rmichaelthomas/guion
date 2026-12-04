"""Writes the Parquet fixtures under packages/frames/fixtures/parquet/.

Run in a virtual environment with the pinned requirements (see requirements.txt):

    python3 -m venv .venv
    .venv/bin/pip install -r requirements.txt
    .venv/bin/python3 generate_parquet.py

The output is deterministic: a seeded generator, no wall-clock values, and the writers' own
options fixed below. It prints each file's size and sha256 and writes them into
packages/frames/fixtures/parquet/README.md.
"""

import datetime
import decimal
import hashlib
import json
import pathlib
import sys

import duckdb
import numpy as np
import pyarrow as pa
import pyarrow.parquet as pq

OUT = pathlib.Path(__file__).resolve().parents[3] / "packages" / "frames" / "fixtures" / "parquet"
ROWS = 3000
GROUP = 1000


def seeded():
    return np.random.default_rng(20261203)


def types_table():
    """The table every codec, page version and writer variant stores."""
    rng = seeded()
    n = ROWS
    i = np.arange(n)

    def with_missing(values, every, offset=0):
        return [None if (k + offset) % every == 0 else v for k, v in enumerate(values)]

    words = ["alpha", "beta", "gamma", "", "\u6771\u4eac", "\u30c7\u30fc\u30bf", "caf\u00e9", "cafe\u0301",
             "\U0001f600", "\U0001f1ef\U0001f1f5", "tab\there", "quote\"inside", "line\nbreak", "a,b",
             "zeta", "\u00dcn\u00efcode", "\u65e5\u672c\u8a9e\u30c6\u30ad\u30b9\u30c8", "omega"]
    # Each row group draws on a window of ten words that starts four further along, so a later
    # group brings new words, and the merged dictionary (first-seen order over the whole file)
    # is neither the sorted order nor the order of any one group's dictionary page.
    text = [words[(k // GROUP) * 4 + (k * 3) % 10] for k in range(n)]
    # Low-entropy values keep the fixtures small; the awkward values sit at fixed rows.
    ints = rng.integers(-100, 100, n) * 1_000_003
    ints[10] = -9_223_372_036_854_775_807
    ints[11] = 9_223_372_036_854_775_807
    floats = rng.integers(-100, 100, n) / 16.0
    floats[0] = -0.0
    floats[1] = 1e-300
    floats[2] = 1.7e308
    floats[3] = 5e-324
    floats[4] = -1.7e308
    floats[12] = 0.1
    f32 = (rng.integers(-100, 100, n) / 8.0).astype(np.float32)
    f32[5] = np.float32(0.1)
    # Microseconds since the epoch, with values before 1970 and a sub-millisecond part (to show
    # where ms and ns differ).
    micros = (rng.integers(0, 150, n) * 86_400_000_123).astype(np.int64) - 2_000_000_000_000
    micros[6] = -1  # one microsecond before the epoch
    micros[7] = -1_000_001
    micros[8] = 0
    ms = micros // 1000
    ns = micros * 1000 + (rng.integers(0, 10, n))
    ns[6] = -1  # one nanosecond before the epoch: floors to the microsecond before
    ns[7] = -1_000_000_001
    days = rng.integers(-100, 100, n).astype(np.int32)
    days[6] = -1
    days[7] = 0
    d10 = [decimal.Decimal(int(v)) / decimal.Decimal(4) for v in rng.integers(-150, 150, n)]
    d10 = [v.quantize(decimal.Decimal("0.01")) for v in d10]
    d38 = [decimal.Decimal(int(v)) / decimal.Decimal(1024) for v in rng.integers(-200, 200, n)]
    d38 = [v.quantize(decimal.Decimal("0.0000000001")) for v in d38]
    half = (rng.integers(-200, 200, n) / 16.0).astype(np.float16)
    pool = [bytes(rng.integers(0, 256, 16, dtype=np.uint8).tolist()) for _ in range(40)]
    uuids = [pool[k % 40] for k in range(n)]
    seconds = ((np.arange(n) % 120) * 28_800_000).astype(np.int64)
    millis = ((np.arange(n) % 120) * 28_000).astype(np.int32)
    u64 = (rng.integers(0, 150, n) * 1_000_000_007).astype(np.uint64)
    u64[9] = 2**63 - 1
    columns = {
        "i64_missing": pa.array(with_missing(ints.tolist(), 10), pa.int64()),
        "int32": pa.array(rng.integers(-200, 200, n).astype(np.int32) * 5000),
        "int8": pa.array(rng.integers(-128, 128, n).astype(np.int8)),
        "uint32": pa.array(rng.integers(0, 150, n).astype(np.uint32) * 4000),
        "uint64": pa.array(u64),
        "f64_missing": pa.array(with_missing(floats.tolist(), 9, 4), pa.float64()),
        "f32": pa.array(f32),
        "bool_missing": pa.array(with_missing([bool(v) for v in rng.integers(0, 2, n)], 7, 2), pa.bool_()),
        "text_missing": pa.array(with_missing(text, 11, 1), pa.string()),
        "ts_ms": pa.array(with_missing(ms.tolist(), 13), pa.timestamp("ms", tz="UTC")),
        "ts_us": pa.array(with_missing(micros.tolist(), 17), pa.timestamp("us", tz="UTC")),
        "ts_ns": pa.array(with_missing(ns.tolist(), 19), pa.timestamp("ns", tz="UTC")),
        "date32": pa.array(with_missing(days.tolist(), 23), pa.date32()),
        "dec_10_2": pa.array(with_missing(d10, 29), pa.decimal128(10, 2)),
        "dec_38_10": pa.array(with_missing(d38, 31), pa.decimal128(38, 10)),
        "float16": pa.array(half, pa.float16()),
        "uuid": pa.array(uuids, pa.uuid()),
        "time_us": pa.array(seconds, pa.time64("us")),
        "time_ms": pa.array(millis, pa.time32("ms")),
        "id": pa.array(i.astype(np.int64)),
    }
    return pa.table(columns)


def duckdb_table(table):
    """The columns DuckDB writes: it has no float16, UUID extension or time32 writer here."""
    keep = [name for name in table.column_names if name not in ("float16", "uuid", "time_ms", "uint64")]
    return table.select(keep)


def write(path, table, **options):
    pq.write_table(table, path, row_group_size=GROUP, **options)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.parquet"):
        old.unlink()
    table = types_table()
    notes = {}

    for name, codec in [("none", "NONE"), ("snappy", "SNAPPY"), ("gzip", "GZIP"), ("zstd", "ZSTD"), ("lz4", "LZ4")]:
        write(OUT / f"types.{name}.parquet", table, compression=codec)
    write(OUT / "types.v2.parquet", table, compression="snappy", data_page_version="2.0")
    core = table.select(["id", "i64_missing", "f64_missing", "bool_missing", "text_missing", "ts_us", "dec_10_2", "date32"])
    write(OUT / "types.v2.none.parquet", core, compression="none", data_page_version="2.0")
    write(OUT / "types.nodict.parquet", core, compression="snappy", use_dictionary=False)

    # Encodings the writer does not choose by itself.
    encodings = {
        "i64_missing": "DELTA_BINARY_PACKED",
        "int32": "DELTA_BINARY_PACKED",
        "uint32": "DELTA_BINARY_PACKED",
        "ts_us": "DELTA_BINARY_PACKED",
        "id": "DELTA_BINARY_PACKED",
        "text_missing": "DELTA_LENGTH_BYTE_ARRAY",
        "f64_missing": "BYTE_STREAM_SPLIT",
        "f32": "BYTE_STREAM_SPLIT",
        "dec_38_10": "BYTE_STREAM_SPLIT",
    }
    write(OUT / "types.encodings.parquet", table.select(list(encodings) + ["bool_missing", "date32"]), compression="snappy", use_dictionary=False,
          column_encoding=encodings)
    byte_arrays = pa.table({
        "name": pa.array([f"user/{k // 5:04d}/item-{k:05d}" for k in range(ROWS)]),
        "tag": pa.array([("x" * (k % 9)) + str(k % 100) for k in range(ROWS)]),
    })
    write(OUT / "bytearray.delta.parquet", byte_arrays, compression="snappy", use_dictionary=False,
          column_encoding={"name": "DELTA_BYTE_ARRAY", "tag": "DELTA_LENGTH_BYTE_ARRAY"}, data_page_version="2.0")

    # Small pages, and a dictionary that overflows part way: pages of two encodings in one chunk.
    write(OUT / "types.pages.parquet", table.select(["id", "i64_missing", "text_missing", "f64_missing"]),
          compression="snappy", data_page_size=2048, dictionary_pagesize_limit=256)

    legacy = pa.table({"t": pa.array([datetime.datetime(1999, 12, 31, 23, 59, 59, 123456), None,
                                       datetime.datetime(1960, 1, 1, 0, 0, 0, 1),
                                       datetime.datetime(2262, 4, 11, 12, 0, 0, 999999)],
                                      pa.timestamp("us"))})
    pq.write_table(legacy, OUT / "int96.parquet", use_deprecated_int96_timestamps=True)
    pq.write_table(pa.table({"a": pa.array([], pa.int64()), "b": pa.array([], pa.string())}),
                   OUT / "empty.parquet")

    # A second writer: DuckDB.
    common = duckdb_table(table)
    connection = duckdb.connect()
    connection.register("t", common)
    for name, options in [("default", ""), ("zstd", ", CODEC 'zstd'")]:
        path = OUT / f"types.duckdb.{name}.parquet"
        connection.execute(f"COPY t TO '{path}' (FORMAT parquet, ROW_GROUP_SIZE {GROUP}{options})")

    # Refusals.
    nested = pa.table({
        "id": pa.array(range(10), pa.int64()),
        "items": pa.array([[k, k + 1] for k in range(10)], pa.list_(pa.int64())),
        "label": pa.array([f"r{k}" for k in range(10)]),
    })
    pq.write_table(nested, OUT / "nested.parquet")
    pq.write_table(table.select(["id", "text_missing", "f64_missing"]), OUT / "brotli.parquet",
                   row_group_size=GROUP, compression="brotli")
    pq.write_table(pa.table({"big": pa.array([1, 2**63, 3], pa.uint64())}), OUT / "uint64_big.parquet")
    # The offending value is the sixth row, after a null and a row-group boundary: the error
    # must name row 5 of the file (from 0), not its place in the page or the row group.
    pq.write_table(pa.table({"big": pa.array([1, None, 3, 4, None, 2**63], pa.uint64())}),
                   OUT / "uint64_big_late.parquet", row_group_size=3)
    pq.write_table(pa.table({"raw": pa.array([b"ok", b"\xff\xfe\x00bad", None], pa.binary()),
                             "n": pa.array([1, 2, 3], pa.int64())}), OUT / "binary.parquet")
    pq.write_table(pa.table({"raw": pa.array([b"plain", b"ascii", None], pa.binary()),
                             "n": pa.array([1, 2, 3], pa.int64())}), OUT / "binary_utf8.parquet")

    good = (OUT / "types.pages.parquet").read_bytes()
    (OUT / "cut.parquet").write_bytes(good[: len(good) * 7 // 10])
    footer_length = int.from_bytes(good[-8:-4], "little")
    footer_start = len(good) - 8 - footer_length
    corrupt = bytearray(good)
    corrupt[footer_start : footer_start + 24] = b"\xff" * 24
    (OUT / "corrupt_footer.parquet").write_bytes(bytes(corrupt))
    too_long = bytearray(good)
    too_long[-8:-4] = (len(good)).to_bytes(4, "little")
    (OUT / "footer_too_long.parquet").write_bytes(bytes(too_long))
    (OUT / "not_parquet.parquet").write_bytes(b"this is not a parquet file at all, only text\n" * 3)

    # An encrypted file, with an in-memory key management client as pyarrow's own tests use.
    try:
        import base64
        import pyarrow.parquet.encryption as pe

        class InMemoryKms(pe.KmsClient):
            def __init__(self, config):
                pe.KmsClient.__init__(self)
                self.keys = {"footer": b"0123456789abcdef", "column": b"fedcba9876543210"}

            def wrap_key(self, key_bytes, master_key_identifier):
                return base64.b64encode(bytes(a ^ b for a, b in zip(key_bytes, self.keys[master_key_identifier] * 4)))

            def unwrap_key(self, wrapped_key, master_key_identifier):
                raw = base64.b64decode(wrapped_key)
                return bytes(a ^ b for a, b in zip(raw, self.keys[master_key_identifier] * 4))

        factory = pe.CryptoFactory(lambda config: InMemoryKms(config))
        connection_config = pe.KmsConnectionConfig()
        encryption = pe.EncryptionConfiguration(
            footer_key="footer", column_keys={"column": ["id"]}, encryption_algorithm="AES_GCM_V1",
            cache_lifetime=datetime.timedelta(minutes=1), data_key_length_bits=128)
        properties = factory.file_encryption_properties(connection_config, encryption)
        small = pa.table({"id": pa.array(range(100), pa.int64()), "v": pa.array([float(k) for k in range(100)])})
        with pq.ParquetWriter(OUT / "encrypted.parquet", small.schema, encryption_properties=properties) as writer:
            writer.write_table(small)
        notes["encrypted"] = "written with an in-memory KMS client (footer encrypted)"
        plain_footer = pe.EncryptionConfiguration(
            footer_key="footer", column_keys={"column": ["id"]}, encryption_algorithm="AES_GCM_V1",
            plaintext_footer=True, cache_lifetime=datetime.timedelta(minutes=1), data_key_length_bits=128)
        properties = factory.file_encryption_properties(connection_config, plain_footer)
        with pq.ParquetWriter(OUT / "encrypted_plain_footer.parquet", small.schema,
                              encryption_properties=properties) as writer:
            writer.write_table(small)
        notes["encrypted_plain_footer"] = "written with a plaintext footer; the id column is encrypted"
    except Exception as error:  # pragma: no cover - recorded in the README
        notes["encrypted"] = f"not written: {type(error).__name__}: {error}"

    write_readme(notes)


def write_readme(notes):
    lines = [
        "# Parquet fixtures",
        "",
        "Written by `evaluation/development/frames/generate_parquet.py` with "
        f"pyarrow {pa.__version__}, DuckDB {duckdb.__version__} and NumPy {np.__version__}. "
        "The table of `types.*` has 3,000 rows in row groups of 1,000 (`id`, plus every kind the "
        "reader converts); the other files are described below.",
        "",
        "| File | Bytes | sha256 |",
        "|---|---:|---|",
    ]
    total = 0
    for path in sorted(OUT.glob("*.parquet")):
        data = path.read_bytes()
        total += len(data)
        lines.append(f"| `{path.name}` | {len(data)} | `{hashlib.sha256(data).hexdigest()}` |")
    lines += ["", f"Total: {total} bytes.", ""]
    lines += [
        "What each group of files is for:",
        "",
        "- `types.none`, `types.snappy`, `types.gzip`, `types.zstd`, `types.lz4`: one codec each "
        "(`lz4` is written as `LZ4_RAW`; pyarrow cannot write the older Hadoop-framed `LZ4`).",
        "- `types.snappy` has version 1 data pages (pyarrow's default); `types.v2` has version 2 pages. `types.v2.none` and `types.nodict` hold eight of the columns (`id`, `i64_missing`, `f64_missing`, `bool_missing`, `text_missing`, `ts_us`, `dec_10_2`, `date32`) to keep the files small.",
        "- `types.nodict`: no dictionary encoding. `types.encodings` (eleven columns): DELTA_BINARY_PACKED, "
        "DELTA_LENGTH_BYTE_ARRAY and BYTE_STREAM_SPLIT columns. `bytearray.delta`: "
        "DELTA_BYTE_ARRAY and DELTA_LENGTH_BYTE_ARRAY text in version 2 pages.",
        "- `types.pages`: small pages and a dictionary that overflows, so one chunk holds pages of "
        "two encodings.",
        "- `types.duckdb.default`, `types.duckdb.zstd`: the same table without `float16`, `uuid`, "
        "`time_ms` and `uint64` (DuckDB writes none of them from Arrow), written by DuckDB.",
        "- `int96`: legacy INT96 timestamps. `empty`: two columns, no rows.",
        "- `brotli`: three columns written with Brotli pages, which read like any other codec.",
        "- Refusals: `nested` (a list column), `uint64_big` and `uint64_big_late` (a value above the largest "
        "i64, the second after a null and a row-group boundary), `binary` (bytes that are not UTF-8, no annotation), `cut` (70 percent of "
        "`types.pages`), `corrupt_footer`, `footer_too_long`, `not_parquet`, `encrypted` and "
        "`encrypted_plain_footer`. `binary_utf8` is the same shape with bytes that are UTF-8, "
        "and reads as text.",
    ]
    for key, value in notes.items():
        lines.append(f"- {key}: {value}")
    (OUT / "README.md").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    sys.exit(main())
