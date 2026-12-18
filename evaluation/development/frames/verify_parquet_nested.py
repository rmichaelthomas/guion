#!/usr/bin/env python3
"""pyarrow reads what Guion writes: nested, bytes and encrypted Parquet columns (artifact format 112).

Run with pyarrow installed and a built `guion` binary:

    python3 verify_parquet_nested.py [--guion PATH]

A throwaway project runs `write_parquet_nested.gu`, which writes a frame with a list, a list of
text, bytes, a struct, a map and a list of lists (each with missing values) with every codec, and
encrypted in every layout. pyarrow then reads each file (the encrypted ones through an in-memory KMS
client that unwraps the key metadata Guion was given) and its cells are compared, as text, with the
table the frame was built from. Prints one line a file and exits 1 if any differs.
"""
import argparse
import base64
import datetime
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile

import pyarrow as pa
import pyarrow.parquet as pq
import pyarrow.parquet.encryption as pe

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import parquet_reference  # noqa: E402

ROOT = HERE.parents[2]
MASTERS = {"footer": b"0123456789abcdef", "column": b"fedcba9876543210"}
DEKS = {"footer": b"0123456789abcdef", "column": b"fedcba9876543210"}


def wrapped(master):
    return base64.b64encode(bytes(a ^ b for a, b in zip(DEKS[master], MASTERS[master] * 4))).decode()


def material(master):
    return json.dumps({
        "keyMaterialType": "PKMT1", "internalStorage": True, "isFooterKey": master == "footer",
        "kmsInstanceID": "DEFAULT", "kmsInstanceURL": "DEFAULT", "masterKeyID": master,
        "wrappedDEK": wrapped(master), "doubleWrapping": False}, separators=(",", ":"))


class Kms(pe.KmsClient):
    def __init__(self, config):
        pe.KmsClient.__init__(self)

    def wrap_key(self, key_bytes, master_key_identifier):
        raise NotImplementedError

    def unwrap_key(self, wrapped_key, master_key_identifier):
        raw = base64.b64decode(wrapped_key)
        return bytes(a ^ b for a, b in zip(raw, MASTERS[master_key_identifier] * 4))


def expected_table():
    record = pa.struct([("n", pa.int64()), ("label", pa.string())])
    return pa.table({
        "id": pa.array([0, 1, 2, 3, 4], pa.int64()),
        "ints": pa.array([[1, 2, 3], [], [4], [5, 6], []], pa.list_(pa.int64())),
        "words": pa.array([["a", "b"], ["c"], [], ["d", "e", "f"], ["g"]], pa.list_(pa.string())),
        "blob": pa.array([bytes([0, 255, 128]), b"", bytes([1, 2]), bytes([255]), bytes([9, 9, 9, 9])], pa.binary()),
        "record": pa.array([{"n": 10, "label": "x"}, {"n": 20, "label": "y"}, None, {"n": 40, "label": "x"}, {"n": 50, "label": "y"}], record),
        "pairs": pa.array([[("k1", 1), ("k2", 2)], [], [("k3", 3)], None, []], pa.map_(pa.string(), pa.int64())),
        "grid": pa.array([[[1, 2], []], None, [[3]], [], [[4, 5]]], pa.list_(pa.list_(pa.int64()))),
    })


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--guion", default=str(ROOT / "target" / "debug" / "guion"))
    arguments = parser.parse_args()
    work = pathlib.Path(tempfile.mkdtemp(prefix="parquet-nested-"))
    project = work / "app"
    (project / "src").mkdir(parents=True)
    (project / "guion.toml").write_text('[project]\nname = "verify"\nversion = "0.1.0"\nentry = "src/main.gu"\n')
    source = (HERE / "write_parquet_nested.gu").read_text()
    source = source.replace("@FOOTER_META@", material("footer").replace('"', '\\"')).replace("@COLUMN_META@", material("column").replace('"', '\\"'))
    (project / "src" / "main.gu").write_text(source)

    def guion(*args):
        return subprocess.run([arguments.guion, *args], cwd=project, capture_output=True, text=True)

    added = guion("add", "frames", "--path", str(ROOT / "packages" / "frames"), "--approve-capabilities")
    if added.returncode != 0:
        print(added.stdout, added.stderr)
        return 1
    ran = guion("run", "src/main.gu")
    if ran.returncode != 0 or "written" not in ran.stdout:
        print(ran.stdout[-3000:], ran.stderr[-3000:])
        return 1
    wanted = parquet_reference.render_table(expected_table())
    factory = pe.CryptoFactory(lambda config: Kms(config))
    decryption = pe.DecryptionConfiguration(cache_lifetime=datetime.timedelta(minutes=1))
    failures = 0
    plain = [f"plain-{codec}.parquet" for codec in ["none", "snappy", "gzip", "zstd", "brotli", "lz4_raw"]]
    encrypted = ["enc-gcm.parquet", "enc-ctr.parquet", "enc-plain-footer.parquet", "enc-columns.parquet", "enc-aad-stored.parquet"]
    for name in plain + encrypted:
        path = project / name
        try:
            if name in encrypted:
                properties = factory.file_decryption_properties(pe.KmsConnectionConfig(), decryption)
                table = pq.ParquetFile(path, decryption_properties=properties).read()
            else:
                table = pq.read_table(path)
            got = parquet_reference.render_table(table)
            status = "ok" if got == wanted else "DIFFERENT"
            if got != wanted:
                for at, (a, b) in enumerate(zip(wanted, got)):
                    if a != b:
                        print(f"  line {at}: pyarrow {b!r}, expected {a!r}")
                        break
        except Exception as error:  # noqa: BLE001
            status = f"pyarrow error: {type(error).__name__}: {error}"
        failures += status != "ok"
        print(f"{name:32} {status}")
    shutil.rmtree(work, ignore_errors=True)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
