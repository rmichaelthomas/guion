#!/bin/sh
# Speed gates of Batch 2, each a command that exits non-zero when it fails.
#
#   scripts/verify-batch-2-speed.sh [merge|csv]    (default: every row)
#
# merge: runs crates/runtime/examples/merge_seal_speed RUNS times (default 5; each run takes about
# 12 s) and takes the median of each row over the runs.
#   - FAIL when a row with machine code on is more than 1.05x the same row with the interpreter
#     alone (rows under 0.05 ms must also differ by more than 0.005 ms, the timer's resolution);
#   - FAIL when the apply row (one writer's 10,000 concurrent inserts applied to the other's
#     20,000-element copy) is over APPLY_ALLOWANCE_MS in either mode.
#   The allowance is 580 ms. Measured on the M1 Pro with nothing else running, five runs: apply
#   472 to 489 ms (median 482) with machine code, 470 to 479 ms (median 475) interpreter only; with
#   another build running, single runs went from 484 to 649 ms and medians of 7 from 488 to 545 ms.
#   580 is the quiet median plus 20 percent, so contention does not fail the check and the 925 ms
#   this row took before the fix (machine code on) does. The Batch 2 target of 450 ms is printed
#   and reported as MISSED when the median is over it; it does not fail the script.
#
# csv: runs evaluation/development/frames/read_compute.py TRIALS times (default 15; needs its .venv
# with pandas and programs/data/rows.csv) and takes the median per-read time of Guion's frame_read_csv
# of 1,000,000 rows (compute only, 36 MB).
#   - FAIL when the median is over CSV_ALLOWANCE_MS (27). Measured with the machine nearly idle: 21.7 ms
#     median, trials from 10.1 to 32.6 ms; before the change 32.2 ms, trials 21.5 to 44.3. The Batch 2
#     target is 24 ms; the allowance is the target plus the spread seen between medians of 15 trials.
#   - Prints MISSED when the median is over the 24 ms target (information, not a gate).
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO" || exit 2
RUNS=${RUNS:-5}
APPLY_ALLOWANCE_MS=${APPLY_ALLOWANCE_MS:-580}
APPLY_TARGET_MS=450
CSV_TRIALS=${CSV_TRIALS:-15}
CSV_ALLOWANCE_MS=${CSV_ALLOWANCE_MS:-27}
CSV_TARGET_MS=24
RATIO_LIMIT=1.05
WHAT=${1:-all}
OUT="$REPO/target/verify-batch-2-speed"
mkdir -p "$OUT"
FAILED=0

merge_rows() {
  cargo build --release -p guion-runtime --example merge_seal_speed > "$OUT/merge-build.log" 2>&1 || {
    echo "FAIL merge: the example does not build (see $OUT/merge-build.log)"
    FAILED=1
    return
  }
  # The newest binary of the example, whatever its hash.
  bin=$(ls -t "${CARGO_TARGET_DIR:-$REPO/target}"/release/examples/merge_seal_speed-* 2>/dev/null \
    | grep -v '\.d$' | grep -v '\.rmeta$' | head -1)
  [ -n "$bin" ] || { echo "FAIL merge: no example binary"; FAILED=1; return; }
  i=1
  while [ "$i" -le "$RUNS" ]; do
    "$bin" > "$OUT/merge-run-$i.txt" 2>&1 || { echo "FAIL merge: run $i failed"; FAILED=1; return; }
    i=$((i + 1))
  done
  python3 - "$OUT" "$RUNS" "$RATIO_LIMIT" "$APPLY_ALLOWANCE_MS" "$APPLY_TARGET_MS" <<'PY' || FAILED=1
import statistics, sys
out, runs, limit, allowance, target = sys.argv[1], int(sys.argv[2]), float(sys.argv[3]), float(sys.argv[4]), float(sys.argv[5])
rows = {}
for run in range(1, runs + 1):
    for line in open(f"{out}/merge-run-{run}.txt"):
        if not line.startswith("|") or line.startswith("|--") or line.startswith("| row"):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        rows.setdefault(cells[0], {}).setdefault(cells[1], []).append(float(cells[2].split()[0]))
failed = False
for name, modes in rows.items():
    on = statistics.median(modes["machine code on"])
    off = statistics.median(modes["interpreter only"])
    short = name[:58]
    if name.startswith("first call") or name.startswith("fugue_length"):
        print(f"INFO {short}: machine code {on:.3f} ms, interpreter {off:.3f} ms (not gated)")
        continue
    ratio = on / off if off else 0.0
    tiny = off < 0.05 and abs(on - off) <= 0.005
    verdict = "ok" if ratio <= limit or tiny else "FAIL"
    failed |= verdict == "FAIL"
    print(f"{verdict.upper() if verdict == 'FAIL' else 'PASS'} {short}: machine code {on:.3f} ms, interpreter {off:.3f} ms, ratio {ratio:.3f} (limit {limit})")
    if name.startswith("apply"):
        for label, value in (("machine code", on), ("interpreter", off)):
            over = value > allowance
            failed |= over
            print(f"{'FAIL' if over else 'PASS'} apply row, {label}: {value:.1f} ms against the allowance {allowance:.0f} ms")
            if value > target:
                print(f"MISSED apply row target of {target:.0f} ms ({label}: {value:.1f} ms; information, not a gate)")
sys.exit(1 if failed else 0)
PY
}

csv_row() {
  cargo build --release -p guion-cli > "$OUT/csv-build.log" 2>&1 || {
    echo "FAIL csv: guion does not build (see $OUT/csv-build.log)"
    FAILED=1
    return
  }
  frames="$REPO/evaluation/development/frames"
  python3 "$frames/read_compute.py" "$CSV_TRIALS" "$OUT/csv-read-compute.json" > "$OUT/csv-run.log" 2>&1 || {
    echo "FAIL csv: read_compute.py did not run (see $OUT/csv-run.log)"
    FAILED=1
    return
  }
  # The script rewrites the version of the frames dependency in its programs; put it back.
  git checkout -- evaluation/development/frames/programs_compute/guion.toml 2>/dev/null
  python3 - "$OUT/csv-read-compute.json" "$CSV_ALLOWANCE_MS" "$CSV_TARGET_MS" <<'PY' || FAILED=1
import json, sys
result = json.load(open(sys.argv[1]))
allowance, target = float(sys.argv[2]), float(sys.argv[3])
median = result["per_read_ms"]["guion"]
trials = sorted(result["per_read_ms_trials"]["guion"])
over = median > allowance
print(f"{'FAIL' if over else 'PASS'} csv read of 1,000,000 rows: median {median:.1f} ms of {len(trials)} trials ({trials[0]:.1f} to {trials[-1]:.1f}), allowance {allowance:.0f} ms")
if median > target:
    print(f"MISSED csv target of {target:.0f} ms (median {median:.1f} ms; information, not a gate)")
sys.exit(1 if over else 0)
PY
}

case "$WHAT" in
  merge) merge_rows ;;
  csv) csv_row ;;
  all) merge_rows; csv_row ;;
  *) echo "usage: $0 [merge|csv]"; exit 2 ;;
esac

if [ "$FAILED" -ne 0 ]; then
  echo "verify-batch-2-speed: FAILED"
  exit 1
fi
echo "verify-batch-2-speed: all gates passed"
