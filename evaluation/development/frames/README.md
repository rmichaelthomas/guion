# frames against pandas

Benchmarks of the `frames` package against pandas on a seeded 1,000,000-row CSV (`python3 generate.py`).

- `run.py` (`results.json`): whole programs end to end, with start-up and compilation: read, filter, group, join and sort.
- `read_compute.py` (`results_read_compute.json`, `results_remeasure.json`): the CSV read with start-up taken out.
- `bench_map.py` (`results_map.json`): `column_map_f64` with a function value and `frame_apply_f64`.
- `bench_breadth.py` (`results_breadth.json`): the heavier operations added later, below.
- `bench_parquet.py` (`results_parquet.json`): Parquet read and write and the compression codecs, below.
- `generate_parquet.py` and `verify_parquet.py`: the Parquet fixtures (`packages/frames/fixtures/parquet`) and the cross-check of Guion's reader and writer against pyarrow, pandas and DuckDB.

## Breadth operations

The table was measured 2026-12-25 at commit 90b9a51d, Apple M1 Pro with other work running (load average 4 to 7), macOS 27.0.1 (arm64), with `guion 0.16.0 (artifact format 118)` built with `cargo build --release`; pandas 3.1.1 with NumPy 2.5.4 (no PyArrow, so pandas' default `str` dtype is its Python-backed one).

Run with `python3 bench_breadth.py [path-to-pandas-python]` after `python3 generate.py`. Each lane of `programs_breadth/breadth.gu` and `programs_breadth/breadth_pd.py` times one call inside the process, after one warm-up call, on data already read: the median of 7 calls (3 for `column_parse_timestamp`). The two programs run three times each, one after the other, and the table holds the median of the three medians; the three runs agree within 1 to 5 percent (`results_breadth.json` has every run). Each lane prints a checksum, and a Guion checksum must match pandas' to a relative 1e-6 or the run stops (sums of floats add in a different order). Every row `frame_write_jsonl` writes must parse to the same object, with the keys in the same order, as the row pandas' `to_json(orient="records", lines=True)` writes; 125 of the 1,000,000 lines differ as text, because Guion writes a float under 1e-4 in exponent form (`6.1e-05`) where pandas writes `0.000061`. The pandas lanes use the idiomatic call for each operation (`groupby(...).std()`, `merge(how="right")`, `drop_duplicates(subset=...)`, `pivot`, `melt`, `cumsum`, `rolling(10).mean()`, `value_counts`, `describe`, `str.contains(regex=False)`, `str.lower`, `to_datetime(format=...)`, `dt.year`, `dt.day_of_week`, `to_json`).

| Operation | Notes | Guion ms | pandas ms | Guion / pandas |
|---|---|---:|---:|---:|
| `frame_group` `x:std` | 1,000 groups, sample std | 11 | 15.4 | 0.71 |
| `frame_group` `x:var` | 1,000 groups | 11 | 15.4 | 0.72 |
| `frame_group` `x:median` | 1,000 groups | 12 | 25.2 | 0.48 |
| `frame_group` `x:nunique` | 1,000 groups, about 630,000 distinct floats | 53 | 57.5 | 0.92 |
| `frame_join` `"right"` | rows to a 1,000-row lookup on `group` | 33 | 70.3 | 0.47 |
| `frame_join` `"outer"` | same keys; sorted by key | 62 | 71.6 | 0.87 |
| `frame_drop_duplicates` on `group`, `flag` | 2,000 rows kept | 19 | 20.8 | 0.91 |
| `frame_drop_duplicates` on `x` | 628,869 rows kept (missing values equal) | 24 | 25.3 | 0.95 |
| `frame_pivot` | 100,000 index values by 10 columns, 1,000,000 cells | 14 | 34.8 | 0.40 |
| `frame_melt` `x`, `y` by `id` | 2,000,000 rows out | 7 | 11.3 | 0.62 |
| `column_cumsum` of `y` |  | 2 | 5.6 | 0.36 |
| `column_rolling_mean` of `y`, window 10 |  | 8 | 8.2 | 0.97 |
| `column_value_counts` of `group` | 1,000 distinct values | 7 | 10.7 | 0.65 |
| `frame_describe` | `id`, `x`, `y`; the `flag` column is not numeric | 18 | 51.1 | 0.35 |
| `column_contains` `"G5"` | 1,000 distinct values | 0 | 8.5 | 0.00 |
| `column_lower` | 1,000 distinct values | 7 | 12.6 | 0.56 |
| `column_parse_timestamp`, `%Y-%m-%d %H:%M:%S` | 1,000,000 distinct values, 3 calls | 15 | 141.8 | 0.11 |
| `column_year` | timestamp column | 3 | 4.8 | 0.63 |
| `column_weekday` | timestamp column | 3 | 10.8 | 0.28 |
| `frame_write_jsonl` | 5 columns, 68 MB file | 353 | 699.8 | 0.50 |

Reading the table:

- Guion's clock here is whole milliseconds (`unix_time_ms`), so a lane of 1 to 3 ms (`column_contains`, `column_cumsum`, `column_weekday`) is good to about one millisecond, not better.
- The text lanes (`column_contains`, `column_lower`, `column_value_counts`) work once per distinct value in the column's dictionary, and this data has 1,000 distinct values; pandas works on every row. A column of mostly distinct text would not show a gap this size.
- No lane of this table is above 1.1 times pandas' time. `frame_write_jsonl` writes through `fs_open_writer` of `std:fs` in bounded pieces by the same native path as `frame_to_json_text`, so `max_text_bytes` and `max_file_bytes` need no raising.

The Guion lanes call the package as it is (`pkg:frames`, copied into `programs_breadth/.guion` by `guion add`); the programs read `programs_breadth/data`, a copy of `programs/data` that `bench_breadth.py` makes.

## Parquet

The tables were measured 2026-12-25 at commit e58fbed6, Apple M1 Pro with other work running (load average 5 to 9). Above 1.0: the CSV read is tokenizing and converting the fields; the zstd read is zstd decoding (about 1.6 times libzstd's time); the writes are compression and encoding (zstd compression takes 1.24 times libzstd's time). Guion `guion 0.16.0 (artifact format 118)`, built with `cargo build --release`; pandas 3.1.1, NumPy 2.5.4, PyArrow 26.0.1, DuckDB 2.0.1 (`pip install -r requirements.txt`).

Run `python3 generate.py` and then `python3 bench_parquet.py [path-to-pandas-python]`. `rows.csv` is converted to `programs_parquet/data/rows.parquet` with pyarrow (Snappy). Each lane times one call inside the process after one warm-up call: the median of 7 calls, the whole program run three times, the table holding the median of the three medians (the three agree within 4 percent; `results_parquet.json` has every run). Each lane prints a checksum (rows, the sum and count of `x`, the sum of `id`) and a Guion checksum must match pandas' to a relative 1e-9 or the run stops. The pandas lanes are `pandas.read_parquet(..., engine="pyarrow")`, `pandas.read_csv` and `DataFrame.to_parquet(..., engine="pyarrow")` (Snappy).

| Operation | Guion ms | pandas ms | Guion / pandas |
|---|---:|---:|---:|
| `frame_read_parquet` (1,000,000 rows, 5 columns, Snappy) | 14 | 15 | 0.93 |
| `frame_read_csv` (the same data) | 23 | 22 | 1.05 |
| `frame_write_parquet` (Snappy; 20.9 MB against pandas' 22.1 MB) | 100 | 86 | 1.16 |
| `frame_read_parquet` (the same file with zstd pages, level 3) | 20 | 16 | 1.25 |
| `frame_write_parquet_with(..., "zstd")` (level 3; 15.4 MB against pandas' 16.2 MB) | 171 | 159 | 1.08 |

`frame_read_parquet` takes 0.61 of `frame_read_csv` on the same data. The flat columns of a file of 65,536 rows or more are decoded one to a thread, on up to `[runtime] max_parallelism` threads, over positioned reads of one open file; the calling thread makes every charge to the allocation budget. A file of one column, a smaller one, an encrypted or nested column, or bytes already in memory decode on one thread, with the pages decompressed ahead as before.

Codecs on the 35.8 MB `rows.csv` (`programs_parquet/codecs.gu`, and `programs_parquet/codecs_pd.py` for the libraries pyarrow wraps), best of 3 calls (the same run as the table above):

| Codec | Guion bytes | Guion compress ms | Guion decompress ms | Library bytes | Library compress ms | Library decompress ms |
|---|---:|---:|---:|---:|---:|---:|
| gzip | 13,748,741 | 1,560 | 66 | 13,731,503 | 3,096 | 95 |
| zstd (level 3) | 14,601,849 | 224 | 51 | 14,601,849 | 180 | 32 |
| Snappy | 22,848,408 | 129 | 39 | 22,287,240 | 77 | 20 |
| LZ4 | 22,165,966 | 97 | 12 | 23,042,444 | 65 | 8 |

Snappy and LZ4 are within 2 times of the libraries on both sides (Snappy 1.7 times to compress and 1.95 to decode, LZ4 1.5 and 1.5) and LZ4 makes the smaller file. The zstd lane is Guion's own zstd at level 3: its frame is byte for byte the one libzstd 1.5.7 makes at level 3 (14,601,849 bytes; `bench_zstd.py` in `../compress` compares every level), in 1.24 times libzstd's time to compress and 1.6 to decode (single-threaded on both sides; the pyarrow row above decodes the columns on several threads). The Parquet reader also reads Brotli pages now (`brotli.parquet` of `verify_parquet.py`).

## A column of distinct texts

`python3 bench_text_forms.py [path-to-pandas-python]` times reading, writing, the string methods, sorting, grouping and joining on a million-row frame whose `name` column holds distinct texts, against pandas. Results are in `results_text_forms.json`; the table is in the package README.

## Round 2 operations

Measured 2026-12-25 at commit e58fbed6, Apple M1 Pro with other work running (load average 7 to 9); Guion's clock is whole milliseconds, so read the short lanes as rough. The causes of `round`, `duplicated` and `floor_day` are from sampling each lane in a loop. The `between` lane counts the true rows of the mask, as pandas' `between(...).sum()` does; it no longer builds an all-true mask and combines it.

The functions added to `frames` in Batch 4 (stage 2, part A), after the stage 3 speed kernels (format 114), on the same seeded 1,000,000-row CSV, same machine and pandas as above. `programs_round2/round2.gu` and `round2_pd.py` time one call in process after one warm-up (median of 7 calls, 3 for the slow regex and text lanes); `LANE=name` times one lane. Every checksum matches pandas to a relative 1e-9 or better (sums of floats add in a different order). `holes` is `y` with every fifth row missing; `stamps` is a `timestamp` column of 1,000,000 distinct values and `stamp_text` its text (1,000,000 distinct strings, 19 MB of text, held as offsets and bytes, see `bench_text_forms.py`).

| Lane | Guion ms | pandas ms | Guion / pandas | Why, where it is above 1.0 |
|---|---:|---:|---:|---|
| `add` | 2 | 1.4 | 1.39 | The lane also sums the result: selecting the present values before the pairwise sum is most of it. |
| `floordiv` | 4 | 17.0 | 0.24 |  |
| `abs` | 1 | 1.2 | 0.83 |  |
| `round` | 2 | 1.5 | 1.31 | Two masked selects (the missing rows) around the rounding kernel, which are most of the samples with it, then the lane's sum; NumPy rounds in one pass. |
| `ffill` | 2 | 2.1 | 0.96 |  |
| `fillna` | 1 | 1.9 | 0.54 |  |
| `interpolate` | 17 | 23.1 | 0.73 |  |
| `rank` | 58 | 127.5 | 0.46 |  |
| `sort` | 39 | 92.7 | 0.42 |  |
| `argsort` | 36 | 106.0 | 0.34 |  |
| `shift` | 1 | 1.6 | 0.63 |  |
| `diff` | 2 | 2.5 | 0.81 |  |
| `cummax` | 2 | 5.6 | 0.36 |  |
| `quantile` | 5 | 15.0 | 0.33 |  |
| `mode` | 9 | 10.6 | 0.85 |  |
| `nunique` | 21 | 25.0 | 0.84 |  |
| `duplicated` | 24 | 19.6 | 1.22 | Numbering the values by hash, partitioned across threads, is most of the busy samples; pandas runs one hash table. |
| `corr_pearson` | 4 | 5.1 | 0.79 |  |
| `skew` | 2 | 0.8 | 2.45 | The column is filtered to its present values, then one pass for the mean and the powers of the deviations and one for the extremes; the times are whole milliseconds. |
| `between` | 1 | 1.1 | 0.88 |  |
| `hash` | 5 | 5.2 | 0.97 |  |
| `text_len` | 4 | 5.3 | 0.75 |  |
| `text_replace` | 9 | 36.4 | 0.25 |  |
| `text_slice` | 8 | 13.9 | 0.58 |  |
| `text_contains_regex` | 37 | 52.5 | 0.70 |  |
| `month` | 3 | 4.7 | 0.63 |  |
| `day_of_week` | 3 | 11.2 | 0.27 |  |
| `strftime` | 231 | 636.1 | 0.36 |  |
| `floor_day` | 4 | 2.8 | 1.42 | Several whole-column integer passes make the floor, then the lane takes an exact sum (the largest single cost in the samples); pandas floors in one pass. |
| `frame_binary` | 3 | 2.1 | 1.41 | Whole milliseconds; not profiled. |
| `row_sum` | 3 | 3.0 | 1.00 |  |
| `value_counts_normalize` | 8 | 10.8 | 0.74 |  |
| `describe_all` | 96 | 65.1 | 1.48 | Most of the time is the sort for the quantiles of the numeric columns, then the numbering for the distinct counts. |
| `rolling_mean` | 8 | 8.1 | 0.99 |  |
| `corr_spearman` | 106 | 258.2 | 0.41 |  |
