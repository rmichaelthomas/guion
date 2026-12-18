"""Cross-checks frames round 2 (artifact format 113) against Python's own libraries.

Run in the virtual environment of requirements.txt (pandas, pyarrow and tzdata), with a built `guion`:

    .venv/bin/python3 verify_round2.py [--guion PATH] [--work DIR] [--only tz,timestamps,csv,lz4,parquet,speed]

Sections:

  tz          every IANA name Python knows, at transitions and random instants (about 216,000
              cases): time_local_datetime and time_zone_offset against zoneinfo, and against zic
              2026c's own output (crates/tz/tests/reference), since the bundled tzdata is newer.
  timestamps  time_parse_timestamps and parse_timestamp_with against datetime.strptime and
              pandas.to_datetime(format=...) on 20 formats and 30,000 values.
  csv         csv_read_columns_with / _bytes / chunked against pandas.read_csv on 99 fixtures.
  lz4         lz4_frame_compress and lz4_frame_decompress against pyarrow's lz4 codec (both ways).
  parquet     parquet_row_groups against pyarrow's row group statistics, and parquet_read_columns_groups.
  speed       timings against pandas (not run by default; pass --only speed).

Each section prints its counts and any difference; the script exits 1 if a section that must be
exact (everything but `speed`) reports a mismatch it does not list as expected.
"""

import argparse
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parents[3]


def reference_jsonl(work):
    """The zic 2026c reference of the tz crate, decompressed to the work directory."""
    source = REPO / "crates/tz/tests/reference/zic-2026c.jsonl.zst"
    target = work / "ref.jsonl"
    try:
        from compression import zstd  # Python 3.14
        target.write_bytes(zstd.decompress(source.read_bytes()))
    except ImportError:
        subprocess.run(["zstd", "-dc", str(source)], stdout=open(target, "wb"), check=True)


def run(work, env, script, *args):
    result = subprocess.run([sys.executable, str(work / script), *args], cwd=work, env=env,
                            capture_output=True, text=True)
    sys.stdout.write(result.stdout)
    sys.stderr.write(result.stderr)
    return result.returncode


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--guion", default=str(REPO / "target/debug/guion"))
    parser.add_argument("--work")
    parser.add_argument("--only", default="tz,timestamps,csv,lz4,parquet")
    args = parser.parse_args()
    work = pathlib.Path(args.work or tempfile.mkdtemp(prefix="guion-round2-"))
    work.mkdir(parents=True, exist_ok=True)
    for name in os.listdir(HERE):
        if name != "verify_round2.py" and (name.endswith(".py") or name.endswith(".gu")):
            shutil.copy(HERE / name, work / name)
    env = dict(os.environ, GUION=args.guion)
    failed = 0
    for section in args.only.split(","):
        print(f"== {section}")
        if section == "tz":
            reference_jsonl(work)
            code = run(work, env, "gen_tz.py")
            if code == 0:
                code = subprocess.run([args.guion, "run", "tz.gu", "--approve-capabilities"], cwd=work).returncode
            if code == 0:
                code = run(work, env, "cmp_tz.py")
        elif section == "timestamps":
            code = run(work, env, "ts_cmp.py")
        elif section == "csv":
            code = run(work, env, "csv_cmp.py")
        elif section == "lz4":
            code = run(work, env, "lz4_cmp.py")
        elif section == "parquet":
            code = run(work, env, "pq_cmp.py")
        elif section == "speed":
            run(work, env, "speed_ts.py")
            code = run(work, env, "speed_csv.py")
        else:
            print("unknown section")
            code = 1
        failed += code != 0
    print(f"work directory: {work}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
