# frames against pandas

Benchmarks of the `frames` package against pandas on a seeded 1,000,000-row CSV (`python3 generate.py`).

- `run.py` (`results.json`): whole programs end to end, with start-up and compilation: read, filter, group, join and sort.
- `read_compute.py` (`results_read_compute.json`, `results_remeasure.json`): the CSV read with start-up taken out.
- `bench_map.py` (`results_map.json`): `column_map_f64` with a function value and `frame_apply_f64`.
- `bench_breadth.py` (`results_breadth.json`): the heavier operations added later, below.

## Breadth operations

Machine: Apple M1 Pro, macOS 27.0.1 (arm64). Guion `guion 0.10.0 (artifact format 93)`, built from this tree with `cargo build --release`; pandas 3.1.1 with NumPy 2.5.4 (no PyArrow, so pandas' default `str` dtype is its Python-backed one).

Run with `python3 bench_breadth.py [path-to-pandas-python]` after `python3 generate.py`. Each lane of `programs_breadth/breadth.gu` and `programs_breadth/breadth_pd.py` times one call inside the process, after one warm-up call, on data already read: the median of 7 calls (3 for `column_parse_timestamp`, which is slow). The two programs run three times each, one after the other, and the table holds the median of the three medians; the three runs agree within 1 to 5 percent (`results_breadth.json` has every run). Each lane prints a checksum, and a Guion checksum must match pandas' to a relative 1e-6 or the run stops (sums of floats add in a different order). Every row `frame_write_jsonl` writes must parse to the same object, with the keys in the same order, as the row pandas' `to_json(orient="records", lines=True)` writes; 125 of the 1,000,000 lines differ as text, because Guion writes a float under 1e-4 in exponent form (`6.1e-05`) where pandas writes `0.000061`. The pandas lanes use the idiomatic call for each operation (`groupby(...).std()`, `merge(how="right")`, `drop_duplicates(subset=...)`, `pivot`, `melt`, `cumsum`, `rolling(10).mean()`, `value_counts`, `describe`, `str.contains(regex=False)`, `str.lower`, `to_datetime(format=...)`, `dt.year`, `dt.day_of_week`, `to_json`).

| Operation | Notes | Guion ms | pandas ms | Guion / pandas |
|---|---|---:|---:|---:|
| `frame_group` `x:std` | 1,000 groups, sample std | 12 | 17.5 | 0.68 |
| `frame_group` `x:var` | 1,000 groups | 12 | 17.5 | 0.69 |
| `frame_group` `x:median` | 1,000 groups | 49 | 26.9 | 1.82 |
| `frame_group` `x:nunique` | 1,000 groups, about 630,000 distinct floats | 78 | 55.1 | 1.42 |
| `frame_join` `"right"` | rows to a 1,000-row lookup on `group` | 50 | 64.8 | 0.77 |
| `frame_join` `"outer"` | same keys; sorted by key | 87 | 65.0 | 1.34 |
| `frame_drop_duplicates` on `group`, `flag` | 2,000 rows kept | 12 | 41.6 | 0.29 |
| `frame_drop_duplicates` on `x` | 628,869 rows kept (missing values equal) | 62 | 21.5 | 2.89 |
| `frame_pivot` | 100,000 index values by 10 columns, 1,000,000 cells | 97 | 32.2 | 3.01 |
| `frame_melt` `x`, `y` by `id` | 2,000,000 rows out | 10 | 14.2 | 0.70 |
| `column_cumsum` of `y` |  | 2 | 5.3 | 0.38 |
| `column_rolling_mean` of `y`, window 10 |  | 9 | 7.8 | 1.15 |
| `column_value_counts` of `group` | 1,000 distinct values | 4 | 47.6 | 0.08 |
| `frame_describe` | `id`, `x`, `y`; the `flag` column is not numeric | 145 | 47.8 | 3.03 |
| `column_contains` `"G5"` | 1,000 distinct values | 1 | 56.9 | 0.02 |
| `column_lower` | 1,000 distinct values | 8 | 79.5 | 0.10 |
| `column_parse_timestamp`, `%Y-%m-%d %H:%M:%S` | 1,000,000 distinct values, 3 calls | 10,247 | 98.5 | 104 |
| `column_year` | timestamp column | 13 | 4.6 | 2.85 |
| `column_weekday` | timestamp column | 3 | 10.3 | 0.29 |
| `frame_write_jsonl` | 5 columns, 68 MB file | 4,972 | 676.9 | 7.3 |

Reading the table:

- Guion's clock here is whole milliseconds (`unix_time_ms`), so a lane of 1 to 3 ms (`column_contains`, `column_cumsum`, `column_weekday`) is good to about one millisecond, not better.
- The text lanes (`column_contains`, `column_lower`, `column_value_counts`) work once per distinct value in the column's dictionary, and this data has 1,000 distinct values; pandas works on every row. A column of mostly distinct text would not show a gap this size.
- `column_parse_timestamp` and `frame_write_jsonl` are far slower than pandas, 104 and 7.3 times. Both are written in Guion and run on the interpreter. Where the time goes, from `guion inspect --speed` and a small timing program: `column_parse_timestamp` calls `parse_timestamp_with` of `std:time` once per distinct text, and one call costs 10.2 microseconds (200,000 calls in a loop); the three `list_push` calls and the dictionary loop around it cost 0.05 microseconds per entry, so the whole of the 10.2 seconds is the parse function, which `guion inspect --speed` reports on the interpreter (`native_loop_value_arena_retention`: it builds text in a loop). `frame_write_jsonl` builds the text of each cell and each row in Guion `while` loops that push one piece of text per cell, so its cost grows with the cell count; before it wrote through `fs_open_writer` those loops took 10.25 s for the five columns (2.1 to 3.1 s per column), measured with the whole file built as one text, and the 5.0 s of the table is the same loops over 20,000 rows at a time plus the file write. The per-column split was not measured again. Neither is fixed here.
- `frame_write_jsonl` writes the 68 MB file with the default limits. It writes through `fs_open_writer`, `fs_write` and `fs_close_writer` of `std:fs` (artifact format 94) 20,000 rows at a time, so no text of the file is built and `max_text_bytes` and `max_file_bytes` (16 MiB each) need no raising; `programs_breadth/guion.toml` still raises `allocation_limit_bytes` and `instruction_limit` for the other lanes, which hold several 1,000,000-row frames. Before, the file was built as one text and written with `write_text`, which failed with `R_ALLOCATION_LIMIT` and then `R_FILE_LIMIT` until both limits were raised to 1,000,000,000. The lane alone was measured again with `LANE=write_jsonl python3 bench_breadth.py` (the other lanes in `results_breadth.json` are from the earlier run, and the file records the build of the remeasured lane under `remeasured`); the check that every row equals pandas' row ran on the new file.

After loop safepoints for functions that have callers (`loop_safepoints/results.json`), `parse_timestamp_with` has machine code: 200,000 calls cost 5.07 microseconds each instead of 10.12 (CPython's `datetime.strptime` costs 3.00 on the same values), and `column_parse_timestamp` over 100,000 distinct texts takes 0.64 s instead of 1.29 s, so the 104 times pandas becomes about 52. What is left of the call is the bridge into the runtime for each text operation, not the safepoints. `json_cells` and `frame_write_jsonl` are still on the interpreter, for other reasons now: `json_cells` calls `column_cell_text` and `column_timestamp_texts`, which need a Float64 `int_to_text` and array filters in machine code, and `frame_write_jsonl` needs `write_text`, nested lists of text and `StdError` results.
- `frame_pivot`, `frame_describe`, `frame_drop_duplicates` on a column of mostly distinct floats, and `column_year` are 2.9 to 3.0 times pandas; `frame_group` `median` and `nunique`, `frame_join` `"outer"` and `column_rolling_mean` are 1.2 to 1.8 times. Nothing else is more than 3.1 times slower. The group `std` and `var`, the right join, the duplicate drop on two keys, `frame_melt`, `column_cumsum`, the text lanes and `column_weekday` are faster than pandas.

The Guion lanes call the package as it is (`pkg:frames`, copied into `programs_breadth/.guion` by `guion add`); the programs read `programs_breadth/data`, a copy of `programs/data` that `bench_breadth.py` makes.
