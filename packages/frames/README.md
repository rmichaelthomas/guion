# frames

Data frames for Guion: named columns of equal length, read from CSV or JSONL, filtered, sorted, grouped, joined and written back out. The heavy work runs in Guion's built-in array kernels.

Use it from a project with `guion add frames --path PATH/TO/frames --approve-capabilities` and `import "pkg:frames/src/lib.gu"`. Check the library with `guion check tests.gu` and test it with `guion test tests.gu`.

```
import "pkg:frames/src/lib.gu"

fn main() -> Unit:
    let sales = unwrap(frame_read_csv("sales.csv"))
    let totals = unwrap(frame_group(sales, ["region"], ["amount:sum", "amount:count"]))
    print(frame_show(unwrap(frame_sort(totals, ["amount_sum"], [false])), 20))
```

## Columns

A column has a name and one of four kinds: `i64`, `f64`, `bool` or `text`. Text columns are stored as integer codes into a dictionary of distinct values, so grouping, joining and sorting compare integers. Any value can be missing.

- Build: `column_i64(name, values)`, `column_f64`, `column_bool`, `column_text`; `column_i64_opt(name, List[Option[Int]])` and the `_opt` forms for the other kinds; `column_from_i64(name, Array[i64], valid: Array[bool])` and the other `column_from_` forms (an empty `valid` means nothing is missing). `column_from_codes(name, codes, dictionary, valid)` returns `Result[Column, StdError]`: a present row whose code is outside `0..len(dictionary)` is `E_FRAME_SHAPE`.
- Read: `column_name`, `column_kind`, `column_len`, `column_missing`, `column_count` (present values), `column_valid` (true where present), `column_get_i64/f64/bool/text(column, row) -> Option[...]`, `column_cell_text` (`NA` for missing), and the storage arrays `column_ints`, `column_floats`, `column_flags`, `column_codes`, `column_dictionary`.
- Compute: `column_compare(column, op, value)` (`<`, `<=`, `>`, `>=`, `==`, `!=`; missing rows are false), `column_text_equals(column, text)`, `column_sum`, `column_mean`; reductions skip missing values.
- Arithmetic: `column_add`, `column_sub`, `column_mul`, `column_div` (column with column) and `column_add_i64`, `column_sub_i64`, `column_mul_i64`, `column_div_i64`, `column_add_f64`, ... (column with a number); each returns `Result[Column, StdError]` and the result takes the left column's name. A row is missing when it is missing in either operand. `i64` with `i64` stays `i64` for `+ - *`; `/` is always `f64` (pandas' true division); any `f64` operand makes the result `f64`, and an `Int` given to an `f64` column converts. A column that is not `i64` or `f64` is `E_FRAME_KIND`, and columns of different lengths are `E_FRAME_SHAPE`. Where Guion differs from pandas: a division whose divisor is zero in a present row is `E_FRAME_VALUE` (pandas gives `inf` or `NaN`, which a Float64 column cannot hold), and an `i64` result outside the 64-bit range raises `R_ARRAY_OVERFLOW` (pandas wraps).
- Masks: `mask_and`, `mask_or` and `mask_not` combine `bool` columns with three-valued logic, as pandas' nullable boolean type: `false and missing` is `false`, `true or missing` is `true`, `not missing` is missing. They return `Result[Column, StdError]`; for the `Array[bool]` that `frame_filter` takes, use `array_and` and `array_or` on the arrays that `column_compare`, `column_between`, `column_isin_i64`, `column_isin_text` and `column_is_missing` return.
- `column_is_missing(column)` is a mask of the missing rows. `column_between(column, low, high)` is true where `low <= value <= high` (both ends included, as pandas), and `column_isin_i64(column, values)` / `column_isin_text(column, values)` are true where the value is in the list. Like `column_compare`, they give false for a missing row, where pandas' nullable types give missing, and they do not match a missing value to one in the list.
- Summaries `column_min`, `column_max`, `column_std`, `column_var` and `column_median` return `Option[Float64]` for an `i64` or `f64` column and skip missing values; `column_min_i64` and `column_max_i64` give the exact `Option[Int]` of an `i64` column. Where pandas gives NaN these give `None`: no values (so the minimum of an empty or all-missing column is missing), fewer than two values for `std` and `var`, and a column that is not numeric. `column_std` and `column_var` use the sample divisor n - 1, as pandas' default `ddof=1`, and may differ from pandas in the last digit. `column_quantile(column, q)` returns `Result[Option[Float64], StdError]` and interpolates linearly between the two nearest ranks, pandas' default; `q` outside 0 to 1 is `E_FRAME_VALUE` and a column that is not numeric is `E_FRAME_KIND`.
- `column_unique(column)` returns a column of the distinct values in order of first appearance, with a missing value kept once where it first appears, as pandas. `column_value_counts(column)` returns a frame with a `value` column and an `i64` `count` column, most frequent first and equal counts in order of first appearance (pandas 3.1.1 orders ties the same way); missing values are not counted, as pandas' default `dropna=True`.
- `frame_describe(frame)` is pandas' `describe` for the numeric columns: a frame whose `statistic` column holds `count`, `mean`, `std`, `min`, `25%`, `50%`, `75%` and `max`, with one `f64` column per `i64` or `f64` column (the count is a float, as in pandas). A statistic with nothing to report is missing; a frame with no numeric column is `E_FRAME_KIND`.

