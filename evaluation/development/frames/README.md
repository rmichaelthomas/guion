# frames against pandas

Benchmarks of the `frames` package against pandas on a seeded 1,000,000-row CSV (`python3 generate.py`).

- `run.py` (`results.json`): whole programs end to end, with start-up and compilation: read, filter, group, join and sort.
- `read_compute.py` (`results_read_compute.json`, `results_remeasure.json`): the CSV read with start-up taken out.
- `bench_map.py` (`results_map.json`): `column_map_f64` with a function value and `frame_apply_f64`.
- `bench_breadth.py` (`results_breadth.json`): the heavier operations added later, below.
- `bench_parquet.py` (`results_parquet.json`): Parquet read and write and the compression codecs, below.
- `generate_parquet.py` and `verify_parquet.py`: the Parquet fixtures (`packages/frames/fixtures/parquet`) and the cross-check of Guion's reader and writer against pyarrow, pandas and DuckDB.

## Breadth operations

The table was measured 2026-12-25 on the sixth round of speed work, Apple M1 Pro with other work running (load average 4 to 7), macOS 27.0.1 (arm64), with `guion 0.16.0 (artifact format 118)` built with `cargo build --release`; pandas 3.1.1 with NumPy 2.5.4 (no PyArrow, so pandas' default `str` dtype is its Python-backed one).

Run with `python3 bench_breadth.py [path-to-pandas-python]` after `python3 generate.py`. Each lane of `programs_breadth/breadth.gu` and `programs_breadth/breadth_pd.py` times one call inside the process, after one warm-up call, on data already read: the median of 7 calls (3 for `column_parse_timestamp`, which is slow). The two programs run three times each, one after the other, and the table holds the median of the three medians; the three runs agree within 1 to 5 percent (`results_breadth.json` has every run). Each lane prints a checksum, and a Guion checksum must match pandas' to a relative 1e-6 or the run stops (sums of floats add in a different order). Every row `frame_write_jsonl` writes must parse to the same object, with the keys in the same order, as the row pandas' `to_json(orient="records", lines=True)` writes; 125 of the 1,000,000 lines differ as text, because Guion writes a float under 1e-4 in exponent form (`6.1e-05`) where pandas writes `0.000061`. The pandas lanes use the idiomatic call for each operation (`groupby(...).std()`, `merge(how="right")`, `drop_duplicates(subset=...)`, `pivot`, `melt`, `cumsum`, `rolling(10).mean()`, `value_counts`, `describe`, `str.contains(regex=False)`, `str.lower`, `to_datetime(format=...)`, `dt.year`, `dt.day_of_week`, `to_json`).

| Operation | Notes | Guion ms | pandas ms | Guion / pandas |
|---|---|---:|---:|---:|
| `frame_group` `x:std` | 1,000 groups, sample std | 11 | 15.4 | 0.72 |
| `frame_group` `x:var` | 1,000 groups | 11 | 15.8 | 0.70 |
| `frame_group` `x:median` | 1,000 groups | 12 | 25.8 | 0.46 |
| `frame_group` `x:nunique` | 1,000 groups, about 630,000 distinct floats | 57 | 57.8 | 0.99 |
| `frame_join` `"right"` | rows to a 1,000-row lookup on `group` | 34 | 64.5 | 0.53 |
| `frame_join` `"outer"` | same keys; sorted by key | 62 | 63.8 | 0.97 |
| `frame_drop_duplicates` on `group`, `flag` | 2,000 rows kept | 20 | 21.2 | 0.94 |
| `frame_drop_duplicates` on `x` | 628,869 rows kept (missing values equal) | 26 | 26.5 | 0.98 |
| `frame_pivot` | 100,000 index values by 10 columns, 1,000,000 cells | 14 | 34.0 | 0.41 |
| `frame_melt` `x`, `y` by `id` | 2,000,000 rows out | 7 | 11.4 | 0.61 |
| `column_cumsum` of `y` |  | 2 | 5.7 | 0.35 |
| `column_rolling_mean` of `y`, window 10 |  | 8 | 8.5 | 0.94 |
| `column_value_counts` of `group` | 1,000 distinct values | 7 | 10.8 | 0.65 |
| `frame_describe` | `id`, `x`, `y`; the `flag` column is not numeric | 18 | 51.0 | 0.35 |
| `column_contains` `"G5"` | 1,000 distinct values | 0 | 8.6 | 0.00 |
| `column_lower` | 1,000 distinct values | 8 | 12.7 | 0.63 |
| `column_parse_timestamp`, `%Y-%m-%d %H:%M:%S` | 1,000,000 distinct values, 3 calls | 57 | 143.2 | 0.40 |
| `column_year` | timestamp column | 3 | 4.8 | 0.63 |
| `column_weekday` | timestamp column | 3 | 10.8 | 0.28 |
| `frame_write_jsonl` | 5 columns, 68 MB file | 340 | 719.0 | 0.47 |

Reading the table:

- Guion's clock here is whole milliseconds (`unix_time_ms`), so a lane of 1 to 3 ms (`column_contains`, `column_cumsum`, `column_weekday`) is good to about one millisecond, not better.
- The text lanes (`column_contains`, `column_lower`, `column_value_counts`) work once per distinct value in the column's dictionary, and this data has 1,000 distinct values; pandas works on every row. A column of mostly distinct text would not show a gap this size.
- No lane of this table is above 1.1 times pandas' time. `frame_write_jsonl` writes through `fs_open_writer` of `std:fs` in bounded pieces by the same native path as `frame_to_json_text`, so `max_text_bytes` and `max_file_bytes` need no raising.

The Guion lanes call the package as it is (`pkg:frames`, copied into `programs_breadth/.guion` by `guion add`); the programs read `programs_breadth/data`, a copy of `programs/data` that `bench_breadth.py` makes.

## Parquet

The table was measured 2026-12-25 at commit b7bdcb00, Apple M1 Pro with other work running (load average 7 to 20). Above 1.0: the CSV read is tokenizing and converting the fields; the zstd read is zstd decoding (about 1.45 times libzstd's time); the zstd write is zstd compression (1.23 times libzstd). The codec table below it is older. Guion `guion 0.16.0 (artifact format 118)`, built with `cargo build --release`; pandas 3.1.1, NumPy 2.5.4, PyArrow 26.0.1, DuckDB 2.0.1 (`pip install -r requirements.txt`).

Run `python3 generate.py` and then `python3 bench_parquet.py [path-to-pandas-python]`. `rows.csv` is converted to `programs_parquet/data/rows.parquet` with pyarrow (Snappy). Each lane times one call inside the process after one warm-up call: the median of 7 calls, the whole program run three times, the table holding the median of the three medians (the three agree within 4 percent; `results_parquet.json` has every run). Each lane prints a checksum (rows, the sum and count of `x`, the sum of `id`) and a Guion checksum must match pandas' to a relative 1e-9 or the run stops. The pandas lanes are `pandas.read_parquet(..., engine="pyarrow")`, `pandas.read_csv` and `DataFrame.to_parquet(..., engine="pyarrow")` (Snappy).

| Operation | Guion ms | pandas ms | Guion / pandas |
|---|---:|---:|---:|
| `frame_read_parquet` (1,000,000 rows, 5 columns, Snappy) | 15 | 15 | 1.00 |
| `frame_read_csv` (the same data) | 23 | 18 | 1.28 |
| `frame_write_parquet` (Snappy; 20.9 MB against pandas' 22.1 MB) | 86 | 93 | 0.92 |
| `frame_read_parquet` (the same file with zstd pages, level 3) | 20 | 16 | 1.25 |
| `frame_write_parquet_with(..., "zstd")` (level 3; 15.4 MB against pandas' 16.2 MB) | 170 | 159 | 1.07 |

`frame_read_parquet` takes 0.59 of `frame_read_csv` on the same data. The flat columns of a file of 65,536 rows or more are decoded one to a thread, on up to `[runtime] max_parallelism` threads, over positioned reads of one open file; the calling thread makes every charge to the allocation budget. A file of one column, a smaller one, an encrypted or nested column, or bytes already in memory decode on one thread, with the pages decompressed ahead as before.

Codecs on the 35.8 MB `rows.csv` (`programs_parquet/codecs.gu`, and `programs_parquet/codecs_pd.py` for the libraries pyarrow wraps), best of 3 calls:

| Codec | Guion bytes | Guion compress ms | Guion decompress ms | Library bytes | Library compress ms | Library decompress ms |
|---|---:|---:|---:|---:|---:|---:|
| gzip | 13,794,545 | 1,296 | 117 | 13,731,503 | 2,997 | 91 |
| zstd (level 3) | 14,601,849 | 213 | 45 | 14,601,849 | 173 | 31 |
| Snappy | 22,848,408 | 122 | 37 | 22,287,240 | 73 | 19 |
| LZ4 | 22,165,966 | 93 | 11 | 23,042,444 | 63 | 7 |

Snappy and LZ4 are within 2 times of the libraries on both sides (Snappy 1.7 times to compress and 1.8 to decode, LZ4 1.5 and 1.6) and LZ4 makes the smaller file. The zstd lane is Guion's own zstd at level 3: its frame is byte for byte the one libzstd 1.5.7 makes at level 3 (14,601,849 bytes; `bench_zstd.py` in `../compress` compares every level), in 1.23 times libzstd's time to compress and 1.45 to decode (single-threaded on both sides; the pyarrow row above decodes the columns on several threads). The Parquet reader also reads Brotli pages now (`brotli.parquet` of `verify_parquet.py`).

## A column of distinct texts

`python3 bench_text_forms.py [path-to-pandas-python]` times reading, writing, the string methods, sorting, grouping and joining on a million-row frame whose `name` column holds distinct texts, against pandas. Results are in `results_text_forms.json`; the table is in the package README.

## Round 2 operations

Measured 2026-12-25 at commit bf9560ff (the seventh round of speed work), Apple M1 Pro with other work running (load average 9 to 19); read the figures as rough. The `between` lane counts the true rows of the mask, as pandas' `between(...).sum()` does; it no longer builds an all-true mask and combines it.

The functions added to `frames` in Batch 4 (stage 2, part A), after the stage 3 speed kernels (format 114), on the same seeded 1,000,000-row CSV, same machine and pandas as above. `programs_round2/round2.gu` and `round2_pd.py` time one call in process after one warm-up (median of 7 calls, 3 for the slow regex and text lanes); `LANE=name` times one lane. Every checksum matches pandas to a relative 1e-9 or better (sums of floats add in a different order). `holes` is `y` with every fifth row missing; `stamps` is a `timestamp` column of 1,000,000 distinct values and `stamp_text` its text (1,000,000 distinct strings, 19 MB of text, over the 16 MiB one value may hold by default, so it is kept as a dictionary; a column that fits is kept as offsets and bytes, see `bench_text_forms.py`).

| Lane | Guion ms | pandas ms | Guion / pandas | Why, where it is above 1.0 |
|---|---:|---:|---:|---|
| `add` | 2 | 1.5 | 1.32 | Timed over 100 calls, 1.84 ms against 1.47. The lane also sums the result: selecting the present values before the pairwise sum is most of it. |
| `floordiv` | 4 | 17.1 | 0.23 |  |
| `abs` | 1 | 1.3 | 0.76 |  |
| `round` | 2 | 1.6 | 1.28 | Timed over 100 calls, 1.85 ms against 1.60; the sum of the result, as for `add`. |
| `ffill` | 2 | 2.1 | 0.94 |  |
| `fillna` | 1 | 1.8 | 0.57 |  |
| `interpolate` | 16 | 23.7 | 0.67 |  |
| `rank` | 70 | 130.8 | 0.54 |  |
| `sort` | 43 | 98.7 | 0.44 |  |
| `argsort` | 40 | 111.8 | 0.36 |  |
| `shift` | 1 | 1.6 | 0.61 |  |
| `diff` | 2 | 2.6 | 0.76 |  |
| `cummax` | 2 | 5.8 | 0.34 |  |
| `quantile` | 5 | 15.6 | 0.32 |  |
| `mode` | 9 | 11.0 | 0.82 |  |
| `nunique` | 23 | 25.2 | 0.91 |  |
| `duplicated` | 26 | 21.3 | 1.22 | Numbering the distinct values, then an array of first positions and a comparison with it; 22.6 ms against 21.4 over 20 calls. |
| `corr_pearson` | 4 | 5.1 | 0.79 |  |
| `skew` | 2 | 0.8 | 2.54 | The column is filtered to its present values, then one pass for the mean and the powers of the deviations and one for the extremes; the times are whole milliseconds. |
| `between` | 1 | 1.1 | 0.87 |  |
| `hash` | 5 | 5.2 | 0.96 |  |
| `text_len` | 5 | 5.3 | 0.94 | `stamp_text` (19 MB) is held as offsets and bytes since the eighth round; measured with the three lanes below at commit 59bcee01. |
| `text_replace` | 9 | 37.5 | 0.24 |  |
| `text_slice` | 8 | 14.3 | 0.56 |  |
| `text_contains_regex` | 39 | 53.5 | 0.73 |  |
| `month` | 3 | 4.7 | 0.63 |  |
| `day_of_week` | 2 | 11.2 | 0.18 |  |
| `strftime` | 314 | 571.0 | 0.55 |  |
| `floor_day` | 4 | 3.0 | 1.33 | Timed over 100 calls, 3.4 ms against 2.9: the floor, then a second pass that divides and sums the check. |
| `frame_binary` | 3 | 5.3 | 0.56 |  |
| `row_sum` | 3 | 3.4 | 0.88 |  |
| `value_counts_normalize` | 9 | 20.4 | 0.44 |  |
| `describe_all` | 97 | 68.1 | 1.42 | Most of the time is the sort for the quantiles of the numeric columns, then the numbering for the distinct counts. |
| `rolling_mean` | 8 | 8.5 | 0.94 |  |
| `corr_spearman` | 115 | 265.5 | 0.43 |  |
