# Data labels while a program runs: speed before any change

Taken 2026-12-26 on `main` at `20b61c0c` (the code of `be579978`), Guion 0.17.0, artifact format 118. Machine: Apple M1 Pro, 16 GB, macOS 27.0.1.

## cargo xtask outside-check

```
hello world                      median       5.5 ms  (7 reps)
guion     5000 rows            median      16.3 ms
python    5000 rows            median      31.0 ms
  output byte-identical: True
guion   200000 rows            median     285.1 ms
python  200000 rows            median     335.1 ms
  output byte-identical: True
hello world: 5.5 ms against baseline 6.1 ms (-9.8%)
JSONL summary, 200000 rows, Guion: 285.1 ms against baseline 420.6 ms (-32.2%)
JSONL summary, 5000 rows, Guion: 16.3 ms against baseline 23.1 ms (-29.4%)
outside-check passed (output identical, no median over 5% slower than baseline-0.2.0)
```

Its stated allowance for noise is 5% (`NOISE_ALLOWANCE_PERCENT`), which is the one used for every row of `labels-at-run-time-verification.md`.

## scripts/pre-merge-check.sh speed

The core benchmarks, `evaluation/completion/performance/session.py baseline` (CPython 3.14.7). Medians, in milliseconds.

| Workload | Guion, from source | Guion, compiled ahead | Guion, already loaded | Python |
|---|---|---|---|---|
| jsonl-summary-data | 73.1 | 71.3 | 62.6 | 103.0 |
| jsonl-summary-data-200000 | 558.1 | 555.6 |  | 678.0 |
| mandelbrot-image | 12.0 | 10.7 | 4.0 | 28.6 |
| nbody-numeric | 29.0 | 28.7 | 17.4 | 176.0 |
| parallel-cpu-20000 | 8.4 | 7.0 | 1.6 | 42.4 |
| parallel-cpu-200000 | 8.6 | 7.7 | 2.2 | 68.4 |
| richards-scheduler | 51.1 | 49.5 | 42.1 | 53.9 |
| text-processing | 43.4 | 42.4 | 33.3 | 41.5 |

## Interpreter and machine code, already loaded

`cargo run --release --example labels_speed -p guion-runtime -- MODE 15`. `labelled` is `evaluation/development/labels/records_work.gu`: it parses JSON into labelled records, maps them, builds text and writes a file. `unlabelled` is the same program with its labels taken out. Milliseconds.

| Program | Interpreter, fastest | Interpreter, median | Machine code, fastest | Machine code, median |
|---|---|---|---|---|
| richards | 46.1 | 46.4 | 44.6 | 44.8 |
| nbody | 255.0 | 255.3 | 14.6 | 14.6 |
| mandelbrot | 15.0 | 15.1 | 2.2 | 2.2 |
| text_processing | 29.0 | 29.5 | 34.1 | 34.3 |
| parallel_cpu | 0.8 | 1.3 | 0.2 | 0.2 |
| labelled | 333.5 | 334.1 | 293.5 | 293.8 |
| unlabelled | 334.2 | 335.4 | 293.8 | 294.0 |