## Frames

Every operation that names a column or can meet bad input returns `Result[..., StdError]`, so `?` keeps a pipeline short. Error codes: `E_FRAME_COLUMN` (unknown or duplicate column), `E_FRAME_KIND` (wrong kind for the operation), `E_FRAME_SHAPE` (row count or schema mismatch), `E_FRAME_PARSE` (a value in a file, with its line and column). File errors keep their own codes.

- Shape: `frame_new(columns)`, `frame_rows`, `frame_width`, `frame_names`, `frame_columns`, `frame_column(frame, name)`, `frame_has`.
- Columns: `frame_select`, `frame_drop`, `frame_rename`, `frame_with_column` (replaces or appends).
- Rows: `frame_filter(frame, mask)`, `frame_take(frame, indices)`, `frame_head`, `frame_tail`, `frame_slice`, `frame_concat(frames)` (same names and kinds; text matched by value).
- Missing values: `frame_drop_missing(frame, names)` (all columns when `names` is empty), `frame_fill_i64`, `frame_fill_f64`, `frame_fill_bool`, `frame_fill_text`.
- `frame_sort(frame, keys, ascending)`: stable, first key most significant, text ordered by value, missing values last in either direction.
- `frame_group(frame, keys, ["column:function", ...])` with `sum`, `mean`, `min`, `max`, `count`, `std`, `var`, `median`, `first`, `last`, `nunique` or `size`; result columns are named `column_function`, groups appear in first-seen order, and a missing key value forms its own group. Every function skips missing values as pandas does, except `size`: `count` counts present values, `size` counts every row of the group (missing included, whatever column it names), `nunique` counts distinct present values, and `first` and `last` give the first and last present value (any kind of column, the kind kept). The `sum` of no values is 0; `mean`, `min`, `max`, `median`, `first` and `last` of no values are missing; `std` and `var` use the divisor n - 1 and are missing for fewer than two values, and may differ from pandas in the last digit. `count`, `size`, `nunique`, `first` and `last` take any kind of column; the others need `i64` or `f64` (`E_FRAME_KIND`). An unknown function is `E_FRAME_KIND`, listing the valid ones.
- `frame_join(left, right, keys, how)` with `how` `"inner"` or `"left"`: rows keep the left order, a left row matching several right rows repeats in right order, and a right column whose name is taken gets `_right` (`_right_2`, `_right_3`, ... if that is taken too). A missing key never matches, not even another missing key; pandas matches missing keys by default, SQL does not, and this follows SQL.

## Files

- `frame_read_csv(path)` reads a file with a header row. Each column's kind is the first of `i64`, `f64`, `bool` (`true`/`false`) and `text` that holds every non-empty value; integers beyond the `i64` range make the column `f64`, and an unquoted empty field is missing (a column with no values at all is `text`; a quoted `""` is missing in a numeric or bool column and is the empty text in a `text` column). Blank lines are skipped, except that in a one-column file a blank line is a missing value; a leading UTF-8 byte-order mark is not part of the first column name. `frame_read_csv_with(path, {"name": "kind"})` fixes kinds; a value that does not fit is `E_FRAME_PARSE`.
- `frame_read_jsonl(path)` reads one JSON object per line; any other JSON value is `E_FRAME_PARSE`. The columns are the keys of every object, in the order they are first seen (one object's keys come sorted by key); an object without a key has a missing value there. A missing key or `null` is missing; kinds follow the JSON types, and integers mixed with other numbers become `f64`. Nested values become their JSON text.
- `frame_write_csv(frame, path)` writes a header and the rows, each record ending in a newline; missing values are empty fields and floats always carry a decimal point, or an exponent (`1e+20`, `1.5e-07`) when the magnitude is 1e16 or more or under 1e-4, so the file reads back with the same kinds and values. An empty text value is written as `""`, so it reads back as empty text, distinct from missing.
- `frame_show(frame, max_rows)` returns an aligned table with a `[rows x columns]` footer, showing the first and last rows with a `…` row when there are more than `max_rows`. Columns are aligned by display width (East Asian wide characters count as 2, combining marks as 0), and a newline or tab in a value shows as `\n` or `\t`.

`frame_read_csv` streams the file, so there is no file-size limit for CSV (a single record is still bounded by `max_file_bytes`). Memory is limited by `allocation_limit_bytes` (256 MiB by default); raise it under `[runtime]` in `guion.toml` for very large files.

Not yet provided: dates and times, pivot and melt, rolling windows, string methods on columns, and Parquet or Arrow files.
