# feat/xml-mime-encodings — measurements after the build

Commit: 441946125ae9be4aa681e094e232431a770c7ca3 (feat/xml-mime-encodings). Machine: Apple M1 Pro, macOS 27.0.1. Taken 2026-12-11. Before: `feat-xml-mime-encodings-benchmarks-pre.md` (main at ab463cd).

## cargo xtask outside-check (run 1)

```
hello world                      median       5.2 ms  (7 reps)
guion     5000 rows            median      36.9 ms
python    5000 rows            median      32.3 ms
  output byte-identical: True
guion   200000 rows            median     456.5 ms
python  200000 rows            median     338.3 ms
  output byte-identical: True
hello world: 5.2 ms against baseline 6.1 ms (-14.8%)
JSONL summary, 200000 rows, Guion: 456.5 ms against baseline 420.6 ms (+8.5%)
JSONL summary, 5000 rows, Guion: 36.9 ms against baseline 23.1 ms (+59.7%)
JSONL summary, 200000 rows, Guion: 456.5 ms against baseline 420.6 ms (+8.5%), over the 5% allowance
JSONL summary, 5000 rows, Guion: 36.9 ms against baseline 23.1 ms (+59.7%), over the 5% allowance
outside-check failed
exit 1
```

## cargo xtask outside-check (run 2)

```
hello world                      median       6.5 ms  (7 reps)
guion     5000 rows            median      36.1 ms
python    5000 rows            median      32.1 ms
  output byte-identical: True
guion   200000 rows            median     454.0 ms
python  200000 rows            median     335.6 ms
  output byte-identical: True
hello world: 6.5 ms against baseline 6.1 ms (+6.6%)
JSONL summary, 200000 rows, Guion: 454.0 ms against baseline 420.6 ms (+7.9%)
JSONL summary, 5000 rows, Guion: 36.1 ms against baseline 23.1 ms (+56.3%)
hello world: 6.5 ms against baseline 6.1 ms (+6.6%), over the 5% allowance
JSONL summary, 200000 rows, Guion: 454.0 ms against baseline 420.6 ms (+7.9%), over the 5% allowance
JSONL summary, 5000 rows, Guion: 36.1 ms against baseline 23.1 ms (+56.3%), over the 5% allowance
outside-check failed
exit 1
```

Both runs are over the 5% allowance against baseline-0.2.0 in the row cases, as main's were before the build (see the pre file). Like for like, main's release binary (built from ab463cd) and this branch's, run alternately with `evaluation/outside/jsonl-summary/run.py` (side, hello ms, 5000 rows ms, 200000 rows ms, output identical):

```
main 6.5 37.7 454.3 True
branch 6.2 35.7 451.7 True
main 7.8 37.8 454.9 True
branch 6.7 35.7 452.4 True
main 7.5 37.7 455.6 True
branch 5.0 37.4 453.9 True
```

The branch is no slower than main in any case. Hello world from source is faster because `guion run` no longer hashes every standard-library file on each run (commit 44194612): 36.0M instructions retired against 55.5M for main (`/usr/bin/time -l`, five runs each).

## scripts/verify-vm-size.sh check

```
base main: ab463cdaa842afc32d945eed237f76e6a72aaec6
572 base signatures, 37 added, 0 removed, 0 changed
A1   no existing built-in signature changed or removed (by name)    PASS
   Compiling guion-cli v0.13.0 (/Users/rmichaelthomas/guion/crates/cli)
    Finished `dev` profile [optimized + debuginfo] target(s) in 4.81s
A2   surface-diff: additions only (surface is additions only (234 added)) PASS
A5   version unchanged (0.13.0), no tag created                     PASS
A6   AGENTS.md not added or edited                                  PASS
B1   text_contains/text_index_of agree with text_find (native)      PASS
B2   same cases in the browser VM, equal to native                  PASS
    Finished `release` profile [optimized] target(s) in 0.12s
    Finished `test` profile [optimized + debuginfo] target(s) in 0.13s
     Running tests/crypto.rs (target/debug/deps/crypto-30981ebb7eb39413)
     Running tests/pure_ops.rs (target/debug/deps/pure_ops-9e83b5f8ce85780b)
     Running tests/vm_size_workloads.rs (target/debug/deps/vm_size_workloads-c37b899909a49228)
    Finished `dev` profile [optimized + debuginfo] target(s) in 0.13s
C1   shipped guion_vm.wasm answers byte for byte as C0 ("cases": 75 cases) PASS
D1   build-wasm.sh twice: identical modules, equal to the committed files and wasm.build.json PASS
E    guion_vm.wasm committed at base: 6892782 bytes; built from this tree as release (C0): 8606875 bytes; shipped: 7248616 bytes
all blocking checks passed
```
