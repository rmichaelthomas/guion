# frames against pandas

Benchmarks of the `frames` package against pandas on a seeded 1,000,000-row CSV (`python3 generate.py`).

- `run.py` (`results.json`): whole programs end to end, with start-up and compilation: read, filter, group, join and sort.
- `read_compute.py` (`results_read_compute.json`, `results_remeasure.json`): the CSV read with start-up taken out.
- `bench_map.py` (`results_map.json`): `column_map_f64` with a function value and `frame_apply_f64`.
- `bench_breadth.py` (`results_breadth.json`): the heavier operations added later, below.
- `bench_parquet.py` (`results_parquet.json`): Parquet read and write and the compression codecs, below.
- `generate_parquet.py` and `verify_parquet.py`: the Parquet fixtures (`packages/frames/fixtures/parquet`) and the cross-check of Guion's reader and writer against pyarrow, pandas and DuckDB.

## Breadth operations

Machine: Apple M1 Pro, macOS 27.0.1 (arm64). Guion `guion 0.10.0 (artifact format 94)`, built from this tree with `cargo build --release`; pandas 3.1.1 with NumPy 2.5.4 (no PyArrow, so pandas' default `str` dtype is its Python-backed one).

Run with `python3 bench_breadth.py [path-to-pandas-python]` after `python3 generate.py`. Each lane of `programs_breadth/breadth.gu` and `programs_breadth/breadth_pd.py` times one call inside the process, after one warm-up call, on data already read: the median of 7 calls (3 for `column_parse_timestamp`, which is slow). The two programs run three times each, one after the other, and the table holds the median of the three medians; the three runs agree within 1 to 5 percent (`results_breadth.json` has every run). Each lane prints a checksum, and a Guion checksum must match pandas' to a relative 1e-6 or the run stops (sums of floats add in a different order). Every row `frame_write_jsonl` writes must parse to the same object, with the keys in the same order, as the row pandas' `to_json(orient="records", lines=True)` writes; 125 of the 1,000,000 lines differ as text, because Guion writes a float under 1e-4 in exponent form (`6.1e-05`) where pandas writes `0.000061`. The pandas lanes use the idiomatic call for each operation (`groupby(...).std()`, `merge(how="right")`, `drop_duplicates(subset=...)`, `pivot`, `melt`, `cumsum`, `rolling(10).mean()`, `value_counts`, `describe`, `str.contains(regex=False)`, `str.lower`, `to_datetime(format=...)`, `dt.year`, `dt.day_of_week`, `to_json`).

| Operation | Notes | Guion ms | pandas ms | Guion / pandas |
|---|---|---:|---:|---:|
| `frame_group` `x:std` | 1,000 groups, sample std | 12 | 17.5 | 0.69 |
| `frame_group` `x:var` | 1,000 groups | 12 | 17.5 | 0.69 |
| `frame_group` `x:median` | 1,000 groups | 49 | 26.8 | 1.83 |
| `frame_group` `x:nunique` | 1,000 groups, about 630,000 distinct floats | 77 | 55.7 | 1.38 |
| `frame_join` `"right"` | rows to a 1,000-row lookup on `group` | 49 | 65.0 | 0.75 |
| `frame_join` `"outer"` | same keys; sorted by key | 86 | 65.0 | 1.32 |
| `frame_drop_duplicates` on `group`, `flag` | 2,000 rows kept | 11 | 41.6 | 0.26 |
| `frame_drop_duplicates` on `x` | 628,869 rows kept (missing values equal) | 62 | 21.5 | 2.89 |
| `frame_pivot` | 100,000 index values by 10 columns, 1,000,000 cells | 99 | 32.2 | 3.08 |
| `frame_melt` `x`, `y` by `id` | 2,000,000 rows out | 10 | 14.2 | 0.70 |
| `column_cumsum` of `y` |  | 3 | 5.3 | 0.57 |
| `column_rolling_mean` of `y`, window 10 |  | 8 | 7.9 | 1.02 |
| `column_value_counts` of `group` | 1,000 distinct values | 4 | 47.5 | 0.08 |
| `frame_describe` | `id`, `x`, `y`; the `flag` column is not numeric | 145 | 47.8 | 3.03 |
| `column_contains` `"G5"` | 1,000 distinct values | 1 | 56.9 | 0.02 |
| `column_lower` | 1,000 distinct values | 8 | 79.7 | 0.10 |
| `column_parse_timestamp`, `%Y-%m-%d %H:%M:%S` | 1,000,000 distinct values, 3 calls | 3,333 | 98.6 | 33.8 |
| `column_year` | timestamp column | 13 | 4.6 | 2.86 |
| `column_weekday` | timestamp column | 3 | 10.3 | 0.29 |
| `frame_write_jsonl` | 5 columns, 68 MB file | 3,773 | 654.5 | 5.8 |

Reading the table:

- Guion's clock here is whole milliseconds (`unix_time_ms`), so a lane of 1 to 3 ms (`column_contains`, `column_cumsum`, `column_weekday`) is good to about one millisecond, not better.
- The text lanes (`column_contains`, `column_lower`, `column_value_counts`) work once per distinct value in the column's dictionary, and this data has 1,000 distinct values; pandas works on every row. A column of mostly distinct text would not show a gap this size.
- `column_parse_timestamp` and `frame_write_jsonl` are still the slowest lanes, 33.8 and 5.8 times pandas, down from 104 and 7.3. Where the time goes, from `guion inspect --speed` and small timing programs (`loop_safepoints/results.json`): `column_parse_timestamp` calls `parse_timestamp_with` of `std:time` once per distinct text. That function runs in machine code since loops that build text got safepoints, and a call of it costs 3.1 microseconds (200,000 calls in a loop; CPython's `datetime.strptime` costs 3.0 on the same values), where it cost 10.2 on the interpreter, so a million distinct values take 3.3 s. What is left of a call is the bridge into the runtime for each text operation (`text_chars`, `text_slice`, `text_find`, equality, concatenation: about a hundred a call); the hot ones are answered by a small dispatcher now, and the rest would need those operations as machine code in place of calls. `frame_write_jsonl` builds the cells of each 20,000-row chunk with `json_cells` and the lines with `jsonl_lines`, both in machine code now (`float_cell`, `column_cell_text`, `column_timestamp_texts` and `timestamp_style` too); only the loop that opens the writer and writes each chunk stays on the interpreter, on purpose: machine code that gave up half way would have the interpreter run the function again and write the file twice. The cost is now about 0.75 microseconds a cell, most of it the per-cell conversion and `list_push` calls into the runtime.
- `frame_write_jsonl` writes the 68 MB file with the default limits. It writes through `fs_open_writer`, `fs_write` and `fs_close_writer` of `std:fs` (artifact format 94) 20,000 rows at a time, so no text of the file is built and `max_text_bytes` and `max_file_bytes` (16 MiB each) need no raising; `programs_breadth/guion.toml` still raises `allocation_limit_bytes` and `instruction_limit` for the other lanes, which hold several 1,000,000-row frames. Before, the file was built as one text and written with `write_text`, which failed with `R_ALLOCATION_LIMIT` and then `R_FILE_LIMIT` until both limits were raised to 1,000,000,000. Every lane in `results_breadth.json` is from one full run of `bench_breadth.py`, and the check that every row equals pandas' row ran on the file.
- `frame_pivot`, `frame_describe`, `frame_drop_duplicates` on a column of mostly distinct floats, and `column_year` are 2.9 to 3.1 times pandas; `frame_group` `median` and `nunique` and `frame_join` `"outer"` are 1.3 to 1.8 times, and `column_rolling_mean` is level with it. Nothing else but the two lanes above is more than 3.1 times slower. The group `std` and `var`, the right join, the duplicate drop on two keys, `frame_melt`, `column_cumsum`, the text lanes and `column_weekday` are faster than pandas.

The Guion lanes call the package as it is (`pkg:frames`, copied into `programs_breadth/.guion` by `guion add`); the programs read `programs_breadth/data`, a copy of `programs/data` that `bench_breadth.py` makes.

## Parquet

Machine: Apple M1 Pro, macOS 27.0.1 (arm64), shared with other work while this ran (load average about 2.3 for the table below). Guion `guion 0.11.0 (artifact format 97)`, built with `cargo build --release`; pandas 3.1.1, NumPy 2.5.4, PyArrow 26.0.1, DuckDB 2.0.1 (`pip install -r requirements.txt`).

Run `python3 generate.py` and then `python3 bench_parquet.py [path-to-pandas-python]`. `rows.csv` is converted to `programs_parquet/data/rows.parquet` with pyarrow (Snappy). Each lane times one call inside the process after one warm-up call: the median of 7 calls, the whole program run three times, the table holding the median of the three medians (the three agree within 4 percent; `results_parquet.json` has every run). Each lane prints a checksum (rows, the sum and count of `x`, the sum of `id`) and a Guion checksum must match pandas' to a relative 1e-9 or the run stops. The pandas lanes are `pandas.read_parquet(..., engine="pyarrow")`, `pandas.read_csv` and `DataFrame.to_parquet(..., engine="pyarrow")` (Snappy).

| Operation | Guion ms | pandas ms | Guion / pandas |
|---|---:|---:|---:|
| `frame_read_parquet` (1,000,000 rows, 5 columns, Snappy) | 22 | 14 | 1.57 |
| `frame_read_csv` (the same data) | 30 | 16 | 1.88 |
| `frame_write_parquet` (Snappy; 20.9 MB against pandas' 22.1 MB) | 90 | 79 | 1.14 |
| `frame_read_parquet` (the same file with zstd pages, level 3) | 29 | 16 | 1.81 |
| `frame_write_parquet_with(..., "zstd")` (level 3; 15.4 MB against pandas' 16.2 MB) | 161 | 149 | 1.08 |

`frame_read_parquet` takes 0.73 of `frame_read_csv` on the same data. The reader decompresses the pages of a column chunk on up to `[runtime] max_parallelism` threads (at most 8, a few pages at a time, charged to the allocation budget; the values are decoded on one thread); pyarrow decodes the columns on several threads. Before that, the zstd file read in 53 ms against pandas' 17 (3.1 times), because zstd decoding was a third of the single-threaded read.

Codecs on the 35.8 MB `rows.csv` (`programs_parquet/codecs.gu`, and `programs_parquet/codecs_pd.py` for the libraries pyarrow wraps), best of 3 calls:

| Codec | Guion bytes | Guion compress ms | Guion decompress ms | Library bytes | Library compress ms | Library decompress ms |
|---|---:|---:|---:|---:|---:|---:|
| gzip | 13,794,545 | 1,296 | 117 | 13,731,503 | 2,997 | 91 |
| zstd (level 3) | 14,601,849 | 213 | 45 | 14,601,849 | 173 | 31 |
| Snappy | 22,848,408 | 122 | 37 | 22,287,240 | 73 | 19 |
| LZ4 | 22,165,966 | 93 | 11 | 23,042,444 | 63 | 7 |

Snappy and LZ4 are within 2 times of the libraries on both sides (Snappy 1.7 times to compress and 1.8 to decode, LZ4 1.5 and 1.6) and LZ4 makes the smaller file. The zstd lane is Guion's own zstd at level 3: its frame is byte for byte the one libzstd 1.5.7 makes at level 3 (14,601,849 bytes; `bench_zstd.py` in `../compress` compares every level), in 1.23 times libzstd's time to compress and 1.45 to decode (single-threaded on both sides; the pyarrow row above decodes the columns on several threads). The Parquet reader also reads Brotli pages now (`brotli.parquet` of `verify_parquet.py`).

## Round 2 operations

The functions added to `frames` in Batch 4 (stage 2, part A), on the same seeded 1,000,000-row CSV, same machine and pandas as above. `programs_round2/round2.gu` and `round2_pd.py` time one call in process after one warm-up (median of 7 calls, 3 for the slow regex and text lanes); `LANE=name` times one lane. Every checksum matches pandas to a relative 1e-9 or better (sums of floats add in a different order). `holes` is `y` with every fifth row missing; `stamps` is a `timestamp` column of 1,000,000 distinct values and `stamp_text` its text (1,000,000 distinct strings: the worst case for a text column, since Guion keeps text as a dictionary).

| Lane | Guion ms | pandas ms | Guion / pandas | Where it is more than 3x |
|---|---:|---:|---:|---|
| `add` | 4 | 1.5 | 2.63 |  |
| `floordiv` | 7 | 16.5 | 0.42 |  |
| `abs` | 2 | 1.2 | 1.66 |  |
| `round` | 12 | 1.6 | 7.56 | **>3x** under 25 ms either way: array-call overhead, no named kernel |
| `ffill` | 26 | 2.2 | 11.88 | **>3x** R-06 `array_ffill_index` |
| `fillna` | 4 | 1.8 | 2.19 |  |
| `interpolate` | 589 | 22.4 | 26.32 | **>3x** R-06 `array_ffill_index` (and a back-fill twin) would turn the per-row bracket search into array ops |
| `rank` | 926 | 133.1 | 6.96 | **>3x** R-06 `array_rank` |
| `sort` | 49 | 93.4 | 0.52 |  |
| `argsort` | 47 | 108.8 | 0.43 |  |
| `shift` | 8 | 1.5 | 5.36 | **>3x** under 25 ms either way: array-call overhead, no named kernel |
| `diff` | 11 | 2.5 | 4.47 | **>3x** under 25 ms either way: array-call overhead, no named kernel |
| `cummax` | 286 | 5.4 | 52.82 | **>3x** R-06 would need an `array_cummax` kernel (none exists; `array_cumsum` is the only running kernel) |
| `quantile` | 51 | 14.8 | 3.45 | **>3x** under 25 ms either way: array-call overhead, no named kernel |
| `mode` | 17 | 10.4 | 1.63 |  |
| `nunique` | 35 | 26.6 | 1.32 |  |
| `duplicated` | 41 | 21.5 | 1.91 |  |
| `corr_pearson` | 6 | 4.6 | 1.31 |  |
| `skew` | 5 | 0.7 | 6.73 | **>3x** under 25 ms either way: array-call overhead, no named kernel |
| `between` | 12 | 1.1 | 11.30 | **>3x** under 25 ms either way: array-call overhead, no named kernel |
| `hash` | 1976 | 4.9 | 404.57 | **>3x** per-row 64-bit mixing in interpreted code (arrays do not wrap on overflow); no R-06 kernel named for it |
| `text_len` | 1142 | 5 | 227.16 | **>3x** 1,000,000 distinct strings: the dictionary is built row by row (the 1,000-distinct case is 0.02 to 0.1 of pandas) |
| `text_replace` | 2115 | 35.9 | 58.88 | **>3x** same, 1,000,000 distinct strings |
| `text_slice` | 2461 | 13.6 | 181.06 | **>3x** same, 1,000,000 distinct strings |
| `text_contains_regex` | 734 | 50.7 | 14.48 | **>3x** same, 1,000,000 distinct strings, regex per string |
| `month` | 14 | 4.4 | 3.15 | **>3x** under 25 ms either way: array-call overhead, no named kernel |
| `day_of_week` | 3 | 10.6 | 0.28 |  |
| `strftime` | 2591 | 630.1 | 4.11 | **>3x** one format per distinct day and second of day, then a concatenation a row |
| `floor_day` | 4 | 2.9 | 1.39 |  |
| `frame_binary` | 22 | 2.3 | 9.72 | **>3x** under 25 ms either way: array-call overhead, no named kernel |
| `row_sum` | 8 | 3.1 | 2.57 |  |
| `value_counts_normalize` | 16 | 10.9 | 1.47 |  |
| `describe_all` | 199 | 64.1 | 3.10 | **>3x** median and nunique of every column; R-06 `array_group_median`/`array_group_nunique` are the group forms |
| `rolling_mean` | 9 | 8.3 | 1.09 |  |
| `corr_spearman` | 1832 | 256.6 | 7.14 | **>3x** R-06 `array_rank` (two ranks dominate) |
