"""Cross-checks Guion's Parquet reader and writer against pyarrow, pandas and DuckDB.

Run in the virtual environment of requirements.txt, with a built `guion` binary:

    .venv/bin/python3 verify_parquet.py [--guion PATH] [--work DIR] [--report FILE]

Prints a pass/fail table and writes the report (default: parquet-verification.md in the work
directory, never the repository). The
sections are A (Guion reads every fixture; every cell is compared with pyarrow), B (Guion
writes the types table with every codec; pyarrow, pandas, DuckDB and Guion read it back
identically), C (every refusal fixture gives its exact code), D (parquet_schema agrees with
pyarrow's schema) and E (writing twice gives identical bytes).
"""

import argparse
import datetime
import decimal
import json
import math
import pathlib
import shutil
import struct
import subprocess
import sys
import tempfile
import uuid

import duckdb
import pandas as pd
import pyarrow as pa
import pyarrow.parquet as pq

ROOT = pathlib.Path(__file__).resolve().parents[3]
FIXTURES = ROOT / "packages" / "frames" / "fixtures" / "parquet"
FRAMES = ROOT / "packages" / "frames"
CODECS = ["none", "snappy", "gzip", "zstd", "lz4_raw"]

READABLE = [
    "types.none", "types.snappy", "types.gzip", "types.zstd", "types.lz4", "types.v2",
    "types.v2.none", "types.nodict", "types.encodings", "types.pages", "types.duckdb.default",
    "types.duckdb.zstd", "bytearray.delta", "int96", "empty", "binary_utf8",
]
REFUSALS = {
    "nested": "E_PARQUET_UNSUPPORTED",
    "brotli": "E_PARQUET_UNSUPPORTED",
    "uint64_big": "E_PARQUET_VALUE",
    "uint64_big_late": "E_PARQUET_VALUE",
    "binary": "E_PARQUET_UNSUPPORTED",
    "cut": "E_PARQUET_FORMAT",
    "corrupt_footer": "E_PARQUET_FORMAT",
    "footer_too_long": "E_PARQUET_FORMAT",
    "not_parquet": "E_PARQUET_FORMAT",
    "encrypted": "E_PARQUET_UNSUPPORTED",
    "encrypted_plain_footer": "E_PARQUET_UNSUPPORTED",
}


# Where the oversized UINT64 value sits: the error must name the column and the row in the
# file (counting from 0), not its place in a page or a row group.
VALUE_ROWS = {"uint64_big": ("big", 1), "uint64_big_late": ("big", 5)}


def kind_of(arrow_type):
    if pa.types.is_boolean(arrow_type):
        return "bool"
    if pa.types.is_integer(arrow_type) or pa.types.is_time(arrow_type):
        return "i64"
    if pa.types.is_floating(arrow_type) or pa.types.is_decimal(arrow_type):
        return "f64"
    if pa.types.is_timestamp(arrow_type) or pa.types.is_date(arrow_type):
        return "timestamp"
    return "text"


