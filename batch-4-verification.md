# Batch 4 verification: frames 0.5.0 (2026-12-18 to 2026-12-19)

Branch `feat/batch-4` from main 7f50a18e, artifact format 115 (from 112; older artifacts still load). One Apple M1 Pro, macOS, Rust 1.97.1. The reference is pandas 3.1.1. Not released: frames 0.5.0 uses runtime functions that Guion 0.13.0 does not have, so it is published with the next Guion release, with its `guion` requirement raised then.

## What was added
- **Kinds and columns:** categories, dates, durations, periods, intervals, decimals, narrow and sparse numbers; timestamps, durations and times of day in seconds, milliseconds, microseconds or nanoseconds.
- **Operations:** arithmetic, text methods, missing data, ranking, statistics, grouping, row index and MultiIndex, merge, join, reshape, apply, `query` and `eval`, time zones, rolling, expanding and exponentially weighted windows, resampling, offsets and holiday calendars.
- **Text files and display:** CSV, fixed-width and JSON with pandas' options, chunked reads, `frame_show` laid out as pandas prints, HTML, LaTeX, Markdown and Styler.
- **Documents and databases:** Excel (`.xlsx`, `.xls`, `.xlsb`), OpenDocument, XML, HTML tables, SQL through SQLite, the clipboard, Parquet options, filters and datasets.
- **Binary files:** Arrow IPC and Feather, Stata and SPSS `.zsav`/`.sav`, SAS `.sas7bdat` and transport files. `.xls`, `.xlsb`, SAS and SPSS are read only, as in pandas.
- **Runtime:** `guion test` loads a program once and runs tests in parallel; native kernels for arrays, text cells, HTML, JSON and binary tables.

## Runtime faults found and fixed
- `parallel_map` workers could each use a whole allocation allowance (eight workers held 450 MB under a 100 MB limit). Pure items now take a share, and items that can reach an outside effect draw on one counted pool (`crates/cli/tests/allocation_workers.rs`).
- Arrays of 16 MiB or more were copied on every write after a reclamation (`crates/runtime/tests/big_array_writes.rs`).
- Decompression and allocator size classes could pass the allocation limit (`crates/runtime/tests/decompress_allocation.rs`, `crates/cli/tests/test_run_limit.rs`).
- Parquet wrote nanosecond timestamps labelled as microseconds and dropped nanoseconds on reading (`packages/frames/tests_parquet_units.gu`, `tests_units.gu`).

Independent reviews of the readers of untrusted files found 118 problems in all (68 in the text and document readers, 50 in the binary readers and the runtime). All are fixed but one: freed memory is kept by size class, as before this branch (known issue 66).

## Speed against pandas (time of Guion / time of pandas; below 1 is faster)
| Lane | Ratio |
|---|---|
| group by, pivot_table | 0.9 to 1.0 |
| merge, 1,000,000 by 100,000 rows | 2.1 inner, 3.0 left |
| rolling windows | 0.6 to 2.0 |
| resample | 2.0 to 2.6 |
| `text_replace` | 3.8 |
| xlsx read / write | 2.6 / 0.26 |
| SQL read / write | 0.27 / 0.43 |
| XML / HTML read | 1.9 / 1.5 |
| Parquet read with a filter | 2.6 |
| `.xls` / `.xlsb` read | 0.80 / 0.41 |
| SAS read, uncompressed / compressed | 1.8 / 0.69 to 0.86 |
| Stata read / write | 0.40 / 0.47 to 0.52 |
| SPSS read, plain / compressed | 0.11 / 1.5 to 1.6 |
| Arrow and Feather read / write | 4.9 to 9.8 / 3.2 to 3.6 |

The Arrow and Feather reads are the slowest lane: `frames` copies each column into its own arrays and checks it, where pyarrow points at the file's bytes. Methods and full tables: [packages/frames/README.md](packages/frames/README.md).

## Limits
- HDF5 and ORC files are not read or written.
- A NaN in a float column of a file reads as missing, and an infinity is an error naming the column and the row (Stata follows pandas).
- When effectful `parallel_map` items together run out of the allocation allowance, which item is refused can vary between runs (known issue 51). `crates/runtime/tests/parallel_limits.rs` therefore checks, near that limit, only that no item writes twice.

## Checks on the final tree
`cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings`, `cargo test --workspace` (3,065 passed, 0 failed, 15 ignored), `cargo test -p guion-runtime --no-default-features` (657 passed, 0 failed), the wasm build, `scripts/verify-vm-size.sh check` (86 cases answer byte for byte), `xtask closeout --check-schema`, `agent-reference --check`, `artifact-format-audit`, `browser-docs --check`, `validate_switch_conditions.py`, `test_current_docs`, `test_text_scaling.py`, `check_allherehtml.py`, site `npm test` (150 passed), frames `guion test` (7,981 passed in 38 files, also from a fresh `git archive` copy). All on macOS; the Linux run is CI's, on main.

Language speed baseline (`performance/session.py baseline`) against the run of 2026-12-17 (Batch 2): most lanes take 1 to 4 percent longer, none more than 6 percent, and the SQLite and TOML application takes 11 percent less. Python's own times in the two runs are within 3 percent.
