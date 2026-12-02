# Higher-order operations and sorts over records

A list of 1,000,000 records `P(x: Int, y: Int)`, built in the program, and one operation over it:
`map_list`, `filter_list`, `fold_list`, `sort_by` with a key, `sort_by_int_key`, or the filter, map
and sort together (`all_four`). `build` only builds the list, so what a workload costs beyond
`build` is its operation. The CPython lane is a list of dataclasses with the usual comprehensions,
`functools.reduce` and `sorted(key=...)`. Every pair prints the same checksum; the run stops if they
differ. Run with `python3 run.py [trials] [output.json]`; `GUION=/path/to/guion` names another build
of the CLI (`results_before.json` is the build before these operations ran as machine code).

## Machine and protocol

Apple M1 Pro, 16 GB, macOS-27.0.1-arm64; CPython 3.14.7; `target/release/guion` built from this
tree. 9 trials; each trial runs every lane once in a shuffled order (seed 2026) with
`guion run --no-cache` (compilation included) or `python3 -I`, wall time from process start to
exit. The ratio is Guion over CPython, the median of the paired per-trial ratios with a 95%
bootstrap interval in `results.json`; below 1 means Guion is faster.

## Results

Median wall time, 9 trials.

| workload | Guion before | Guion now | CPython | Guion now / CPython |
|---|---|---|---|---|
| `build` | 0.15 s | 0.15 s | 0.28 s | 0.52 |
| `map` | 0.45 s | 0.22 s | 0.32 s | 0.69 |
| `filter` | 0.46 s | 0.22 s | 0.30 s | 0.75 |
| `fold` | 0.45 s | 0.22 s | 0.35 s | 0.64 |
| `sort_by_key` | 0.65 s | 0.32 s | 0.36 s | 0.88 |
| `sort_by_int_key` | 0.68 s | 0.37 s | 0.45 s | 0.82 |
| `all_four` | 0.84 s | 0.46 s | 0.48 s | 0.94 |

Before, a function that called one of these operations over a list of records had no machine code
(its function value type could not be named), so the whole function ran on the interpreter. Now the
function runs as machine code, the operation walks the record pointers the list holds, and the
element function is called with raw words; a key sort computes its keys that way and orders the
pointers, with the interpreter's charges. A map whose function returns records and a comparator sort
(`sort_by` with two parameters) go through the interpreter's own instruction on values made at
the call.