def expected(table):
    """The values Guion must give, by column name: (kind, list with None for missing)."""
    result = {}
    for name in table.column_names:
        column = table.column(name)
        arrow_type = column.type
        if isinstance(arrow_type, pa.ExtensionType):
            column = pa.chunked_array([chunk.storage for chunk in column.chunks], arrow_type.storage_type)
            arrow_type = column.type
        kind = kind_of(arrow_type)
        if pa.types.is_timestamp(arrow_type):
            raw = column.cast(pa.int64()).to_pylist()
            unit = arrow_type.unit
            values = [
                None if v is None else (v * 1000 if unit == "ms" else v if unit == "us" else v // 1000 if unit == "ns" else v * 1_000_000)
                for v in raw
            ]
        elif pa.types.is_date32(arrow_type):
            values = [None if v is None else v * 86_400_000_000 for v in column.cast(pa.int32()).to_pylist()]
        elif pa.types.is_time32(arrow_type):
            values = [None if v is None else v * 1000 for v in column.cast(pa.int32()).to_pylist()]
        elif pa.types.is_time64(arrow_type):
            values = [None if v is None else (v if arrow_type.unit == "us" else v // 1000) for v in column.cast(pa.int64()).to_pylist()]
        elif pa.types.is_decimal(arrow_type):
            values = [None if v is None else float(v) for v in column.to_pylist()]
        elif pa.types.is_floating(arrow_type):
            values = [None if v is None else float(v) for v in column.to_pylist()]
        elif pa.types.is_fixed_size_binary(arrow_type) and arrow_type.byte_width == 16 or arrow_type == pa.uuid():
            values = [None if v is None else str(v if isinstance(v, uuid.UUID) else uuid.UUID(bytes=v)) for v in column.to_pylist()]
        elif pa.types.is_binary(arrow_type) or pa.types.is_large_binary(arrow_type):
            values = [None if v is None else v.decode("utf-8") for v in column.to_pylist()]
        else:
            values = column.to_pylist()
        result[name] = (kind, values)
    return result


def same(a, b):
    if a is None or b is None:
        return a is None and b is None
    if isinstance(a, float) or isinstance(b, float):
        if isinstance(a, float) and isinstance(b, float) and math.isnan(a) and math.isnan(b):
            return True
        return float(a) == float(b) and math.copysign(1.0, float(a)) == math.copysign(1.0, float(b))
    return a == b and type(a) is type(b) or (isinstance(a, (int, bool)) and isinstance(b, (int, bool)) and a == b and isinstance(a, bool) == isinstance(b, bool))


def compare(want, got_kinds, got_rows):
    """Returns a list of difference descriptions between pyarrow's values and Guion's."""
    problems = []
    names = list(want)
    if [n for n, _ in got_kinds] != names:
        return [f"columns {[n for n, _ in got_kinds]} != {names}"]
    for (name, got_kind) in got_kinds:
        kind, values = want[name]
        if got_kind != kind:
            problems.append(f"{name}: kind {got_kind} != {kind}")
    rows = len(next(iter(want.values()))[1]) if want else 0
    if len(got_rows) != rows:
        problems.append(f"{len(got_rows)} rows != {rows}")
        return problems
    for name in names:
        kind, values = want[name]
        for index, value in enumerate(values):
            got = got_rows[index].get(name)
            if kind == "f64" and got is not None:
                got = float(got)
            if not same(value, got):
                problems.append(f"{name} row {index}: {got!r} != {value!r}")
                break
    return problems


def guion_driver(fixtures, outputs):
    lines = [
        'import "pkg:frames/src/lib.gu"',
        'import "std:parquet"',
        "",
        "fn as_micros(frame: Frame) -> Result[Frame, StdError]:",
        "    var columns: List[Column] = []",
        "    for column in frame_columns(frame):",
        '        if column_kind(column) == "timestamp":',
        '            set columns = list_push(columns, column_cast(column, "i64")?)',
        "        else:",
        "            set columns = list_push(columns, column)",
        "    return frame_new(columns)",
        "",
        "fn kinds(frame: Frame) -> Text:",
        '    var line = ""',
        "    for column in frame_columns(frame):",
        '        set line = line + column_name(column) + "=" + column_kind(column) + ";"',
        "    return line",
        "",
        "fn dump(label: Text, path: Text, out: Text) -> Int:",
        "    let read = frame_read_parquet(path)",
        "    if not is_ok(read):",
        "        let problem = error(read)",
        '        print("ERR\\t" + label + "\\t" + problem.code + "\\t" + problem.message)',
        "        return 0",
        "    let frame = unwrap(read)",
        "    let plain = as_micros(frame)",
        "    if not is_ok(plain):",
        '        print("ERR\\t" + label + "\\tCAST\\t" + error(plain).message)',
        "        return 0",
        "    let written = frame_write_jsonl(unwrap(plain), out)",
        "    if not is_ok(written):",
        '        print("ERR\\t" + label + "\\t" + error(written).code + "\\t" + error(written).message)',
        "        return 0",
        '    print("OK\\t" + label + "\\t" + int_to_text(frame_rows(frame)) + "\\t" + kinds(frame))',
        "    return 0",
        "",
        "fn schema(label: Text, path: Text) -> Int:",
        "    let read = parquet_schema(path)",
        "    if not is_ok(read):",
        '        print("SCHEMA_ERR\\t" + label + "\\t" + error(read).code)',
        "        return 0",
        "    for field in unwrap(read):",
        '        var optional = "0"',
        "        if field.optional:",
        '            set optional = "1"',
        '        var nested = "0"',
        "        if field.nested:",
        '            set nested = "1"',
        '        print("SCHEMA\\t" + label + "\\t" + field.name + "\\t" + field.physical + "\\t" + field.logical + "\\t" + field.kind + "\\t" + optional + "\\t" + nested)',
        "    return 0",
        "",
        "fn write_again(label: Text, source: Text, codec: Text, one: Text, two: Text) -> Int:",
        "    let read = frame_read_parquet(source)",
        "    if not is_ok(read):",
        '        print("ERR\\t" + label + "\\t" + error(read).code + "\\t" + error(read).message)',
        "        return 0",
        "    let frame = unwrap(read)",
        "    let first = frame_write_parquet_with(frame, one, codec)",
        "    let second = frame_write_parquet_with(frame, two, codec)",
        "    if not is_ok(first):",
        '        print("ERR\\t" + label + "\\t" + error(first).code + "\\t" + error(first).message)',
        "        return 0",
        "    if not is_ok(second):",
        '        print("ERR\\t" + label + "\\t" + error(second).code + "\\t" + error(second).message)',
        "        return 0",
        '    print("WROTE\\t" + label + "\\t" + int_to_text(unwrap(first)))',
        "    return 0",
        "",
        "fn main() -> Unit:",
    ]
    counter = 0
    for label, path, out in fixtures:
        lines.append(f'    let d{counter} = dump("{label}", "{path}", "{out}")')
        lines.append(f'    let s{counter} = schema("{label}", "{path}")')
        counter += 1
    for label, source, codec, one, two, back in outputs:
        lines.append(f'    let w{counter} = write_again("{label}", "{source}", "{codec}", "{one}", "{two}")')
        lines.append(f'    let b{counter} = dump("{label}.back", "{one}", "{back}")')
        counter += 1
    return "\n".join(lines) + "\n"


def logical_family(text):
    text = text.strip()
    if text in ("None", ""):
        return ""
    return text.split("(")[0].upper()


def schema_matches(pyarrow_column, field):
    """Compares a pyarrow schema column with Guion's ParquetField; returns a problem or None."""
    physical = str(pyarrow_column.physical_type)
    if physical != field["physical"]:
        return f"{pyarrow_column.name}: physical {field['physical']} != {physical}"
    logical = str(pyarrow_column.logical_type)
    family = logical_family(logical)
    mine = logical_family(field["logical"])
    if family != mine:
        return f"{pyarrow_column.name}: logical {field['logical']!r} != {logical!r}"
    if family == "TIMESTAMP":
        unit = {"milliseconds": "MILLIS", "microseconds": "MICROS", "nanoseconds": "NANOS"}[
            logical.split("timeUnit=")[1].split(",")[0]
        ]
        zone = "true" if "isAdjustedToUTC=true" in logical else "false"
        if field["logical"] != f"TIMESTAMP({unit},{zone})":
            return f"{pyarrow_column.name}: {field['logical']!r} != {logical!r}"
    if family == "DECIMAL":
        precision = logical.split("precision=")[1].split(",")[0]
        scale = logical.split("scale=")[1].rstrip(")").split(",")[0]
        if field["logical"] != f"DECIMAL({precision},{scale})":
            return f"{pyarrow_column.name}: {field['logical']!r} != {logical!r}"
    if family == "INT":
        width = logical.split("bitWidth=")[1].split(",")[0]
        signed = "true" if "isSigned=true" in logical else "false"
        if field["logical"] != f"INT({width},{signed})":
            return f"{pyarrow_column.name}: {field['logical']!r} != {logical!r}"
    return None


def read_jsonl(path):
    rows = []
    for line in pathlib.Path(path).read_text(encoding="utf-8").splitlines():
        if line.strip():
            rows.append(json.loads(line))
    return rows


def parse_kinds(text):
    pairs = []
    for item in text.split(";"):
        if item:
            name, _, kind = item.rpartition("=")
            pairs.append((name, kind))
    return pairs


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--guion", default=str(ROOT / "target" / "debug" / "guion"))
    parser.add_argument("--work", default=None)
    parser.add_argument("--report", default=None)
    arguments = parser.parse_args()
    work = pathlib.Path(arguments.work or tempfile.mkdtemp(prefix="parquet-verify-"))
    shutil.rmtree(work, ignore_errors=True)
    project = work / "app"
    (project / "src").mkdir(parents=True)
    (project / "out").mkdir()
    shutil.copytree(FIXTURES, project / "fx")
    (project / "guion.toml").write_text('[project]\nname = "verify"\nversion = "0.1.0"\nentry = "src/main.gu"\n')
    fx = project / "fx"
    outdir = project / "out"

    def rel(path):
        return str(pathlib.Path(path).relative_to(project))

    source = fx / "types.snappy.parquet"
    fixtures = [(name, rel(fx / f"{name}.parquet"), rel(outdir / f"{name}.jsonl")) for name in READABLE]
    fixtures += [(name, rel(fx / f"{name}.parquet"), rel(outdir / f"{name}.jsonl")) for name in REFUSALS]
    outputs = []
    for codec in CODECS:
        outputs.append((f"write.{codec}", rel(source), codec, rel(outdir / f"written.{codec}.parquet"),
                        rel(outdir / f"written2.{codec}.parquet"), rel(outdir / f"written.{codec}.jsonl")))
    for stem in ("empty", "types.duckdb.default"):
        outputs.append((f"write.{stem}", rel(fx / f"{stem}.parquet"), "zstd", rel(outdir / f"written.{stem}.parquet"),
                        rel(outdir / f"written2.{stem}.parquet"), rel(outdir / f"written.{stem}.jsonl")))
    (project / "src" / "main.gu").write_text(guion_driver(fixtures, outputs))

    def guion(*args):
        return subprocess.run([arguments.guion, *args], cwd=project, capture_output=True, text=True)

    added = guion("add", "frames", "--path", str(FRAMES), "--approve-capabilities")
    if added.returncode != 0:
        print(added.stdout, added.stderr)
        return 1
    ran = guion("run", "src/main.gu")
    (work / "driver.log").write_text(ran.stdout + ran.stderr)
    if ran.returncode != 0:
        print(ran.stdout[-3000:], ran.stderr[-3000:])
        return 1
    ok = {}
    errors = {}
    schemas = {}
    wrote = {}
    for line in ran.stdout.splitlines():
        parts = line.split("\t")
        if parts[0] == "OK":
            ok[parts[1]] = (int(parts[2]), parse_kinds(parts[3]))
        elif parts[0] == "ERR":
            errors[parts[1]] = (parts[2], parts[3] if len(parts) > 3 else "")
        elif parts[0] == "SCHEMA":
            schemas.setdefault(parts[1], []).append(
                dict(name=parts[2], physical=parts[3], logical=parts[4], kind=parts[5], optional=parts[6], nested=parts[7])
            )
        elif parts[0] == "SCHEMA_ERR":
            schemas.setdefault(parts[1], []).append(dict(error=parts[2]))
        elif parts[0] == "WROTE":
            wrote[parts[1]] = int(parts[2])

    results = []

    def record(section, name, passed, detail=""):
        results.append((section, name, passed, detail))

    # A. Read.
    original = expected(pq.read_table(source))
    for name in READABLE:
        if name in errors:
            record("A", name, False, f"Guion: {errors[name]}")
            continue
        table = pq.read_table(fx / f"{name}.parquet")
        want = expected(table)
        count, kinds = ok[name]
        problems = compare(want, kinds, read_jsonl(outdir / f"{name}.jsonl") if count else [])
        record("A", f"{name} ({count} rows, {len(kinds)} columns)", not problems, "; ".join(problems[:3]))

    # B. Write: each codec's output read by pyarrow, pandas, DuckDB and Guion.
    def flat(table):
        return expected(table)

    for codec in CODECS:
        path = outdir / f"written.{codec}.parquet"
        label = f"write.{codec}"
        if label not in wrote:
            record("B", codec, False, f"Guion: {errors.get(label)}")
            continue
        readers = {}
        readers["pyarrow"] = flat(pq.read_table(path))
        frame = pd.read_parquet(path, engine="pyarrow", dtype_backend="numpy_nullable")
        pandas_table = pa.Table.from_pandas(frame, preserve_index=False)
        readers["pandas"] = flat(pandas_table)
        readers["duckdb"] = flat(duckdb.sql(f"select * from '{path}'").to_arrow_table())
        count, kinds = ok[f"{label}.back"]
        readers["guion"] = None
        problems = []
        for who in ("pyarrow", "pandas", "duckdb"):
            got = readers[who]
            for name, (kind, values) in original.items():
                other = got.get(name)
                if other is None:
                    problems.append(f"{who}: column {name} missing")
                    break
                bad = next(
                    (i for i, (a, b) in enumerate(zip(values, other[1])) if not same_loose(a, b, kind, who)),
                    None,
                )
                if bad is not None or len(values) != len(other[1]):
                    problems.append(f"{who}: {name} row {bad}: {other[1][bad] if bad is not None else len(other[1])!r} != {values[bad] if bad is not None else len(values)!r}")
                    break
        problems += [f"guion: {p}" for p in compare(original, kinds, read_jsonl(outdir / f"written.{label[6:]}.jsonl"))]
        record("B", f"{codec} ({wrote[label]} rows; pyarrow, pandas, DuckDB, Guion)", not problems, "; ".join(problems[:3]))
    # B also checks the empty file and a DuckDB-written one round trip through Guion.
    for stem in ("empty", "types.duckdb.default"):
        label = f"write.{stem}"
        if label not in wrote:
            record("B", stem, False, f"Guion: {errors.get(label)}")
            continue
        path = outdir / f"written.{stem}.parquet"
        want = expected(pq.read_table(fx / f"{stem}.parquet"))
        got = expected(pq.read_table(path))
        count, kinds = ok[f"{label}.back"]
        problems = []
        for name, (kind, values) in want.items():
            if name not in got or len(got[name][1]) != len(values) or not all(same_loose(a, b, kind, "pyarrow") for a, b in zip(values, got[name][1])):
                problems.append(f"{name} differs")
        problems += compare(want, kinds, read_jsonl(outdir / f"written.{label[6:]}.jsonl") if count else [])
        record("B", f"{stem} rewritten with zstd", not problems, "; ".join(problems[:3]))

    # C. Refusals.
    for name, code in REFUSALS.items():
        got = errors.get(name)
        record("C", f"{name}", got is not None and got[0] == code, f"wanted {code}, got {got}")
        if name in VALUE_ROWS:
            column, row = VALUE_ROWS[name]
            said = got[1] if got else ""
            record("C", f"{name} names its column and row",
                   f"`{column}`" in said and f"row {row} of the file" in said, f"message: {said!r}")

    # D. Schema.
    for name in READABLE + [n for n in REFUSALS if n in ("nested", "brotli", "uint64_big", "uint64_big_late", "binary")]:
        mine = schemas.get(name, [])
        try:
            theirs = pq.ParquetFile(fx / f"{name}.parquet").schema
        except Exception as error:  # pragma: no cover
            record("D", name, False, str(error))
            continue
        problems = []
        top = {}
        for column in theirs:
            top[column.path.split(".")[0]] = column
        if [f.get("name") for f in mine] != list(dict.fromkeys(theirs.names)) and name != "nested":
            problems.append(f"names {[f.get('name') for f in mine]} != {theirs.names}")
        if name != "nested":
            for field, column in zip(mine, theirs):
                problem = schema_matches(column, field)
                if problem:
                    problems.append(problem)
        record("D", f"{name} ({len(mine)} fields)", not problems, "; ".join(problems[:3]))

    # E. Determinism.
    for codec in CODECS:
        a = outdir / f"written.{codec}.parquet"
        b = outdir / f"written2.{codec}.parquet"
        record("E", codec, a.exists() and b.exists() and a.read_bytes() == b.read_bytes(), f"{a.stat().st_size if a.exists() else 0} bytes")

    width = max(len(name) for _, name, _, _ in results)
    lines = ["| Section | Check | Result | Detail |", "|---|---|---|---|"]
    failed = 0
    for section, name, passed, detail in results:
        status = "pass" if passed else "FAIL"
        failed += 0 if passed else 1
        lines.append(f"| {section} | {name} | {status} | {detail.replace('|', '/')} |")
        print(f"{section} {name:<{width}} {status} {detail}")
    summary = f"{len(results) - failed} of {len(results)} checks pass"
    print(summary)
    report = [
        "# Parquet verification",
        "",
        f"Run by `evaluation/development/frames/verify_parquet.py` against pyarrow {pa.__version__}, "
        f"pandas {pd.__version__} and DuckDB {duckdb.__version__}.",
        "",
        "- A: Guion reads every fixture and writes JSONL; each cell is compared with pyarrow's value "
        "(integers, booleans, text and timestamps exact, floats bit-exact, decimals equal to `float(Decimal)`).",
        "- B: Guion writes the types table with each codec; pyarrow, pandas, DuckDB and Guion read it back "
        "identically.",
        "- C: each refusal fixture gives its exact error code.",
        "- D: `parquet_schema` agrees with pyarrow's schema on name, physical type and logical type.",
        "- E: writing the same frame twice gives identical bytes.",
        "",
        *lines,
        "",
        summary + ".",
        "",
    ]
    pathlib.Path(arguments.report or work / "parquet-verification.md").write_text("\n".join(report))
    return 1 if failed else 0


def same_loose(a, b, kind, who):
    """Equality between a value from the original table and one a reader returned."""
    if who == "pandas" and kind == "i64" and a is not None and b is not None:
        return a == b
    return same(a, b) or (kind == "f64" and a is not None and b is not None and float(a) == float(b))


if __name__ == "__main__":
    sys.exit(main())
