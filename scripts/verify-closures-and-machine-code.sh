#!/bin/sh
# Verifies the closures and machine-code batch (known issues 22, 48, 49 and 50) and writes
# closures-and-machine-code-verification.md (sections A to E). Every check is a command.
#
#   scripts/verify-closures-and-machine-code.sh
#
# Needs: Rust 1.97.1 (with the x86_64-pc-windows-gnu target for B6; the msvc target is used when
# it is installed), python3, uv's CPython 3.14.7 for the closures kit (the kit falls back to the
# system python3 and says so), and what scripts/pre-merge-check.sh and scripts/verify-vm-size.sh
# need. A1 builds commit efc73bdc (before the deep-recursion change) in a worktree under
# target/verify-cmc and removes it afterwards. GUION_VERIFY_SKIP_SLOW=1 leaves out E3 to E5 and says
# so in "Not run".
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-cmc"
mkdir -p "$OUT"
DOC="$REPO/closures-and-machine-code-verification.md"
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
BASE_COMMIT=efc73bdc
BLOCKING=0
NOTRUN=""

rows="$OUT/rows"
: > "$rows"
# row SECTION ID TEXT PASS|FAIL|INFO|NOT RUN [blocking]
row() {
  printf '%s|%s|%s|%s\n' "$1" "$2" "$3" "$4" >> "$rows"
  if [ "$4" = FAIL ] && [ "${5:-blocking}" = blocking ]; then BLOCKING=1; fi
}
not_run() { NOTRUN="$NOTRUN
- $1"; }
# check SECTION ID TEXT LOG command...: runs the command, logs its output, records PASS or FAIL.
check() {
  section=$1 id=$2 text=$3 log=$4
  shift 4
  if "$@" > "$OUT/$log" 2>&1; then
    passed=$(grep -o "test result: ok. [0-9]* passed" "$OUT/$log" | awk '{s += $4} END {if (s) print " (" s " tests)"}')
    row "$section" "$id" "\`$*\`: $text$passed" PASS
  else
    row "$section" "$id" "\`$*\`: $text (see target/verify-cmc/$log)" FAIL
  fi
}

echo "building guion in release"
cargo build --release --locked -p guion-cli >/dev/null 2>&1 || { echo "release build failed"; exit 1; }
MACHINE="$(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m), $(sw_vers -productVersion 2>/dev/null || uname -sr)"
GUION="$REPO/target/release/guion"

# ---- A. Speed of the per-element native call -----------------------------------------------------
BASE="$OUT/base"
git worktree remove --force "$BASE" >/dev/null 2>&1
if git worktree add --detach "$BASE" "$BASE_COMMIT" > "$OUT/base-worktree.txt" 2>&1 \
  && (cd "$BASE" && CARGO_TARGET_DIR="$OUT/base-target" cargo build --release --locked -p guion-cli) > "$OUT/base-build.txt" 2>&1; then
  cp "$OUT/base-target/release/guion" "$OUT/guion-base"
  python3 - "$OUT/guion-base" "$GUION" "$REPO/evaluation/development/closures" > "$OUT/regression.txt" 2>&1 <<'EOF'
import os, random, statistics, subprocess, sys, time
base, current, kit = sys.argv[1:4]
lanes = ["map_fold", "sort_by"]
times = {(lane, b): [] for lane in lanes for b in (base, current)}
order = [(lane, b) for lane in lanes for b in (base, current)]
rng = random.Random(2026)
for _ in range(15):
    rng.shuffle(order)
    for lane, b in order:
        start = time.perf_counter()
        subprocess.run([b, "run", "--no-cache", "closure.gu"], cwd=os.path.join(kit, lane),
                       capture_output=True, check=True)
        times[(lane, b)].append(time.perf_counter() - start)
failed = False
for lane in lanes:
    before = statistics.median(times[(lane, base)])
    after = statistics.median(times[(lane, current)])
    ok = after <= before * 1.02
    failed |= not ok
    print(f"{lane} {before:.4f} {after:.4f} {'ok' if ok else 'slower'}")
sys.exit(1 if failed else 0)
EOF
  status=$?
  detail=$(awk '{printf "%s%s %s s before, %s s now", (NR > 1 ? "; " : ""), $1, $2, $3}' "$OUT/regression.txt")
  if [ $status = 0 ]; then
    row A A1 "closures kit, closure lanes of map_fold and sort_by, 15 paired runs each, median against $BASE_COMMIT (before the deep-recursion change), within 2% (run-to-run noise): $detail" PASS
  else
    row A A1 "closures kit lanes slower than $BASE_COMMIT: $detail (see target/verify-cmc/regression.txt)" FAIL
  fi
else
  row A A1 "building $BASE_COMMIT failed (see target/verify-cmc/base-build.txt)" FAIL
fi
git worktree remove --force "$BASE" >/dev/null 2>&1
git worktree prune >/dev/null 2>&1

# ---- B. Remaining edges --------------------------------------------------------------------------
check B B1 "a call through a function value reaches only functions of its type; recursion through a value of the same type is still found; pushes after handing a list to a call that returns it and pushes to a list read from a record field are decided at run time; in-place kernels on arrays read from list items and held records copy as the interpreter does; every program the same on both tiers, at every allocation and instruction limit for those that end in an error" remaining.txt \
  cargo test --release --locked -p guion-runtime --test remaining_machine_code
check B B2 "recursion in machine code under any call depth limit, on a stack of its own" deep-recursion.txt \
  cargo test --release --locked -p guion-runtime --test deep_recursion_native
check B B3 "the closures kit: every lane's output equals CPython's and every lane's functions are machine code" closures-kit-test.txt \
  cargo test --release --locked -p guion-runtime --test closures_kit
if rustup target list --installed 2>/dev/null | grep -qx x86_64-pc-windows-msvc; then
  check B B4 "the Windows stack switch (VirtualAlloc stack, guard page, TEB bounds) compiles for x86_64-pc-windows-msvc" windows-msvc.txt \
    cargo check --locked --target x86_64-pc-windows-msvc -p guion-runtime
else
  row B B4 "x86_64-pc-windows-msvc is not installed here; B5 checks the same code for Windows with the GNU target" INFO
fi
check B B5 "the Windows stack switch compiles for x86_64-pc-windows-gnu (built, not run: no Windows machine here)" windows-gnu.txt \
  cargo check --locked --target x86_64-pc-windows-gnu -p guion-runtime

# ---- C. Kits -------------------------------------------------------------------------------------
check C C1 "machine-code coverage kit, every pattern on both tiers" coverage-kit.txt \
  python3 evaluation/development/machine-code-coverage/run.py --no-build --stage S7 --output target/verify-cmc/coverage.json
python3 - "$OUT/coverage.json" > "$OUT/coverage-rows.txt" 2>&1 <<'EOF'
import json, sys
data = json.load(open(sys.argv[1]))
functions = data["functions"]
total = len(functions)
native = sum(1 for info in functions if info.get("machine_code"))
same = all(run.get("same_output") for run in data.get("refused_today", []))
print(native, total)
sys.exit(0 if native == total and same else 1)
EOF
if [ $? = 0 ]; then
  row C C2 "every function of the coverage kit has machine code ($(awk '{print $1 " of " $2}' "$OUT/coverage-rows.txt")), and the lifted and bug programs give the same output on both tiers" PASS
else
  row C C2 "a function of the coverage kit has no machine code: $(cat "$OUT/coverage-rows.txt")" FAIL
fi
check C C3 "records kit, both tiers agree" records-kit.txt \
  python3 evaluation/development/records/run.py 1 target/verify-cmc/records.json
check C C4 "closures kit, every lane's output equals CPython's on every trial" closures-kit.txt \
  python3 evaluation/development/closures/run.py 1 target/verify-cmc/closures.json

# ---- D. Documents and invariants -----------------------------------------------------------------
if grep -q "^| 22 |" docs/known-issues.md || grep -q "^| 49 |" docs/known-issues.md; then
  row D D1 "known issues 22 and 49 are still listed as open" FAIL
elif grep -q "^- #22:" CHANGELOG.md && grep -q "^- #49:" CHANGELOG.md; then
  row D D1 "known issues 22 and 49 are moved to the CHANGELOG's resolved list; 48 and 50 name only what remains" PASS
else
  row D D1 "known issues 22 and 49 are missing from the CHANGELOG's resolved list" FAIL
fi
if grep -q "artifact format 107" "$OUT/coverage.json" 2>/dev/null || "$GUION" --version | grep -q "artifact format 107"; then
  row D D2 "\`guion --version\`: the artifact format stays 107" PASS
else
  row D D2 "the artifact format changed: $("$GUION" --version)" FAIL
fi
check D D3 "docs/agents/guion-reference.md is generated from the current language/host-api.md" agent-reference.txt \
  cargo run --release --locked -q -p xtask -- agent-reference --check
check D D4 "the browser docs match what the browser VM runs" browser-docs.txt \
  cargo run --release --locked -q -p xtask -- browser-docs --check
python3 - > "$OUT/dependencies.txt" 2>&1 <<'EOF'
import subprocess, sys, tomllib
def deps(rev):
    names = set()
    files = subprocess.run(["git", "ls-tree", "-r", "--name-only", rev], capture_output=True, text=True, check=True).stdout.split()
    for path in files:
        if path.endswith("Cargo.toml"):
            text = subprocess.run(["git", "show", f"{rev}:{path}"], capture_output=True, text=True).stdout
            try:
                doc = tomllib.loads(text)
            except tomllib.TOMLDecodeError:
                continue
            for table in [doc] + list(doc.get("target", {}).values()):
                for key in ("dependencies", "dev-dependencies", "build-dependencies"):
                    names.update(table.get(key, {}).keys())
            names.update(doc.get("workspace", {}).get("dependencies", {}).keys())
    return names
added = sorted(deps("HEAD") - deps("main"))
lock = subprocess.run(["git", "diff", "--quiet", "main", "HEAD", "--", "Cargo.lock"]).returncode
print("added:", added, "Cargo.lock changed:", bool(lock))
sys.exit(1 if added or lock else 0)
EOF
if [ $? = 0 ]; then
  row D D5 "no crate added: no dependency name in any Cargo.toml that main lacks, and Cargo.lock is unchanged against main (windows-sys gains two features, Win32_System_Memory and Win32_System_SystemInformation)" PASS
else
  row D D5 "a dependency changed: $(cat "$OUT/dependencies.txt")" FAIL
fi

# ---- E. Build gates ------------------------------------------------------------------------------
check E E1 "formatting" fmt.txt cargo fmt --all -- --check
check E E2 "lints, every target, warnings denied" clippy.txt \
  cargo clippy --workspace --all-targets --locked -- -D warnings
if [ "$SLOW" = 1 ]; then
  not_run "E3 to E5: the workspace tests, the conformance suite and scripts/pre-merge-check.sh speed (GUION_VERIFY_SKIP_SLOW=1)"
else
  check E E3 "the workspace tests" workspace.txt \
    cargo test --release --locked --workspace --no-fail-fast
  check E E4 "the conformance suite (the cases \`cargo xtask conformance\` runs, without rewriting its committed report)" conformance.txt \
    cargo test --release --locked -p guion-cli --test compiler_conformance --test language_conformance --test compiler_driver -- --test-threads=1
  PY314=${GUION_PY314:-$(uv python find 3.14.7 2>/dev/null)}
  if [ -n "$PY314" ] && [ ! -x "$OUT/py314/bin/python3" ]; then
    "$PY314" -m venv "$OUT/py314" && "$OUT/py314/bin/python3" -m pip -q install -r evaluation/completion/requirements-real-task.txt
  fi
  [ -x "$OUT/py314/bin/python3" ] && PATH="$OUT/py314/bin:$PATH" && export PATH
  check E E5 "everything CI runs on main, and the compute benchmarks against their baselines" pre-merge.txt \
    scripts/pre-merge-check.sh speed
  scripts/verify-vm-size.sh check > "$OUT/vm-size.txt" 2>&1
  if tail -1 "$OUT/vm-size.txt" | grep -q "all blocking checks passed"; then row E E6 "\`scripts/verify-vm-size.sh check\`: $(grep '^E ' "$OUT/vm-size.txt" | sed 's/^E *//')" PASS; else row E E6 "\`scripts/verify-vm-size.sh check\` (see target/verify-cmc/vm-size.txt)" FAIL; fi
fi

# ---- the document --------------------------------------------------------------------------------
section() {
  echo
  echo "## $1"
  echo
  echo "| # | Check | Result |"
  echo "|---|---|---|"
  grep "^$2|" "$rows" | while IFS='|' read -r _ id text result; do echo "| $id | $text | $result |"; done
}
{
  cat "$REPO/scripts/verify-closures-and-machine-code.decisions.md"
  echo
  echo "Generated by \`scripts/verify-closures-and-machine-code.sh\` on $(date -u +%Y-%m-%d) at commit $(git rev-parse --short HEAD), on $MACHINE."
  section "A. Speed of the per-element native call" A
  section "B. Remaining edges" B
  section "C. Kits" C
  section "D. Documents and invariants" D
  section "E. Build gates" E
  echo
  echo "## Not run"
  echo "${NOTRUN:-
- nothing}"
  echo
  if [ "$BLOCKING" = 0 ]; then echo "**Every blocking check passed.**"; else echo "**A blocking check failed.**"; fi
} > "$DOC"
echo "wrote $DOC"
awk -F'|' '{print $2 " " $4}' "$rows"
exit "$BLOCKING"
