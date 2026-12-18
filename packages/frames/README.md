# frames

Data frames for Guion (version 0.4.0): named columns of equal length, read from CSV, JSONL or Parquet, filtered, sorted, grouped, joined and written back out. The heavy work runs in Guion's built-in array kernels.

Use it from a project with `guion add frames --path PATH/TO/frames --approve-capabilities` and `import "pkg:frames/src/lib.gu"`. Check the library with `guion check tests.gu` and test it with `guion test tests.gu`.

```
import "pkg:frames/src/lib.gu"

fn main() -> Unit:
    let sales = unwrap(frame_read_csv("sales.csv"))
    let totals = unwrap(frame_group(sales, ["region"], ["amount:sum", "amount:count"]))
    print(frame_show(unwrap(frame_sort(totals, ["amount_sum"], [false])), 20))
```

## Columns

A column has a name and one of ten kinds: `i64`, `f64`, `bool`, `text`, `timestamp`, `bytes`, `list`, `struct`, `map` or `json`. Text columns are stored as integer codes into a dictionary of distinct values, so grouping, joining and sorting compare integers. Any value can be missing.

- Build: `column_i64(name, values)`, `column_f64`, `column_bool`, `column_text`; `column_i64_opt(name, List[Option[Int]])` and the `_opt` forms for the other kinds; `column_from_i64(name, Array[i64], valid: Array[bool])` and the other `column_from_` forms (an empty `valid` means nothing is missing). `column_from_codes(name, codes, dictionary, valid)` returns `Result[Column, StdError]`: a present row whose code is outside `0..len(dictionary)` is `E_FRAME_SHAPE`.
- Bytes, lists, structs and maps (a Guion with artifact format 112): a `bytes` column holds a `Bytes` value a row (`column_bytes(name, List[Bytes])`, `column_bytes_opt`, `column_from_bytes(name, offsets, data, valid)`); a `list` column holds a list of one kind a row (`column_list_i64`, `column_list_f64`, `column_list_bool`, `column_list_text` from a list of lists, or `column_from_list(name, offsets, child, valid)` for a list of anything); a `struct` column holds one child column per field (`column_from_struct(name, fields, valid)`); a `map` column holds keys and values (`column_from_map(name, offsets, keys, values, valid)`). The layout is Arrow's: `offsets` has one more entry than the column has rows, starts at 0 and never goes down, and row `r` is the child values from `offsets[r]` to `offsets[r + 1]` (for `bytes`, the bytes of `data`); a struct's fields are as long as the struct; a child is itself a column, so the kinds nest to any depth. The `column_from_` forms return `Result[Column, StdError]` and refuse offsets that do not fit, fields of different lengths, two fields of one name, a struct with no field and a missing map key with `E_FRAME_SHAPE`. Read a row with `column_get_bytes(column, row) -> Option[Bytes]`, `column_get_list(column, row) -> Option[Column]` (the elements, named like the list), `column_get_struct(column, row) -> Option[Map[Text, Column]]` (each field to a one-row column) and `column_get_map(column, row) -> Option[Column]` (a `struct` column with the fields `key` and `value`, one row an entry); `None` for a missing row or another kind. `column_children`, `column_offsets` and `column_data` give the parts. `column_equal(a, b)` compares name, kind, length and values structurally, a missing value equal to a missing value whatever a missing row holds underneath. `column_cell_text` shows `0x00ff` for bytes, `[1, 2]` for a list, `{a: 1, b: "x"}` for a struct and `{"k": 1}` for a map (text inside one is quoted, a missing element is `NA`), and the CSV writer writes that text; `frame_write_jsonl` writes a list as an array, a struct as an object, a map as an object (a key that is not text is written as its display text) and bytes as the string `"0x..."` (`column_json_cell(column, row)` gives one cell). Take, filter, slice, concat and join keep them (a left join's unmatched rows are missing); sorting, grouping, joining or pivoting on one is `E_FRAME_KIND`, arithmetic and the numeric summaries refuse them, and `column_cast(column, "text")` gives the display text.
- Read: `column_name`, `column_kind`, `column_len`, `column_missing`, `column_count` (present values), `column_valid` (true where present), `column_get_i64/f64/bool/text(column, row) -> Option[...]`, `column_cell_text` (`NA` for missing), and the storage arrays `column_ints`, `column_floats`, `column_flags`, `column_codes`, `column_dictionary`.
- Compute: `column_compare(column, op, value)` (`<`, `<=`, `>`, `>=`, `==`, `!=`; missing rows are false), `column_text_equals(column, text)` (`Result[Array[bool], StdError]`, `E_FRAME_KIND` for a column that is not text), `column_sum` (a `Float64`) and `column_mean` (an `Option[Float64]`); reductions skip missing values.
- Arithmetic: `column_add`, `column_sub`, `column_mul`, `column_div` (column with column) and `column_add_i64`, `column_sub_i64`, `column_mul_i64`, `column_div_i64`, `column_add_f64`, ... (column with a number); each returns `Result[Column, StdError]` and the result takes the left column's name. A row is missing when it is missing in either operand. `i64` with `i64` stays `i64` for `+ - *`; `/` is always `f64` (pandas' true division); any `f64` operand makes the result `f64`, and an `Int` given to an `f64` column converts. A column that is not `i64` or `f64` is `E_FRAME_KIND`, and columns of different lengths are `E_FRAME_SHAPE`. Where Guion differs from pandas: a division whose divisor is zero in a present row is `E_FRAME_VALUE` (pandas gives `inf` or `NaN`, which a Float64 column cannot hold), and an `i64` result outside the 64-bit range raises `R_ARRAY_OVERFLOW` (pandas wraps).
- Masks: `mask_and`, `mask_or` and `mask_not` combine `bool` columns with three-valued logic, as pandas' nullable boolean type: `false and missing` is `false`, `true or missing` is `true`, `not missing` is missing. They return `Result[Column, StdError]`; for the `Array[bool]` that `frame_filter` takes, use `array_and` and `array_or` on the arrays that `column_compare`, `column_between`, `column_isin_i64`, `column_isin_text` and `column_is_missing` return.
- `column_is_missing(column)` is a mask of the missing rows. `column_between(column, low, high)` is true where `low <= value <= high` (both ends included, as pandas), and `column_isin_i64(column, values)` / `column_isin_text(column, values)` are true where the value is in the list. Like `column_compare`, they give false for a missing row, where pandas' nullable types give missing, and they do not match a missing value to one in the list.
- Summaries `column_min`, `column_max`, `column_std`, `column_var` and `column_median` return `Option[Float64]` for an `i64` or `f64` column and skip missing values; `column_min_i64` and `column_max_i64` give the exact `Option[Int]` of an `i64` column. Where pandas gives NaN these give `None`: no values (so the minimum of an empty or all-missing column is missing), fewer than two values for `std` and `var`, and a column that is not numeric. `column_std` and `column_var` use the sample divisor n - 1, as pandas' default `ddof=1`, and may differ from pandas in the last digit. `column_quantile(column, q)` returns `Result[Option[Float64], StdError]` and interpolates linearly between the two nearest ranks, pandas' default; `q` outside 0 to 1 is `E_FRAME_VALUE` and a column that is not numeric is `E_FRAME_KIND`.
- `column_unique(column)` returns a column of the distinct values in order of first appearance, with a missing value kept once where it first appears, as pandas. `column_value_counts(column)` returns `Result[Frame, StdError]`, a frame with a `value` column and an `i64` `count` column, most frequent first and equal counts in order of first appearance (pandas 3.1.1 orders ties the same way); missing values are not counted, as pandas' default `dropna=True`.
- Text columns: `column_contains(column, needle)`, `column_starts_with(column, prefix)` and `column_ends_with(column, suffix)` return masks (`Result[Array[bool], StdError]`, `E_FRAME_KIND` for a column that is not text); `needle` is a literal, not a pattern, case matters, and a missing row is false (as pandas 3's string type). `column_lower`, `column_upper` and `column_strip` return a text column (pandas' `str.lower`, `str.upper`, `str.strip`, the last removing surrounding whitespace). Each works once per distinct value in the column's dictionary and gathers by code; values that become equal (`A` and `a` lowercased) share one dictionary entry. Missing rows stay missing.
- `column_cast(column, kind)` changes a column to `i64`, `f64`, `bool`, `text`, `timestamp` or `json`, keeping missing rows missing: `i64` to `f64`; `f64` to `i64` truncating toward zero (as numpy's `astype("int64")`; pandas' nullable `Int64` refuses a fraction), a value outside the 64-bit range being `E_FRAME_VALUE`; `i64`, `f64` and `bool` to `text` (the text a CSV file holds: `3`, `2.5`, `1.0`, `1e+20`, `true`); `text` to `i64` or `f64`, ignoring surrounding whitespace, a value that does not read being `E_FRAME_VALUE` that names the first bad row and the value; `bool` to `i64` and `i64` to `bool` (nonzero is true); `text` to `bool` as pandas' `astype(bool)` on strings (an empty text is false, any other text, `"false"` and `"0"` too, is true); `f64` to `bool` (nonzero is true) and `bool` to `f64`; any kind to `json`, and `json` to `text`, `i64`, `f64`, `timestamp` and `bool` (Python truthiness). Other pairs are `E_FRAME_KIND`. `column_cast_with(column, kind, errors)` and `frame_cast(frame, kinds)` / `frame_cast_with(frame, kinds, errors)` are in the conversion section below.
- `column_parse_timestamp(column, format)` reads a text column as timestamps, using `parse_timestamp_with` of `std:time` (`%Y %m %d %H %M %S %b %j %f %z`, see the language reference): a `timestamp` column, a time with no `%z` being UTC, as pandas reads a naive time. An empty `format` reads RFC 3339 (`2024-03-01T10:20:30Z`, an offset required). A value that does not read is `E_FRAME_VALUE` naming the first bad row and the reason with its position. pandas accepts `2023-366`; this refuses it.
- Timestamps: a `timestamp` column holds microseconds since 1970-01-01 00:00:00 UTC (as `std:time`'s `Instant`) and a missing-value mask, as pandas' `datetime64[us]` in UTC with no zone; `column_kind` reports `timestamp`. Build with `column_timestamp(name, List[Instant])`, `column_timestamp_opt(name, List[Option[Instant]])` or `column_from_timestamp(name, Array[i64], valid)`, or read one with `column_parse_timestamp`; `column_get_timestamp(column, row) -> Option[Instant]` reads a value and `column_ints` gives the microseconds. `column_compare_timestamp(column, op, instant)` is a mask like `column_compare`. Sorting, grouping, `frame_join` keys, `frame_concat`, `frame_drop_duplicates`, `column_unique`, `column_value_counts`, `frame_pivot` and `frame_melt` treat a timestamp like an `i64` (a join key must be a timestamp on both sides, `frame_fill_timestamp(frame, name, instant)` fills gaps), and `frame_group` takes `min` and `max` of a timestamp (the result is a timestamp) besides `count`, `size`, `nunique`, `first` and `last`; `sum`, `mean` and the other numeric functions, arithmetic, `column_sum`, `column_mean` and the numeric summaries are `E_FRAME_KIND`. `column_min_instant` and `column_max_instant` return `Option[Instant]` (`column_min_i64` and `column_max_i64` the microseconds). `column_year`, `column_month`, `column_day`, `column_hour`, `column_minute`, `column_second` and `column_weekday` return `Result[Column, StdError]` of an `i64` column of the UTC calendar parts (pandas' `dt.year` ... `dt.dayofweek`, Monday is 0; `E_FRAME_KIND` for another kind; the Gregorian calendar is extended before 1582, as `format_utc`). `column_cast` goes between `timestamp` and `i64` (microseconds), to `text`, and from `text` as an RFC 3339 time. Text, display and files: `frame_show`, `frame_write_csv`, `column_cast(..., "text")` and `column_timestamp_texts(column, joiner)` write a column as pandas shows it, `2024-03-01 10:20:30`, the date only when every value is midnight and `.123` or `.123456` on every value when any has a fraction; `frame_show` picks the style from the rows it shows. `frame_write_jsonl` writes ISO 8601 text with a `T` and at least milliseconds, `2024-03-01T10:20:30.000`, with six digits when any value has microseconds; pandas' default is epoch milliseconds, which it is changing to ISO, and its `date_format="iso"` keeps only milliseconds where this keeps all six digits. A file read back is text: `column_parse_timestamp` reads it again. A timestamp column is not in `frame_describe`.
- Function arguments: `column_map_i64(column, f)` (`f: fn(Int) -> Int`), `column_map_f64(column, f)` (`f: fn(Float64) -> Float64`; an `i64` column is read as `Float64`) and `column_map_text(column, f)` (`f: fn(Text) -> Text`) return a column of the same kind and name; `column_map_f64_to_i64` (`f: fn(Float64) -> Int`), `column_map_f64_to_bool` (`f: fn(Float64) -> Bool`) and `column_map_text_to_i64` (`f: fn(Text) -> Int`) change the kind. Each returns `Result[Column, StdError]` (`E_FRAME_KIND` for a column of another kind). A missing row stays missing and `f` is not called for it, as pandas' `map(na_action="ignore")`. `f` is a named function or a closure that captures values (`let scale = 3.0` then `fn(v: Float64) -> Float64: v * scale`); the text maps call `f` once per distinct value in the dictionary and share one entry among results that are equal. A result outside the `i64` range is `R_ARRAY_CONVERSION`. A column maps in chunks of 100,000 values, so its length is not limited by `max_collection_items`.
- `frame_apply_f64(frame, columns, f)` (`f: fn(List[Float64]) -> Float64`) and `frame_apply_i64(frame, columns, f)` (`f: fn(List[Int]) -> Int`) are a row-wise `apply(axis=1)`: for each row `f` gets the values of the named `columns`, in that order, as a list, and the result is a column named `apply` (`f64` or `i64`) of the frame's length. `frame_apply_f64` reads `i64` and `f64` columns (an `i64` converts); `frame_apply_i64` reads `i64` columns. A row where any named column is missing is missing in the result and `f` is not called for it (pandas passes `NaN`). A column of another kind is `E_FRAME_KIND`, an unknown one or an empty list `E_FRAME_COLUMN`. Guion has no row type that fits any frame, so the row is a list; read it by position (`row[0]`).
- `frame_describe(frame)` is pandas' `describe` for the numeric columns: a frame whose `statistic` column holds `count`, `mean`, `std`, `min`, `25%`, `50%`, `75%` and `max`, with one `f64` column per `i64` or `f64` column (the count is a float, as in pandas). A statistic with nothing to report is missing; a frame with no numeric column is `E_FRAME_KIND`.

## Frames

Every operation that names a column or can meet bad input returns `Result[..., StdError]`, so `?` keeps a pipeline short. Error codes: `E_FRAME_COLUMN` (unknown or duplicate column), `E_FRAME_KIND` (wrong kind for the operation), `E_FRAME_SHAPE` (row count or schema mismatch), `E_FRAME_PARSE` (a value in a file, with its line and column). File errors keep their own codes.

- Shape: `frame_new(columns)`, `frame_empty()`, `frame_rows`, `frame_width`, `frame_names`, `frame_columns`, `frame_column(frame, name)`, `frame_has`, `frame_index(frame, name)` (the position of a column, or -1).
- Columns: `frame_select`, `frame_drop`, `frame_rename`, `frame_with_column` (replaces or appends). On one column: `column_rename(column, name)`, `column_take(column, rows)` and `column_take_or_missing(column, rows)` (an `Array[i64]` of row numbers; the second gives a missing value for -1), `column_filter(column, mask)`.
- Rows: `frame_filter(frame, mask)`, `frame_take(frame, indices)`, `frame_head`, `frame_tail`, `frame_slice`, `frame_concat(frames)` (same names and kinds; text matched by value; the fields of a `struct` column are matched by name, at any depth inside lists and maps, so reordered fields line up, and a field that is missing, renamed or of another kind is `E_FRAME_SHAPE`).
- Helpers: `frames_version()` returns the package version (`0.4.0`), `frame_error(code, message)` builds the `StdError` the package returns, `column_group_codes(column)` and `frame_group_codes(frame, keys)` give each row's group number (dense, in first-seen order, a missing value its own group), `float_cell(value)` is the text of a float as `frame_write_csv` writes it, and `display_width(text)` is the width `frame_show` aligns by.
- Missing values: `frame_drop_missing(frame, names)` (all columns when `names` is empty), `frame_fill_i64`, `frame_fill_f64`, `frame_fill_bool`, `frame_fill_text`.
- `frame_sort(frame, keys, ascending)`: stable, first key most significant, text ordered by value, missing values last in either direction.
- `frame_group(frame, keys, ["column:function", ...])` with `sum`, `mean`, `min`, `max`, `count`, `std`, `var`, `median`, `first`, `last`, `nunique` or `size`; result columns are named `column_function`, groups appear in first-seen order, and a missing key value forms its own group. Every function skips missing values as pandas does, except `size`: `count` counts present values, `size` counts every row of the group (missing included, whatever column it names), `nunique` counts distinct present values, and `first` and `last` give the first and last present value (any kind of column, the kind kept). The `sum` of no values is 0; `mean`, `min`, `max`, `median`, `first` and `last` of no values are missing; `std` and `var` use the divisor n - 1 and are missing for fewer than two values, and may differ from pandas in the last digit. `count`, `size`, `nunique`, `first` and `last` take any kind of column; the others need `i64` or `f64` (`E_FRAME_KIND`). An unknown function is `E_FRAME_KIND`, listing the valid ones.
- `frame_join(left, right, keys, how)` with `how` `"inner"`, `"left"`, `"right"` or `"outer"`, row order as pandas: `inner` and `left` keep the left order, `right` keeps the right order, `outer` sorts by the key columns (text by value); a row matching several rows on the other side repeats in that side's order, and an unmatched row gets missing values. The result has the left frame's columns (a key column takes the right frame's value for a row only the right frame has), then the right frame's other columns, and a right column whose name is taken gets `_right` (`_right_2`, `_right_3`, ... if that is taken too). A missing key never matches, not even another missing key, so such rows stay unmatched (and come last in an `outer` join); pandas matches missing keys by default, SQL does not, and this follows SQL.
- `frame_drop_duplicates(frame, subset)` keeps the first row of each distinct combination of the `subset` columns (all columns when `subset` is empty), in the original order, as pandas' default `keep="first"`; a missing value equals another missing value.
- `frame_pivot(frame, index, columns, values)` is pandas' `pivot`: a row for each distinct `index` value and a column for each distinct `columns` value, both sorted, the index first as a column of its own, and a cell with no row missing. The new column names are the cell text of the `columns` values. Two rows with the same index and column are `E_FRAME_SHAPE`. Where Guion differs from pandas: cells keep the kind of `values` and a gap is a missing value (pandas turns an integer column into floats), and a missing value in `index` or `columns` is `E_FRAME_VALUE` (pandas makes it a label).
- `frame_melt(frame, id_vars, value_vars)` is pandas' `melt`: the id columns repeat for each value column (every other column when `value_vars` is empty), followed by `variable` (the source column's name) and `value`, all the rows of the first value column first. The value columns must share a kind, or mix `i64` and `f64` (the result is `f64`); text beside numbers needs pandas' object column, which does not exist here, and is `E_FRAME_KIND`.
- `column_cumsum(column)` is the running total of an `i64` or `f64` column; a missing row stays missing and is skipped by the total, as pandas. `column_rolling_sum(column, window)` and `column_rolling_mean(column, window)` return `f64` columns for pandas' `rolling(window)`: the first `window - 1` rows are missing, and so is a row whose window holds a missing value (pandas' default `min_periods=window`). They may differ from pandas in the last digit. A window under 1 is `E_FRAME_VALUE`.

## Foundations: parameters, index, scalars, `json`, kind rules

- Dtype parameters: a column carries `meta`, key to value text (`tz`, `unit`, `ordered`, `freq`, `precision`, `scale`, `closed`, `fill`; pandas' dtype parameters). `column_meta(column) -> Map[Text, Text]`, `column_with_meta(column, key, value)`, `column_with_meta_map(column, meta)`. Rename, take, filter, `frame_take`, slice, `frame_concat` (which keeps the keys every column agrees on) and `column_equal` (which compares it) all see it. A key or value holds no U+0001 or U+0002 character (they are dropped), because a column stores its parameters as one text, which keeps a column without any as cheap to build as before. `column_with_valid(column, valid)` replaces the missing-value mask of any column; `column_cell_equal(a, i, b, j)` says whether row `i` of one column equals row `j` of another (same kind and value, missing equal to missing); `column_retag_dictionary(column, kind)` changes a `text` column to `json` or back, keeping the codes.
- Row index: a frame has `index`, the names of the columns that label the rows (none by default; one is an `Index`, several a `MultiIndex`, in order). They are ordinary columns, so every function that reads columns still works. `frame_with_index(frame, names)` sets it (an empty list clears it; an unknown or repeated name is `E_FRAME_COLUMN`), `frame_index_names(frame)`, `frame_has_index(frame)`, `frame_index_columns(frame)`. `frame_select` keeps the index columns that are not named, in front, `frame_drop` keeps them unless named, `frame_rename` renames them in the index, and filter, take, head, tail, `frame_with_column`, fills and `frame_concat` (when every frame has the same index) keep it.
- Scalars: a `Scalar` is a value of any kind (`kind`, `int`, `float`, `flag`, `text`, `bytes`, `json`, `missing`); build one with `scalar_i64`, `scalar_f64`, `scalar_bool`, `scalar_text`, `scalar_timestamp(Instant)`, `scalar_duration(micros)`, `scalar_bytes`, `scalar_json` (a JSON `null` is missing) or `scalar_missing()`; `scalar_is_missing(scalar)` tests for it. `column_get(column, row) -> Scalar` reads any cell (a list, struct or map as a `json` scalar), `column_full(name, scalar, rows) -> Result[Column, StdError]` repeats one (a missing scalar gives an all-missing `f64` column, a `duration` scalar has no column kind yet and is `E_FRAME_KIND`), `scalar_text_of(scalar)` writes it as `frame_show` does. `frame_get(frame, row, name) -> Result[Scalar, StdError]` and `frame_set(frame, row, name, scalar)` read and replace one cell, `column_set(column, row, scalar)` one cell of a column; a scalar the column cannot hold upcasts as pandas does (an `f64` into an `i64` column makes it `f64`, a text into an `i64` column makes it `json`). A row out of range is `E_FRAME_INDEX`.
- The `json` kind (pandas' `object` dtype): every cell is a `Json` value, kept like `text` as codes into a dictionary of the values' canonical JSON text (keys in ascending order); a JSON `null` is missing. `column_json(name, List[Json])`, `column_json_opt(name, List[Option[Json]])`, `column_get_json(column, row) -> Option[Json]`, `column_to_json(column)` (any column as `json`), `column_json_to_text(column)` (a string as itself, anything else as its JSON text). `frame_write_jsonl` writes a cell as its JSON, the CSV writer and `frame_show` as the JSON text, and the Parquet writer as `text`; a `json` column cannot be a sort, group or join key (`E_FRAME_KIND`; cast it to `text` first).
- Kinds: `column_kind_text(column)` names the kind with its parameters as pandas shows a dtype (`timestamp[us, Europe/Paris]`, `duration[ns]`, `category[ordered]`, `decimal(10,2)`), `frame_kinds(frame) -> Map[Text, Text]` gives it for every column, `kind_base(kind)` and `kind_parameters(kind)` take one apart. `kind_is_numeric` (pandas' `is_numeric_dtype`: integers, floats, decimals and booleans), `kind_is_number` (the same without booleans), `kind_is_integer`, `kind_is_float`, `kind_is_temporal`, `kind_is_text_like` and `kind_is_nested` take either form of a kind; `column_is_text_like(column)` also takes a category of text. `frame_select_kinds(frame, include, exclude)` is `select_dtypes`: entries are kind names or the groups `number`, `numeric`, `integer`, `float`, `temporal`, `text`, `nested`; both lists empty, or an entry in both, is `E_FRAME_VALUE`.
- `kind_common(a, b) -> Result[Text, StdError]` is the kind two kinds share in one column, as `pd.concat` gives it: integers widen as numpy does (`i8` with `u8` is `i16`, `u64` with a signed integer is `f64`), `i64` with `f64` is `f64`, `f32` with `i32` is `f64`, timestamps take the finer unit and need the same zone (two zones, or aware with naive, give `json`), and anything else (a boolean with a number, text with a number, two nested kinds) gives `json`. `column_kind_common(a, b)` also compares categories.
- `frame_equal(a, b)` is true when the columns (name, kind, parameters, values) and the index are the same, a missing value equal to a missing value. `frame_assert_equal(a, b, check_kind, rtol, atol)` is `pd.testing.assert_frame_equal`: `Ok`, or an error naming the first difference (`E_FRAME_SHAPE` for names, order, row count or index, `E_FRAME_KIND`, `E_FRAME_VALUE` with the column and row); floats may differ by `atol + rtol * |b|`, and `check_kind` false lets `i64` meet `f64`.
- Option records (`options.gu`): a function with many options takes one record, built with pandas' defaults by `x_options()` and changed by `x_with_<field>(options, value)`: `csv_read_options` (`CsvReadOptions`), `csv_write_options`, `join_options(how)`, `group_options`, `window_spec(window)`, `show_options`, `concat_options`, `pivot_options`, `sort_options`, `rank_options`, `describe_options`, `value_counts_options`, `asof_options`, `ordered_options`, `resample_options`, and `reduce_options` in `reduce.gu`. `csv_default_na_values()` is pandas' list of texts read as missing. The functions that take them arrive with their areas.

## Conversion

- From JSON: `frame_from_json_records(List[Json])` (`DataFrame(list of dicts)`: columns in the order keys first appear, a missing key or `null` missing; integers `i64`, integers with floats `f64`, booleans `bool`, strings `text`, a mix or an array or object `json`, as pandas' `object`), `frame_from_json(json, orient)` for `records`, `columns` (`list`, `dict`: an object of arrays or of label to value, the labels becoming the index column `index`), `index`, `split`, `tight` (`index_names` names the index column) and `values` (columns `0`, `1`, ...). An unknown orient or the wrong shape is `E_FRAME_VALUE`, rows of different lengths `E_FRAME_SHAPE`.
- To JSON: `frame_to_json(frame, orient) -> Result[Json, StdError]` for `dict`, `list` (`series`), `split`, `tight`, `records` and `index` (the index columns label rows and are not among the columns; no index labels rows `"0"`, `"1"`; `dict` and `index` need unique labels, `E_FRAME_INDEX`), `frame_rows_json(frame) -> List[Json]`, `frame_row(frame, row) -> Result[Map[Text, Scalar], StdError]`.
- Arrays: `frame_to_array_f64(frame, names)` and `frame_to_array_i64` give a rows-by-names array (`to_numpy`); a missing value is `E_FRAME_VALUE` unless you use `frame_to_array_f64_fill(frame, names, fill)`; `column_to_array_f64`, `column_to_array_f64_fill`, `column_to_array_i64`, `column_to_array_i64_fill` do one column. `frame_from_array_f64(array, names)` and `frame_from_array_i64` build `DataFrame(ndarray, columns=names)` (`E_FRAME_SHAPE` when the width and the names differ).
- Casting: `frame_cast(frame, kinds)` is `astype({name: kind})`; `column_cast_with(column, kind, errors)` and `frame_cast_with(frame, kinds, errors)` take `errors` `raise`, `coerce` (a value that does not convert becomes missing) or `ignore` (the column is returned unchanged when one does not). `column_to_numeric(column, errors, downcast)` is `pd.to_numeric` (`raise` or `coerce`; `i64` when every value is an integer, else `f64`; `nan`, `<NA>`, `None`, `null` and the empty text are missing; `downcast` is checked and takes effect with the narrow kinds). `column_infer_kind(column)` and `frame_infer_kinds(frame)` narrow `text` and `json` columns to `i64`, `f64`, `bool` or `timestamp` when every value reads as it.
- Small helpers: `column_to_frame(column)`, `frame_squeeze(frame)` (the one column), `column_factorize(column, sort) -> Result[Factorized, StdError]` (`pd.factorize`: `codes`, -1 for missing, and `uniques`), `column_not_missing(column)`, `frame_is_missing(frame)` and `frame_not_missing(frame)` (`isna`, `notna`; the index columns are kept), `column_concat(columns)`.

## Reducers

`reduce.gu` holds the numeric reducers the column, group and window functions share, over the present values as `Array[f64]`: `reduce_values(values, had_missing, func, options)` (`sum prod mean median min max std var sem skew kurt count nunique`) and `column_reduce(column, func, options)` with `ReduceOptions` (`reduce_options()`, `reduce_with_skipna`, `reduce_with_min_count`, `reduce_with_ddof`: `skipna` false makes a missing value give a missing result, `min_count` is what `sum` and `prod` need, `ddof` is the divisor of `std`, `var` and `sem`); `reduce_skew` and `reduce_kurt` (pandas' bias-corrected `G1` and `G2`; missing for fewer than 3 or 4 values or all values equal), `reduce_sem`, `reduce_std`, `reduce_var`, `reduce_prod`, `reduce_median`, `reduce_quantile(values, q, interpolation)` (`linear`, `lower`, `higher`, `midpoint`, `nearest` as numpy; `quantile_sorted(sorted, q, interpolation)` for values already sorted and arguments already checked), `reduce_mode(values)` (every most frequent value, ascending) and `rank_values(values, valid, options)` (`Series.rank` with `RankOptions`: methods `average`, `min`, `max`, `first`, `dense`, `na_option` `keep`, `top`, `bottom`, `pct`; the result is a `Ranked` of `ranks` and `valid`). Every value is checked against pandas 3.1.1 (`evaluation/development/frames/expected_reduce.py`).

## Files

- `frame_read_csv(path)` reads a file with a header row. Each column's kind is the first of `i64`, `f64`, `bool` (`true`/`false`) and `text` that holds every non-empty value; integers beyond the `i64` range make the column `f64`, and an unquoted empty field is missing (a column with no values at all is `text`; a quoted `""` is missing in a numeric or bool column and is the empty text in a `text` column). Blank lines are skipped, except that in a one-column file a blank line is a missing value; a leading UTF-8 byte-order mark is not part of the first column name. `frame_read_csv_with(path, {"name": "kind"})` fixes kinds; a value that does not fit is `E_FRAME_PARSE`.
- `frame_read_jsonl(path)` reads one JSON object per line; any other JSON value is `E_FRAME_PARSE`. The columns are the keys of every object, in the order they are first seen, as pandas' `read_json(lines=True)` has them: the first line's keys in the order its text writes them, then the keys each later line adds, in the order that line writes them; an object without a key has a missing value there. A missing key or `null` is missing; kinds follow the JSON types, and integers mixed with other numbers become `f64`. Nested values become their JSON text.
- `frame_write_csv(frame, path)` writes a header and the rows, each record ending in a newline; missing values are empty fields and floats always carry a decimal point, or an exponent (`1e+20`, `1.5e-07`) when the magnitude is 1e16 or more or under 1e-4, so the file reads back with the same kinds and values. An empty text value is written as `""`, so it reads back as empty text, distinct from missing.
- `frame_show(frame, max_rows)` returns an aligned table with a `[rows x columns]` footer, showing the first and last rows with a `…` row when there are more than `max_rows`. Columns are aligned by display width (East Asian wide characters count as 2, combining marks as 0), and a newline or tab in a value shows as `\n` or `\t`.
- `frame_write_jsonl(frame, path)` writes one JSON object per row in column order, with no spaces and `null` for a missing value, as pandas' `to_json(orient="records", lines=True)`, and returns the number of rows. Text keeps its characters (pandas escapes `/` and writes non-ASCII as `\uXXXX`) and a float is written in full where pandas rounds to 10 decimals (a magnitude under 1e-4 is in exponent form, `6.1e-05`, where pandas writes `0.000061`; both are the same JSON number). The file is written through a streaming writer (`fs_open_writer` of `std:fs`) 20,000 rows at a time, so a frame whose file is larger than `max_text_bytes` or `max_file_bytes` (16 MiB each by default) writes with the default limits. `frame_read_jsonl` reads the file back with the same values and the same column order; a column whose every value was missing comes back as `i64`.

### Parquet

- `frame_read_parquet(path)` reads every column of a Parquet file, and `frame_read_parquet_columns(path, ["name", ...])` only the named ones, in the order given (an empty list reads them all; a name that is not in the file is `E_PARQUET_COLUMN`). The file is read one row group at a time and a text column is merged into one dictionary in order of first appearance, so text stays as codes and a dictionary from file to frame. A null is a missing value.
- `frame_write_parquet(frame, path)` writes a file with Snappy pages, as pandas and pyarrow do, and `frame_write_parquet_with(frame, path, codec)` with `"none"`, `"snappy"`, `"gzip"`, `"zstd"`, `"brotli"` (quality 4, 4 MiB window) or `"lz4_raw"` (any other name is `E_PARQUET_ARGUMENT`). Both return the number of rows written. The file holds row groups of at most 1,048,576 rows, every column optional, data pages of about 1 MiB, dictionary-encoded text and per-chunk statistics; pyarrow, pandas and DuckDB read it, and writing the same frame twice gives the same bytes. A frame with no column writes a file with no column and no rows, as pyarrow does. The file is written through a sibling temporary file and renamed into place, so a failed write leaves nothing behind.
- What a column is read as: `INT32`, `INT64`, every signed or unsigned `INT(8, 16, 32)` and `TIME` (microseconds since midnight) as `i64`; `UINT_64` as `i64`, a value above the largest `i64` being `E_PARQUET_VALUE`; `FLOAT`, `DOUBLE`, `FLOAT16` and `DECIMAL` as `f64` (a decimal becomes the nearest `f64`, which is exact up to 15 significant digits); `BOOLEAN` as `bool`; `STRING`, `ENUM`, `JSON`, `UUID` (as `8-4-4-4-12` hexadecimal text) and `BYTE_ARRAY` holding UTF-8 as `text`; `TIMESTAMP` in milliseconds, microseconds or nanoseconds, `INT96` and `DATE` as `timestamp` (microseconds since the epoch; nanoseconds are floored to a microsecond, a date is midnight UTC). A timestamp written with `isAdjustedToUTC` false reads as the same wall-clock microseconds, as pandas' `datetime64[us]` with no zone does. A `timestamp` column is written as `TIMESTAMP(MICROS, isAdjustedToUTC=true)`.
- Codecs read: uncompressed, Snappy, gzip, zstd, Brotli, `LZ4_RAW` and the Hadoop-framed `LZ4`. Encodings read: PLAIN, RLE, dictionary, `DELTA_BINARY_PACKED`, `DELTA_LENGTH_BYTE_ARRAY`, `DELTA_BYTE_ARRAY` and `BYTE_STREAM_SPLIT`, in data pages of versions 1 and 2.
- Refused: any other encoding or codec, a group with no field (it holds no values), BSON, INTERVAL, a column of only nulls (`UNKNOWN`) and a `UINT_64` or float value frames cannot hold (`E_PARQUET_UNSUPPORTED`, naming the column, or `E_PARQUET_VALUE` for the value, which names the row). A file that is not Parquet, is cut short or is damaged is `E_PARQUET_FORMAT`; a value that cannot be read as its kind (invalid UTF-8 in a `STRING` column, a `UINT_64` above the largest `i64`, a NaN or an infinity) is `E_PARQUET_VALUE`, naming the column and the row in the file (counting from 0). A page that decompresses past `[runtime] decompress_limit_bytes` is `E_COMPRESS_LIMIT`.
- Nested, bytes, LZO and encrypted files (artifact format 112): a LIST column is a `list` column, a MAP a `map`, a group a `struct`, to any depth (the three-level forms and the older two-level and `repeated` ones read), and a `BYTE_ARRAY` or `FIXED_LEN_BYTE_ARRAY` column with no annotation is `text` when every value is UTF-8 and `bytes` when one is not. LZO pages (raw or Hadoop-framed) read. `frame_write_parquet` writes `list`, `struct`, `map` and `bytes` columns as LIST, group, MAP and `BYTE_ARRAY` columns that pyarrow, pandas and DuckDB read; a `bytes` column whose every value is UTF-8 reads back as `text`, since the file does not record the difference.
- `frame_read_parquet_with(path, keys)`, `frame_read_parquet_columns_with(path, columns, keys)` and `frame_write_parquet_keyed(frame, path, codec, keys)` read and write files encrypted with Parquet Modular Encryption (`AES_GCM_V1` and `AES_GCM_CTR_V1`, an encrypted or a plaintext footer, one key for the file or one for each column, an AAD prefix stored or supplied). `keys` is a `ParquetKeys` from `std:parquet` (this package re-exports it): `parquet_keys(footer_key)`, `parquet_keys_with_column(keys, "column.path", key)`, `parquet_keys_with_aad_prefix(keys, prefix, store)`, `parquet_keys_ctr(keys)` and `parquet_keys_plaintext_footer(keys)`; a key is 16, 24 or 32 bytes and the caller holds it. A wrong or missing key is `E_PARQUET_KEY`, naming the column that needs one; so are keys given for a file that is not encrypted (it has no encryption metadata), which would otherwise read as plaintext whatever was done to the file.
- Error codes: `E_PARQUET_FORMAT`, `E_PARQUET_UNSUPPORTED`, `E_PARQUET_VALUE`, `E_PARQUET_COLUMN`, `E_PARQUET_ARGUMENT`, `E_PARQUET_SHAPE` and `E_PARQUET_KEY` pass through unchanged (they are not renamed to `E_FRAME_*`), as `R_FILE_NOT_FOUND` and the other file errors do; the `StdError` names the file in `path`. The Parquet functions need a Guion build with artifact format 96 (`std:parquet` is in the release after 0.11.0), and the nested, bytes, LZO and encrypted forms one with artifact format 112.
- Parquet needs the same `files` read and write capabilities the package already declares, and runs in the native runtime only: the browser VM answers `R_HOST_UNSUPPORTED`.

`frame_read_csv` streams the file, so there is no file-size limit for CSV (a single record is still bounded by `max_file_bytes`). Memory is limited by `allocation_limit_bytes` (256 MiB by default); raise it under `[runtime]` in `guion.toml` for very large files.

Not yet provided: time zones other than a fixed offset in the text; regular-expression, `split`, `replace` and `len` string methods; rolling functions other than `sum` and `mean`, and `min_periods`, `center` and time-based windows; `cumprod`, `cummax` and `cummin`; `shift`, `diff`, `rank` and forward or backward fill; element-wise `abs`, `round`, `sqrt` and `clip` (use `column_map_f64`); joins on key columns with different names, `merge_asof` and `resample`; `groupby` with `transform` or `apply`; a pivot that aggregates repeated cells (`pivot_table`); `describe` of text, bool and timestamp columns; and Arrow files.

## Speed

On a seeded 1,000,000-row frame (Apple M1 Pro, pandas 3.1.1, outputs checked against pandas; method and every lane in [evaluation/development/frames](../../evaluation/development/frames/README.md)): group `std` and `var` take 0.7 of pandas' time, a right join 0.75, `drop_duplicates` on two keys 0.3, `melt` 0.7, `cumsum` 0.6, `value_counts` 0.08 and the text methods 0.02 to 0.1 (text works once per distinct value); `group` `median` is 1.8 times pandas, `nunique` 1.4, an outer join 1.3, `rolling` mean level, `drop_duplicates` on a column of mostly distinct floats 2.9, `pivot` 3.1, `describe` 3.0 and `column_year` 2.9. Two are slower still: `column_parse_timestamp` (33.8 times, 3.3 s for a million distinct values, one `parse_timestamp_with` call of about 3.1 microseconds per value) and `frame_write_jsonl` (5.8 times, 3.8 s against 0.65 s). Results: `evaluation/development/frames/results_breadth.json`.

## Batch 4 additions: grouping, index, join, reshape, apply, query

These sections list every public function added in frames round 2 for `group.gu`, `index.gu`, `join.gu`, `reshape.gu`, `apply.gu` and `query.gu`, with the signature and the first lines of its doc comment. `frame_groupby` and `frame_merge` follow pandas' defaults (sorted keys, missing keys dropped from groups and matching in merges, `_x` and `_y` suffixes); the older `frame_group` and `frame_join` keep their own rules. Every kernel here carries `Frame.index` through.

### Grouping, aggregation and sorting (`group.gu`)

- `fn column_from_scalars(name: Text, items: List[Scalar]) -> Result[Column, StdError]`
  One column from a list of scalars, as pandas builds a column from a list of Python values. The kind is the kind of the present scalars (`i64` and `f64` together give `f64`); scalars of other kinds that do not agree give a `json` column; all-missing gives an all-missing `f64` column.
- `fn column_scalars(column: Column) -> List[Scalar]`
  The scalars of a column, one per row.
- `fn column_key_codes(column: Column) -> Result[Array[i64], StdError]`
  Dense first-seen codes of a column of any key kind (`bytes`, `json` and nested kinds cannot be keys). A missing value is its own group, as in `column_group_codes`.
- `fn columns_key_codes(columns: List[Column], rows: Int) -> Result[Array[i64], StdError]`
  Dense first-seen codes for the combination of several columns, over every key kind.
- `fn frame_order(frame: Frame, keys: List[Text], ascending: List[Bool], na_first: Bool) -> Result[Array[i64], StdError]`
  The row order that sorts `frame` by `keys` (first key most significant), stable, for every orderable kind: `ascending` gives each key's direction and `na_first` puts missing values first.
- `fn frame_sort_with(frame: Frame, keys: List[Text], ascending: List[Bool], options: SortOptions) -> Result[Frame, StdError]`
  Pandas' `sort_values(by, ascending, na_position, ignore_index)`: sorts by `keys` (any orderable kind) with `options.na_first` placing missing values first and `options.ignore_index` clearing the row index. The sort is stable.
- `fn frame_sort_by_key(frame: Frame, name: Text, ascending: Bool, f: fn(Scalar) -> Scalar) -> Result[Frame, StdError]`
  `sort_values(key=f)`: sorts by the column `name` after `f` has mapped each value to a scalar; the column itself is unchanged.
- `fn frame_sort_by_column_key(frame: Frame, name: Text, ascending: Bool, f: fn(Column) -> Column) -> Result[Frame, StdError]`
  `sort_values(key=f)` with a vectorised key: `f` maps the whole column to a column of the same length (`E_FRAME_SHAPE` otherwise).
- `fn column_scalar_mask(column: Column, scalar: Scalar) -> Result[Array[bool], StdError]`
  The rows of `column` equal to `scalar`: a missing scalar matches the missing rows, an `i64` and an `f64` compare as numbers.
- `record Grouped`
  A frame cut into groups by key columns. `frame` holds the rows that have a group (every row unless `dropna` removed rows with a missing key), `codes` each of those rows' group, `kept` where each came from in `source`, and `key_frame` one row of key values per group, in group order.
- `fn frame_groupby(frame: Frame, keys: List[Text]) -> Result[Grouped, StdError]`
  `DataFrame.groupby(keys)` with pandas' defaults: groups sorted by key, rows with a missing key dropped, the keys the index of results.
- `fn frame_groupby_with(frame: Frame, keys: List[Text], options: GroupOptions) -> Result[Grouped, StdError]`
  `groupby` with options: `sort` orders groups by key (missing last), otherwise they follow first appearance; `dropna` false makes a missing key a group; `as_index` false keeps the keys out of the result's index; `observed` false adds a group for every combination of categories.
- `fn grouped_ngroups(grouped: Grouped) -> Int`
  The number of groups.
- `fn grouped_groups(grouped: Grouped) -> Frame`
  One row of key values for each group, in group order.
- `fn grouped_indices(grouped: Grouped) -> List[Array[i64]]`
  The rows of the source frame in each group (positions, in row order), in group order.
- `record GroupRows`
  Rows of `grouped.frame` ordered by group (stable), with where each group starts.
- `fn group_rows(grouped: Grouped) -> GroupRows`
- `fn grouped_frame_at(grouped: Grouped, parts: GroupRows, g: Int) -> Frame`
  The rows of group `g` (a position in group order) as a frame, index kept.
- `fn grouped_get_group(grouped: Grouped, key: List[Scalar]) -> Result[Frame, StdError]`
  `get_group(key)`: the rows whose key values are `key` (one scalar per key column, in order).
- `record AggSpec`
  One aggregation: the result column name, the source column and the function.
- `fn agg_specs(specs: List[Text]) -> Result[List[AggSpec], StdError]`
  Reads `"column:function"` and the named form `"total=column:function"`.
- `fn grouped_agg(grouped: Grouped, specs: List[Text]) -> Result[Frame, StdError]`
  Aggregates each group. A spec is `"column:function"` or `"name=column:function"`; the functions are those of `frame_group` plus `prod`, `sem`, `skew`, `kurt`, `q0.25` (a quantile, linear interpolation), `any`, `all`, `idxmin`, `idxmax` (the index label, or the row position when the
- `fn frame_group_with(frame: Frame, keys: List[Text], aggregations: List[Text], options: GroupOptions) -> Result[Frame, StdError]`
  `groupby(...).agg(...)` in one call, with options.
- `fn frame_groupby_agg(frame: Frame, keys: List[Text], aggregations: List[Text]) -> Result[Frame, StdError]`
  `groupby(...).agg(...)` with pandas' defaults.
- `fn grouped_quantile(grouped: Grouped, name: Text, q: Float64, interpolation: Text) -> Result[Frame, StdError]`
  A quantile of one column of each group, with any of numpy's interpolation rules.
- `fn grouped_agg_scalar(grouped: Grouped, name: Text, f: fn(Column) -> Scalar) -> Result[Frame, StdError]`
  Aggregates one column per group with a function of the group's column: `f64`, `i64`, `text` and scalar results (`agg(func)`).
- `fn grouped_agg_f64(grouped: Grouped, name: Text, f: fn(Column) -> Float64) -> Result[Frame, StdError]`
- `fn grouped_agg_i64(grouped: Grouped, name: Text, f: fn(Column) -> Int) -> Result[Frame, StdError]`
- `fn grouped_agg_text(grouped: Grouped, name: Text, f: fn(Column) -> Text) -> Result[Frame, StdError]`
- `fn grouped_agg_frame(grouped: Grouped, f: fn(Frame) -> Map[Text, Scalar]) -> Result[Frame, StdError]`
  Aggregation by a function of the whole group frame returning a column-name-to-scalar map (`groupby().agg(func)` where `func` reads several columns). The first group's map fixes the column names and their order; a later group missing a name gets a missing value.
- `fn column_levels(column: Column) -> List[Text]`
  The labels of a column's levels (`("a", "min")` is `["a", "min"]`); the column's name when it has none. The flat name stays the column's name.
- `fn column_with_levels(column: Column, levels: List[Text]) -> Column`
- `fn grouped_transform(grouped: Grouped, spec: Text) -> Result[Column, StdError]`
  `groupby().transform("column:function")`: the aggregate of each row's group, in the source frame's row order (missing for a row with no group), named as the column.
- `fn grouped_transform_fn(grouped: Grouped, name: Text, f: fn(Column) -> Result[Column, StdError]) -> Result[Column, StdError]`
  `groupby().transform(func)`: `f` maps each group's column to a column of the same length (or of one row, which repeats); the results go back to the source rows in their original order.
- `fn grouped_filter(grouped: Grouped, f: fn(Frame) -> Bool) -> Result[Frame, StdError]`
  `groupby().filter(f)`: the rows (original order, index kept) of the groups for which `f` is true.
- `fn grouped_apply(grouped: Grouped, f: fn(Frame) -> Result[Frame, StdError]) -> Result[Frame, StdError]`
  `groupby().apply(f)` (pandas 3: the group frame passed to `f` has no key columns): the results are stacked in group order; with the `group_keys` option the key columns come first and the result is indexed by them.
- `fn grouped_cumulative(grouped: Grouped, name: Text, how: Text) -> Result[Column, StdError]`
  `groupby().cumsum()`, `cumprod()`, `cummax()` and `cummin()` of one column, in the source rows' order; a missing value stays missing and does not break the running value.
- `fn grouped_cumcount(grouped: Grouped, ascending: Bool) -> Column`
  `groupby().cumcount(ascending)`: 0, 1, 2, ... within each group (reversed when not ascending).
- `fn grouped_ngroup(grouped: Grouped) -> Column`
  `groupby().ngroup()`: the number of each row's group (missing for a row with no group).
- `fn grouped_head(grouped: Grouped, n: Int) -> Frame`
  `groupby().head(n)`: the first `n` rows of each group, in the original row order, index kept.
- `fn grouped_tail(grouped: Grouped, n: Int) -> Frame`
  `groupby().tail(n)`: the last `n` rows of each group.
- `fn grouped_nth(grouped: Grouped, n: Int) -> Frame`
  `groupby().nth(n)`: row `n` of each group (negative counts from the end); groups too short give no row.
- `fn grouped_shift(grouped: Grouped, name: Text, periods: Int) -> Result[Column, StdError]`
  `groupby().shift(periods)`: each group's column moved down `periods` rows (up when negative).
- `fn grouped_diff(grouped: Grouped, name: Text, periods: Int) -> Result[Column, StdError]`
  `groupby().diff(periods)`: the change from `periods` rows earlier within the group, as floats.
- `fn grouped_pct_change(grouped: Grouped, name: Text, periods: Int) -> Result[Column, StdError]`
  `groupby().pct_change(periods)`: the relative change from `periods` rows earlier; a change from 0 is missing (Guion floats cannot be infinite).
- `fn grouped_ffill(grouped: Grouped, name: Text) -> Result[Column, StdError]`
  `groupby().ffill()` and `bfill()`: missing values filled from the previous (next) present value of the same group.
- `fn grouped_bfill(grouped: Grouped, name: Text) -> Result[Column, StdError]`
- `fn grouped_rank(grouped: Grouped, name: Text, options: RankOptions) -> Result[Column, StdError]`
  `groupby().rank(...)`: the rank of each value within its group.
- `fn grouped_size(grouped: Grouped) -> Result[Frame, StdError]`
  `groupby().size()`: the number of rows of each group, with the keys.
- `fn grouped_describe(grouped: Grouped, name: Text) -> Result[Frame, StdError]`
  `groupby().describe()` of one numeric column: count, mean, std, min, 25%, 50%, 75% and max.
- `fn grouped_value_counts(grouped: Grouped, names: List[Text], options: ValueCountsOptions) -> Result[Frame, StdError]`
  `groupby(keys)[names].value_counts(...)`: how often each combination of `names` occurs in each group, as a `count` column (or `proportion` with `normalize`), groups in key order and the combinations by count (descending unless `ascending`, ties by first appearance) when `sort`.
- `fn grouped_corr(grouped: Grouped, names: List[Text], method: Text) -> Result[Frame, StdError]`
  `groupby().corr(method)` of the numeric columns `names`: for each group a block of rows, one per column (the `column` column), holding the correlation with every column. `method` is `pearson`, `spearman` or `kendall`; pairs with a missing value are left out.
- `fn grouped_cov(grouped: Grouped, names: List[Text]) -> Result[Frame, StdError]`
  `groupby().cov()`: the covariance matrix of each group (divisor n - 1).
- `fn sample_positions(count: Int, n: Int, replace: Bool, seed: Int) -> Result[Array[i64], StdError]`
  `n` distinct positions out of `count`, drawn with SplitMix64 (a partial Fisher-Yates shuffle), or `n` positions with replacement; in ascending order. Results differ from numpy's generator.
- `fn grouped_sample(grouped: Grouped, n: Int, seed: Int) -> Result[Frame, StdError]`
  `groupby().sample(n)`: `n` rows of each group (all of a smaller group when `replace` is false and `n` is larger is `E_FRAME_VALUE`, as pandas), in the original row order.
- `fn frame_groupby_columns(frame: Frame, keys: List[Column]) -> Result[Grouped, StdError]`
  `groupby(Series)`: groups by key columns that need not be columns of the frame. A key column whose name is a different column of the frame is `E_FRAME_COLUMN`.
- `fn frame_groupby_index(frame: Frame, levels: List[Text]) -> Result[Grouped, StdError]`
  `groupby(level=...)`: groups by index levels (all of them when `levels` is empty).
- `fn frame_groupby_time(frame: Frame, name: Text, freq: Text, options: GroupOptions) -> Result[Grouped, StdError]`
  `groupby(pd.Grouper(key, freq))`: groups the timestamp column `name` into periods of `freq` (`D`, `W`, `M`, `Q`, `Y` or the clock frequencies `h`, `min`, `s`, `ms`, `us`); each group is labelled by the start of its period.
- `fn frame_nlargest(frame: Frame, n: Int, names: List[Text], keep: Text) -> Result[Frame, StdError]`
  `nlargest(n, columns, keep)`: the `n` rows with the largest values of `names` (the first name decides, ties go to the next), largest first, index kept. Rows with a missing value in `names` are left out. `keep` is `first` (ties by position), `last` (later rows first) or `all` (every
- `fn frame_nsmallest(frame: Frame, n: Int, names: List[Text], keep: Text) -> Result[Frame, StdError]`
- `fn column_nlargest(column: Column, n: Int, keep: Text) -> Result[Column, StdError]`
  `Series.nlargest(n, keep)` and `nsmallest`.
- `fn column_nsmallest(column: Column, n: Int, keep: Text) -> Result[Column, StdError]`

### Index operations and frame attributes (`index.gu`)

- `fn frame_set_index(frame: Frame, names: List[Text]) -> Result[Frame, StdError]`
  `DataFrame.set_index(names)`: the columns `names` become the index (in front of the others).
- `fn frame_set_index_with(frame: Frame, names: List[Text], append: Bool, verify: Bool) -> Result[Frame, StdError]`
  `set_index(names, append, verify_integrity)`: `append` keeps the current index levels and adds `names`; `verify` makes a duplicate label `E_FRAME_INDEX`.
- `fn frame_reset_index(frame: Frame) -> Result[Frame, StdError]`
  `reset_index()`: the index levels become ordinary columns, the rows are positions again. A frame with no index gets an `index` column of 0..n (`level_0` when `index` is taken).
- `fn frame_reset_index_drop(frame: Frame, levels: List[Text]) -> Result[Frame, StdError]`
  `reset_index(drop=True)` of the levels `levels` (every level when empty): the columns go.
- `fn frame_reset_index_with(frame: Frame, levels: List[Text], drop: Bool) -> Result[Frame, StdError]`
  `reset_index(level=levels, drop=drop)`: the named levels (all when empty) leave the index; with `drop` their columns are removed, otherwise they stay as columns. Levels left stay the index.
- `fn frame_index_levels(frame: Frame) -> Int`
  The number of index levels.
- `fn frame_index_level(frame: Frame, level: Text) -> Result[Column, StdError]`
  `get_level_values(level)`: the labels of one level as a column (the first level for "").
- `fn frame_drop_level(frame: Frame, level: Text) -> Result[Frame, StdError]`
  `droplevel(level)`: removes the level (and its column) from the index.
- `fn frame_reorder_levels(frame: Frame, order: List[Text]) -> Result[Frame, StdError]`
  `reorder_levels(order)`: the index levels in the order given (every level exactly once).
- `fn frame_swap_levels(frame: Frame, a: Text, b: Text) -> Result[Frame, StdError]`
  `swaplevel(a, b)`: two index levels trade places.
- `fn frame_rename_index(frame: Frame, old: Text, new: Text) -> Result[Frame, StdError]`
  `rename_axis` / `Index.set_names`: renames one level (or any column).
- `fn frame_from_product(columns: List[Column]) -> Result[Frame, StdError]`
  `MultiIndex.from_product`: every combination of the columns' values, the first column varying slowest, as a frame whose index is those columns.
- `fn frame_sort_index(frame: Frame, ascending: List[Bool]) -> Result[Frame, StdError]`
  `sort_index(ascending)`: sorts by the index levels, one direction each (missing labels last).
- `fn frame_sort_index_with(frame: Frame, ascending: List[Bool], options: SortOptions) -> Result[Frame, StdError]`
- `fn frame_loc(frame: Frame, labels: List[Scalar]) -> Result[Frame, StdError]`
  `df.loc[[labels]]` on the first index level: for each label in turn, every row with it (in row order); an absent label is `E_FRAME_INDEX`.
- `fn frame_loc_tuple(frame: Frame, labels: List[Scalar]) -> Result[Frame, StdError]`
  `df.loc[a, b, ...]` on a MultiIndex: the rows whose leading levels equal `labels` (a partial key gives every row under it).
- `fn frame_loc_range(frame: Frame, low: Scalar, high: Scalar) -> Result[Frame, StdError]`
  `df.loc[low:high]` on a sorted first index level: the rows from the first label not below `low` to the last not above `high`, both ends included. A missing `low` or `high` leaves that end open. An unsorted index with a bound not in it is `E_FRAME_INDEX`.
- `fn frame_loc_date(frame: Frame, text: Text) -> Result[Frame, StdError]`
  `df.loc["2024-03"]` on a timestamp index: the rows whose label falls in the year, month, day, hour or minute named by a partial date (`2024`, `2024-03`, `2024-03-05`, `2024-03-05T10`, `2024-03-05T10:30`).
- `fn frame_iloc(frame: Frame, rows: List[Int]) -> Result[Frame, StdError]`
  `df.iloc[[rows]]`: rows by position, in the order given; a negative position counts from the end, one out of range is `E_FRAME_INDEX`.
- `fn frame_slice_step(frame: Frame, start: Int, end: Int, step: Int) -> Result[Frame, StdError]`
  `df.iloc[start:end:step]` with Python's slice rules: negative bounds count from the end, bounds are clamped, a negative step walks backwards (use `-1` and `-(rows + 1)` to open both ends). A step of 0 is `E_FRAME_VALUE`.
- `fn frame_slice_open(frame: Frame, start: Option[Int], end: Option[Int], step: Int) -> Result[Frame, StdError]`
  `df.iloc[start:end:step]` with open ends: `None` leaves an end open.
- `fn frame_filter_column(frame: Frame, mask: Column) -> Result[Frame, StdError]`
  `df[mask]` where `mask` is a nullable `bool` column: a missing entry selects nothing.
- `fn frame_xs(frame: Frame, key: Scalar, level: Text, drop: Bool) -> Result[Frame, StdError]`
  `df.xs(key, level, drop_level)`: the rows whose index level `level` ("" for the first) is `key`; `drop` removes that level from the index (and the column).
- `fn column_union(a: Column, b: Column) -> Result[Column, StdError]`
  `Index.union(other)`: the values of both, sorted; a value repeated in one of them is repeated as often as it is in the one with more (pandas' multiset union).
- `fn column_intersection(a: Column, b: Column) -> Result[Column, StdError]`
  `Index.intersection(other)`: the distinct values of `a` that are also in `b`, in `a`'s order.
- `fn column_difference(a: Column, b: Column) -> Result[Column, StdError]`
  `Index.difference(other)`: the distinct values of `a` not in `b`, sorted.
- `fn column_symmetric_difference(a: Column, b: Column) -> Result[Column, StdError]`
  `Index.symmetric_difference(other)`: the values in exactly one of the two, sorted.
- `fn column_get_indexer(column: Column, targets: Column) -> Result[Array[i64], StdError]`
  `Index.get_indexer(targets)`: the position in `column` of each target, -1 for one that is absent. `column` must have no duplicate values (`E_FRAME_INDEX`).
- `fn column_position(column: Column, label: Scalar) -> Result[Option[Int], StdError]`
  `Index.get_loc(label)`: the position of the label, `None` when absent (the first when repeated).
- `fn column_first_valid(column: Column) -> Option[Int]`
  `first_valid_index` and `last_valid_index`: the position of the first and last present value.
- `fn column_last_valid(column: Column) -> Option[Int]`
- `fn frame_truncate(frame: Frame, before: Scalar, after: Scalar) -> Result[Frame, StdError]`
  `df.truncate(before, after)` on a sorted first index level; a missing bound leaves that end open.
- `record ReindexOptions`
  How `frame_reindex_with` fills a label the index lacks: `method` is "" (leave missing), `ffill` (the previous label's row), `bfill` (the next) or `nearest`; `fill_value` replaces what is still missing when `has_fill`; `limit` caps the rows filled in a row from one source row
- `fn reindex_options() -> ReindexOptions`
- `fn reindex_with_method(options: ReindexOptions, value: Text) -> ReindexOptions`
- `fn reindex_with_fill_value(options: ReindexOptions, value: Scalar) -> ReindexOptions`
- `fn reindex_with_limit(options: ReindexOptions, value: Int) -> ReindexOptions`
- `fn reindex_with_tolerance(options: ReindexOptions, value: Float64) -> ReindexOptions`
- `fn frame_reindex(frame: Frame, labels: Column) -> Result[Frame, StdError]`
  `df.reindex(labels)` on a single-level index: the rows whose label is in `labels`, in that order; a label the index lacks gives a row of missing values. A repeated label in the index is `E_FRAME_INDEX`.
- `fn frame_reindex_with(frame: Frame, labels: Column, options: ReindexOptions) -> Result[Frame, StdError]`
- `fn frame_reindex_like(frame: Frame, other: Frame) -> Result[Frame, StdError]`
  `df.reindex_like(other)`: reindexes to the labels of the other frame's index.
- `fn frame_reindex_columns(frame: Frame, names: List[Text]) -> Result[Frame, StdError]`
  `df.reindex(columns=names)`: exactly these columns in this order (the index kept); a name the frame lacks is an all-missing `f64` column.
- `record Aligned`
  The two frames aligned on index and columns.
- `fn frame_align(a: Frame, b: Frame, join: Text) -> Result[Aligned, StdError]`
  `df.align(other, join)` with `join` `outer`, `inner`, `left` or `right`: both frames get the same index (the union, intersection, or one side's labels; sorted when they differ) and the same columns; a row or column one lacks is missing.
- `fn frame_select_like(frame: Frame, text: Text) -> Result[Frame, StdError]`
  `df.filter(like=text, axis=1)`: the columns whose name contains `text` (the index kept).
- `fn frame_select_regex(frame: Frame, pattern: Text) -> Result[Frame, StdError]`
  `df.filter(regex=pattern, axis=1)`: the columns whose name matches the regular expression.
- `fn frame_filter_index_like(frame: Frame, text: Text) -> Result[Frame, StdError]`
  `df.filter(like=text, axis=0)`: the rows whose (first-level) index label contains `text`.
- `fn frame_filter_index_regex(frame: Frame, pattern: Text) -> Result[Frame, StdError]`
  `df.filter(regex=pattern, axis=0)`: the rows whose index label matches.
- `fn frame_insert(frame: Frame, position: Int, column: Column) -> Result[Frame, StdError]`
  `df.insert(loc, column)`: the column at `position` among the data columns (after the index).
- `record Popped`
- `fn frame_pop(frame: Frame, name: Text) -> Result[Popped, StdError]`
  `df.pop(name)`: the frame without the column, and the column.
- `fn frame_add_prefix(frame: Frame, text: Text) -> Result[Frame, StdError]`
  `add_prefix(text)`: every data column's name gets the prefix (index levels keep theirs).
- `fn frame_add_suffix(frame: Frame, text: Text) -> Result[Frame, StdError]`
- `fn frame_rename_with(frame: Frame, f: fn(Text) -> Text) -> Result[Frame, StdError]`
  `rename(columns=function)`: each data column's name through `f`.
- `fn frame_rename_map(frame: Frame, mapping: Map[Text, Text]) -> Result[Frame, StdError]`
  `rename(columns=mapping)`: names in the mapping change, others stay; a clash is `E_FRAME_COLUMN`.
- `fn frame_set_names(frame: Frame, names: List[Text]) -> Result[Frame, StdError]`
  `set_axis(names, axis=1)`: new names for the data columns, by position.
- `fn column_where(column: Column, mask: Column, other: Scalar) -> Result[Column, StdError]`
  `Series.where(cond, other)`: keeps the values where `mask` is true and puts `other` where it is false or missing. The result takes the common kind (`i64` with an `f64` gives `f64`; unrelated kinds give `json`).
- `fn column_where_column(column: Column, mask: Column, other: Column) -> Result[Column, StdError]`
  `where` with a column of replacements (the same length).
- `fn column_mask(column: Column, mask: Column, other: Scalar) -> Result[Column, StdError]`
  `Series.mask(cond, other)`: puts `other` where `mask` is true, keeps the values elsewhere.
- `fn column_mask_column(column: Column, mask: Column, other: Column) -> Result[Column, StdError]`
- `fn frame_where(frame: Frame, masks: Frame, other: Scalar) -> Result[Frame, StdError]`
  `DataFrame.where(cond, other)`: `masks` has a `bool` column for each data column (same names); a column with no mask column is unchanged.
- `fn frame_mask(frame: Frame, masks: Frame, other: Scalar) -> Result[Frame, StdError]`
- `fn frame_set_where(frame: Frame, mask: Column, name: Text, value: Scalar) -> Result[Frame, StdError]`
  `df.loc[mask, name] = value`: the column with `value` where `mask` is true (a missing mask entry is `E_FRAME_VALUE`). A column that does not exist is created, missing elsewhere.
- `fn frame_assign_column_where(frame: Frame, mask: Column, name: Text, values: Column) -> Result[Frame, StdError]`
  `df.loc[mask, name] = values`: `values` has one row for every row of the frame (its value is used where `mask` is true) or one row for every true entry of the mask, in order.
- `fn column_isin(column: Column, values: List[Scalar]) -> Result[Array[bool], StdError]`
  `Series.isin(values)` for every kind: true for a row equal to one of the values (a missing value in the list matches the missing rows).
- `fn column_isin_column(column: Column, values: Column) -> Result[Array[bool], StdError]`
  `Series.isin(other_column)`.
- `fn frame_isin(frame: Frame, values: Map[Text, List[Scalar]]) -> Result[Frame, StdError]`
  `DataFrame.isin(dict)`: a `bool` column for every column of the frame; a column not in the map is all false. The index columns are kept.
- `record SampleOptions`
  `DataFrame.sample` options: `n` rows or the fraction `frac` of them (-1 and -1.0 leave one unset; exactly one must be set), `replace`, `weights` the name of a column of weights ("" for equal), `seed`, `ignore_index`.
- `fn sample_options() -> SampleOptions`
- `fn sample_with_n(options: SampleOptions, value: Int) -> SampleOptions`
- `fn sample_with_frac(options: SampleOptions, value: Float64) -> SampleOptions`
- `fn sample_with_replace(options: SampleOptions, value: Bool) -> SampleOptions`
- `fn sample_with_weights(options: SampleOptions, value: Text) -> SampleOptions`
- `fn sample_with_seed(options: SampleOptions, value: Int) -> SampleOptions`
- `fn sample_with_ignore_index(options: SampleOptions, value: Bool) -> SampleOptions`
- `fn frame_sample(frame: Frame, n: Int, seed: Int) -> Result[Frame, StdError]`
  `df.sample(n=n, random_state=seed)`: `n` rows without replacement, in a random order. The generator is SplitMix64, so the rows differ from numpy's.
- `fn frame_sample_with(frame: Frame, options: SampleOptions) -> Result[Frame, StdError]`
  `df.sample(...)` with options. Unweighted draws are returned in the order drawn.

### Merge, join, concat, asof, ordered and compare (`join.gu`)

- `fn frame_merge(left: Frame, right: Frame, options: JoinOptions) -> Result[Frame, StdError]`
  Joins `right` onto `left` as `pandas.merge` does. `options.how` is `inner`, `left`, `right`, `outer` (rows sorted by key, as pandas), `cross`, `left_anti` or `right_anti` (the rows that have no match, with only their own side's columns). The keys are `on` (the same names in both),
- `fn frame_cross_join(left: Frame, right: Frame, suffix_right: Text) -> Result[Frame, StdError]`
  `merge(how="cross")` with the suffix for right columns whose names the left has (`_x`, `_y` in pandas; `frame_join` passes `_right`).
- `fn frame_semi_join(left: Frame, right: Frame, keys: List[Text]) -> Result[Frame, StdError]`
  A semi join: the left rows that have a match in `right` on `keys`, once each, in the left order.
- `fn frame_join_index(left: Frame, others: List[Frame], how: Text) -> Result[Frame, StdError]`
  `left.join([others], how=how)`: joins on the index, one frame after another. Overlapping column names are `E_FRAME_COLUMN` (pandas' "columns overlap"); see `frame_join_index_with`.
- `fn frame_join_index_with(left: Frame, others: List[Frame], how: Text, suffix_left: Text, suffix_right: Text) -> Result[Frame, StdError]`
- `fn frame_join_on(left: Frame, right: Frame, on: List[Text], how: Text) -> Result[Frame, StdError]`
  `left.join(right, on=names, how=how)`: the left columns `on` are looked up in the right frame's index; the result keeps the left frame's index.
- `fn frame_merge_asof(left: Frame, right: Frame, options: AsofOptions) -> Result[Frame, StdError]`
  `pd.merge_asof`: for each left row the right row (in the same `by` group) whose key is the nearest at or before (`backward`), at or after (`forward`) or closest to (`nearest`, ties going backward) the left key, within `tolerance` (in the key's units, microseconds for timestamps)
- `fn frame_merge_ordered(left: Frame, right: Frame, options: OrderedOptions) -> Result[Frame, StdError]`
  `pd.merge_ordered`: an outer (or `inner`, `left`, `right`) merge on the sorted keys `on`, rows in key order; `fill_method` `ffill` fills each column's gaps from the row above. With `left_by` (or `right_by`) the merge is made for each group of that side separately, groups in
- `fn frame_concat_with(inputs: List[Frame], options: ConcatOptions) -> Result[Frame, StdError]`
  `pd.concat(frames, axis, join, ignore_index, keys, names, verify_integrity, sort)`. Axis 0 stacks the frames: `join` `outer` keeps every column (missing where a frame lacks it, kinds made common), `inner` only the columns all have, `sort` orders the columns by name; the index is kept when
- `fn frame_concat_columns(frames: List[Frame]) -> Result[Frame, StdError]`
  `pd.concat(frames, axis=1)`: the frames side by side, aligned on a single-level index (the union of the labels in order of appearance), or by position when they have none. A column name in two frames is `E_FRAME_COLUMN`.
- `record CompareOptions`
  `DataFrame.compare` options: `align_axis` 1 puts each column's two versions side by side as `column_self` and `column_other` (named by `self_name` and `other_name`), 0 puts them in rows under a `level_1`; `keep_shape` keeps rows and columns with no difference; `keep_equal` shows
- `fn compare_options() -> CompareOptions`
- `fn compare_with_align_axis(options: CompareOptions, value: Int) -> CompareOptions`
- `fn compare_with_keep_shape(options: CompareOptions, value: Bool) -> CompareOptions`
- `fn compare_with_keep_equal(options: CompareOptions, value: Bool) -> CompareOptions`
- `fn compare_with_names(options: CompareOptions, self_name: Text, other_name: Text) -> CompareOptions`
- `fn frame_compare_with(a: Frame, b: Frame, options: CompareOptions) -> Result[Frame, StdError]`
  `a.compare(b, ...)`: the cells that differ between two identically labelled frames, as a frame of the rows and columns that have a difference (see `CompareOptions`). Frames with different columns or row counts are `E_FRAME_SHAPE`.
- `fn frame_compare(a: Frame, b: Frame) -> Result[Frame, StdError]`
  `a.compare(b)` with the defaults.

### Reshape: pivot, stack, explode, crosstab, dummies, cut (`reshape.gu`)

- `fn frame_duplicated(frame: Frame, subset: List[Text], keep: Text) -> Result[Array[bool], StdError]`
  `DataFrame.duplicated(subset, keep)`: true for each row that repeats an earlier row (`keep` `first`), a later row (`last`), or any other row (`none`, pandas' `keep=False`) on the `subset` columns (every column when empty). A missing value equals another missing value. Date, time,
- `fn frame_drop_duplicates_with(frame: Frame, subset: List[Text], keep: Text) -> Result[Frame, StdError]`
  `drop_duplicates(subset, keep)`: the rows `frame_duplicated` does not flag.
- `fn frame_value_counts(frame: Frame, names: List[Text], options: ValueCountsOptions) -> Result[Frame, StdError]`
  `DataFrame.value_counts(subset, normalize, sort, ascending, dropna)`: one row for each distinct combination of the `names` columns with a `count` column (`proportion` when `normalize`), sorted by count (descending unless `ascending`, ties in first-appearance order) when `sort`, otherwise in
- `fn frame_transpose(frame: Frame) -> Result[Frame, StdError]`
  `DataFrame.T`: the columns become rows. The first column, `index`, holds the old column names and is the index; the other columns are named by the text of the old index labels (`0`, `1`, ... when the frame has no index; several levels join with `_`). The columns are brought to one kind first
- `fn frame_melt_full(frame: Frame, id_vars: List[Text], value_vars: List[Text], var_name: Text, value_name: Text, col_level: Int, ignore_index: Bool) -> Result[Frame, StdError]`
  `melt(id_vars, value_vars, var_name, value_name, col_level, ignore_index)`: like `frame_melt`, with the result columns named `var_name` and `value_name`, value columns of unrelated kinds brought to their common kind (`json` when they have none), `col_level` (when 0 or more) naming the level of
- `fn frame_melt_with(frame: Frame, id_vars: List[Text], value_vars: List[Text], var_name: Text, value_name: Text) -> Result[Frame, StdError]`
  `melt(id_vars, value_vars, var_name, value_name)`, the index dropped.
- `fn frame_pivot_multi(frame: Frame, index: List[Text], columns: List[Text], values: List[Text]) -> Result[Frame, StdError]`
  `pivot` with several index and column keys and values; a missing label is a label (`NA`, last). The index keys come first as columns (and are the index); a wide column is named by the text of its column labels joined with `_`, with the value's name first when `values` has several. Two
- `fn frame_pivot_table(frame: Frame, index: List[Text], columns: List[Text], values: List[Text], aggs: List[Text]) -> Result[Frame, StdError]`
  `pivot_table(values, index, columns, aggfunc)` with the defaults of `pivot_options()`.
- `fn frame_pivot_table_with(source: Frame, index: List[Text], columns: List[Text], values: List[Text], aggs: List[Text], options: PivotOptions) -> Result[Frame, StdError]`
  `pivot_table(values, index, columns, aggfunc, fill_value, margins, margins_name, dropna, observed, sort)`: groups by `index` and `columns`, aggregates each of `values` with each of `aggs` (the names of `grouped_agg`; `mean` when empty; every column that is not a key when `values` is
- `fn frame_column_levels(frame: Frame) -> List[List[Text]]`
  The labels of each column's levels (`column_levels`), in column order, index columns left out.
- `fn frame_with_column_levels(frame: Frame, levels: List[List[Text]]) -> Result[Frame, StdError]`
  Gives the data columns, in order, the level labels `levels` (one list of labels for each column).
- `fn frame_flatten_columns(frame: Frame, sep: Text) -> Result[Frame, StdError]`
  Names every column by its level labels joined with `sep` (`("a", "min")` becomes `a_min`); the levels are dropped, as pandas' `columns.to_flat_index()` then join. Index columns keep their names.
- `fn frame_select_level(frame: Frame, level: Int, label: Text) -> Result[Frame, StdError]`
  `df.xs(label, level=level, axis=1)`: the columns whose labels at `level` are `label`, named by their other labels joined with `_` (and keeping them as levels); the index columns stay.
- `fn column_explode(column: Column) -> Result[Column, StdError]`
  `Series.explode()`: the elements of each list as one row each; an empty or missing list gives one missing row. The result is as long as the elements plus the empty lists.
- `fn frame_explode(frame: Frame, names: List[Text]) -> Result[Frame, StdError]`
  `DataFrame.explode(names)`: each element of the list columns `names` becomes a row, the other columns repeating; an empty or missing list gives one row with a missing value. Several columns are exploded together and must have the same number of elements in each row (`E_FRAME_SHAPE`). The
- `fn frame_explode_with(frame: Frame, names: List[Text], ignore_index: Bool) -> Result[Frame, StdError]`
- `fn frame_unstack(frame: Frame, level: Text, fill: Option[Scalar]) -> Result[Frame, StdError]`
  `unstack(level, fill_value)`: moves the index level `level` (the last one when empty) into the columns. The other levels stay the index, sorted; each data column is repeated for every label of the level, named `column_label` with both as levels, labels sorted. A combination with no
- `fn frame_unstack_last(frame: Frame) -> Result[Frame, StdError]`
  `unstack()` of the last level, leaving gaps missing.
- `fn frame_stack(frame: Frame, level: Int) -> Result[Frame, StdError]`
  `stack(level)`: moves the column labels at `level` (the last one when negative) into the index. The result has the index columns repeated for each label (or a `level_0` position when the frame has none), a column `level_N` holding the labels (N the number of index levels, at least 1)
- `record CrosstabOptions`
  `pd.crosstab` options: `values` (zero or one column of the source rows to aggregate with `aggfunc`; without it the rows are counted), `margins` and `margins_name`, `normalize` (`all`, `index`, `columns`, or empty for none) and `dropna`.
- `fn crosstab_options() -> CrosstabOptions`
- `fn crosstab_with_values(options: CrosstabOptions, values: Column, aggfunc: Text) -> CrosstabOptions`
- `fn crosstab_with_margins(options: CrosstabOptions, value: Bool) -> CrosstabOptions`
- `fn crosstab_with_margins_name(options: CrosstabOptions, value: Text) -> CrosstabOptions`
- `fn crosstab_with_normalize(options: CrosstabOptions, value: Text) -> CrosstabOptions`
- `fn crosstab_with_dropna(options: CrosstabOptions, value: Bool) -> CrosstabOptions`
- `fn frame_crosstab(index: List[Column], columns: List[Column], options: CrosstabOptions) -> Result[Frame, StdError]`
  `pd.crosstab(index, columns, values, aggfunc, margins, normalize)`: a table of how often (or the `aggfunc` of `values`) each combination of the `index` columns' and `columns` columns' values occurs, rows and columns sorted. The index columns come first (and are the index); the table's
- `record DummiesOptions`
  `get_dummies` options: `prefix` (one per encoded column, the column's name when empty or short), `prefix_sep`, `dummy_na` (a column for the missing values, named `prefix` `sep` `nan`) and `drop_first` (leave out the first category).
- `fn dummies_options() -> DummiesOptions`
- `fn dummies_with_prefix(options: DummiesOptions, value: List[Text]) -> DummiesOptions`
- `fn dummies_with_prefix_sep(options: DummiesOptions, value: Text) -> DummiesOptions`
- `fn dummies_with_dummy_na(options: DummiesOptions, value: Bool) -> DummiesOptions`
- `fn dummies_with_drop_first(options: DummiesOptions, value: Bool) -> DummiesOptions`
- `fn column_dummies_with(column: Column, prefix: Text, options: DummiesOptions) -> Result[List[Column], StdError]`
  The indicator columns of one column: one bool column for each category (sorted; a category kind's own order), named `prefix` `sep` category, true where the row has it and false for a missing value. With `drop_first` the first category is left out, with `dummy_na` a final column marks
- `fn column_dummies(column: Column, prefix: Text) -> Result[Frame, StdError]`
  `pd.get_dummies(series, prefix=prefix)` with the default options (`dummies_options()`), as a frame.
- `fn frame_dummies(frame: Frame, names: List[Text], options: DummiesOptions) -> Result[Frame, StdError]`
  `pd.get_dummies(frame, columns=names, ...)`: the columns that are not encoded come first, then the indicator columns of each named column in turn (`names` empty encodes every text and category column). The encoded columns are removed.
- `fn frame_from_dummies(frame: Frame, sep: Text, default_category: Text) -> Result[Frame, StdError]`
  `pd.from_dummies(frame, sep, default_category)`: the inverse of `frame_dummies`. Columns named `prefix` `sep` category are grouped by prefix (first appearance) into one text column named `prefix` holding the category of the true cell. A row with none true takes `default_category`
- `fn frame_wide_to_long(frame: Frame, stubnames: List[Text], i: List[Text], j: Text, sep: Text, suffix_pattern: Text) -> Result[Frame, StdError]`
  `pd.wide_to_long(frame, stubnames, i, j, sep, suffix)`: columns named `stub` `sep` suffix (the suffix matching the regular expression `suffix_pattern`, `\d+` when empty) become rows: one block of rows for each suffix (in order of first appearance), each holding the `i` columns, a column `j` with
- `fn frame_lreshape_with(frame: Frame, groups: Map[Text, List[Text]], dropna: Bool) -> Result[Frame, StdError]`
  `pd.lreshape(frame, groups)`: each group names the wide columns that become one long column (the key); the columns in no group repeat for every position of the groups, which must all have the same length. The result has the columns in no group, then the group columns in key order (a
- `fn frame_lreshape(frame: Frame, groups: Map[Text, List[Text]]) -> Result[Frame, StdError]`
- `record CutOptions`
  `pd.cut` and `pd.qcut` options: `right` (the intervals are open on the left and closed on the right), `include_lowest` (the first interval also holds its left end), `labels` (names for the bins; empty gives interval texts), `codes_only` (return the bin number, pandas' `labels=False`),
- `fn cut_options() -> CutOptions`
- `fn cut_with_right(options: CutOptions, value: Bool) -> CutOptions`
- `fn cut_with_include_lowest(options: CutOptions, value: Bool) -> CutOptions`
- `fn cut_with_labels(options: CutOptions, value: List[Text]) -> CutOptions`
- `fn cut_with_codes_only(options: CutOptions, value: Bool) -> CutOptions`
- `fn cut_with_precision(options: CutOptions, value: Int) -> CutOptions`
- `fn cut_with_ordered(options: CutOptions, value: Bool) -> CutOptions`
- `fn cut_with_duplicates(options: CutOptions, value: Text) -> CutOptions`
- `fn column_cut_with(column: Column, edges: List[Float64], options: CutOptions) -> Result[Column, StdError]`
  `pd.cut(column, edges, ...)`: puts each value in the bin between consecutive `edges` (open on the left, closed on the right unless `right` is false), as a `category` column whose categories are the bins, named `(0.0, 2.0]` as pandas, or the given `labels`. A value outside the bins, or missing,
- `fn column_cut(column: Column, edges: List[Float64]) -> Result[Column, StdError]`
- `fn column_cut_bins(column: Column, bins: Int) -> Result[List[Float64], StdError]`
  The edges `column_cut_n(column, bins)` uses: `bins` equal-width bins over the range of the data, the outer edge widened by 0.1% of the range (pandas' rule), a constant column widened on both sides.
- `fn column_cut_n_with(column: Column, bins: Int, options: CutOptions) -> Result[Column, StdError]`
  `pd.cut(column, bins)` with a number of equal-width bins.
- `fn column_cut_n(column: Column, bins: Int) -> Result[Column, StdError]`
- `fn column_cut_interval(column: Column, edges: List[Float64], right: Bool) -> Result[Column, StdError]`
  `pd.cut(column, edges)` as an `interval` column (the bin's two ends) rather than a category.
- `fn column_qcut_bins(column: Column, probabilities: List[Float64]) -> Result[List[Float64], StdError]`
  The edges `column_qcut_with(column, probabilities, ...)` uses: the data's quantiles (linear interpolation) at each probability.
- `fn column_qcut_with(column: Column, probabilities: List[Float64], options: CutOptions) -> Result[Column, StdError]`
  `pd.qcut(column, probabilities, ...)`: like `column_cut_with` with the quantiles as edges and the first bin holding its left end. Repeated quantile edges are `E_FRAME_VALUE`, or dropped when `options.duplicates` is `drop`.
- `fn column_qcut(column: Column, q: Int) -> Result[Column, StdError]`
  `pd.qcut(column, q)` with `q` equal-probability bins.

### Map, apply, pipe, assign, agg and transform (`apply.gu`)

- `fn column_map_scalar_with(column: Column, f: fn(Scalar) -> Scalar, ignore_missing: Bool) -> Result[Column, StdError]`
  `Series.map(f)` for any kind: `f` gets each cell as a scalar (a missing cell too unless `ignore_missing`) and returns a scalar; the result takes the common kind of the scalars returned (`i64` with `f64` gives `f64`, unrelated kinds give `json`, all missing gives `f64`).
- `fn column_map_scalar(column: Column, f: fn(Scalar) -> Scalar) -> Result[Column, StdError]`
- `fn column_map_i64_to_f64(column: Column, f: fn(Int) -> Float64) -> Result[Column, StdError]`
  Maps `f` over an `i64` column, giving a `f64` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_i64_to_bool(column: Column, f: fn(Int) -> Bool) -> Result[Column, StdError]`
  Maps `f` over an `i64` column, giving a `bool` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_i64_to_text(column: Column, f: fn(Int) -> Text) -> Result[Column, StdError]`
  Maps `f` over an `i64` column, giving a `text` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_i64_to_timestamp(column: Column, f: fn(Int) -> Instant) -> Result[Column, StdError]`
  Maps `f` over an `i64` column, giving a `timestamp` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_i64_to_json(column: Column, f: fn(Int) -> Json) -> Result[Column, StdError]`
  Maps `f` over an `i64` column, giving a `json` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_f64_to_text(column: Column, f: fn(Float64) -> Text) -> Result[Column, StdError]`
  Maps `f` over a `f64` column (an `i64` column is read as `Float64`), giving a `text` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_f64_to_timestamp(column: Column, f: fn(Float64) -> Instant) -> Result[Column, StdError]`
  Maps `f` over a `f64` column (an `i64` column is read as `Float64`), giving a `timestamp` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_f64_to_json(column: Column, f: fn(Float64) -> Json) -> Result[Column, StdError]`
  Maps `f` over a `f64` column (an `i64` column is read as `Float64`), giving a `json` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_bool_to_i64(column: Column, f: fn(Bool) -> Int) -> Result[Column, StdError]`
  Maps `f` over a `bool` column, giving a `i64` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_bool_to_f64(column: Column, f: fn(Bool) -> Float64) -> Result[Column, StdError]`
  Maps `f` over a `bool` column, giving a `f64` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_bool_to_bool(column: Column, f: fn(Bool) -> Bool) -> Result[Column, StdError]`
  Maps `f` over a `bool` column, giving a `bool` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_bool_to_text(column: Column, f: fn(Bool) -> Text) -> Result[Column, StdError]`
  Maps `f` over a `bool` column, giving a `text` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_bool_to_timestamp(column: Column, f: fn(Bool) -> Instant) -> Result[Column, StdError]`
  Maps `f` over a `bool` column, giving a `timestamp` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_bool_to_json(column: Column, f: fn(Bool) -> Json) -> Result[Column, StdError]`
  Maps `f` over a `bool` column, giving a `json` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_text_to_f64(column: Column, f: fn(Text) -> Float64) -> Result[Column, StdError]`
  Maps `f` over a `text` column, giving a `f64` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_text_to_bool(column: Column, f: fn(Text) -> Bool) -> Result[Column, StdError]`
  Maps `f` over a `text` column, giving a `bool` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_text_to_timestamp(column: Column, f: fn(Text) -> Instant) -> Result[Column, StdError]`
  Maps `f` over a `text` column, giving a `timestamp` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_text_to_json(column: Column, f: fn(Text) -> Json) -> Result[Column, StdError]`
  Maps `f` over a `text` column, giving a `json` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_timestamp_to_i64(column: Column, f: fn(Instant) -> Int) -> Result[Column, StdError]`
  Maps `f` over a `timestamp` column, giving a `i64` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_timestamp_to_f64(column: Column, f: fn(Instant) -> Float64) -> Result[Column, StdError]`
  Maps `f` over a `timestamp` column, giving a `f64` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_timestamp_to_bool(column: Column, f: fn(Instant) -> Bool) -> Result[Column, StdError]`
  Maps `f` over a `timestamp` column, giving a `bool` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_timestamp_to_text(column: Column, f: fn(Instant) -> Text) -> Result[Column, StdError]`
  Maps `f` over a `timestamp` column, giving a `text` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_timestamp_to_timestamp(column: Column, f: fn(Instant) -> Instant) -> Result[Column, StdError]`
  Maps `f` over a `timestamp` column, giving a `timestamp` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_timestamp_to_json(column: Column, f: fn(Instant) -> Json) -> Result[Column, StdError]`
  Maps `f` over a `timestamp` column, giving a `json` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_json_to_i64(column: Column, f: fn(Json) -> Int) -> Result[Column, StdError]`
  Maps `f` over a `json` column, giving a `i64` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_json_to_f64(column: Column, f: fn(Json) -> Float64) -> Result[Column, StdError]`
  Maps `f` over a `json` column, giving a `f64` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_json_to_bool(column: Column, f: fn(Json) -> Bool) -> Result[Column, StdError]`
  Maps `f` over a `json` column, giving a `bool` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_json_to_text(column: Column, f: fn(Json) -> Text) -> Result[Column, StdError]`
  Maps `f` over a `json` column, giving a `text` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_json_to_timestamp(column: Column, f: fn(Json) -> Instant) -> Result[Column, StdError]`
  Maps `f` over a `json` column, giving a `timestamp` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_json_to_json(column: Column, f: fn(Json) -> Json) -> Result[Column, StdError]`
  Maps `f` over a `json` column, giving a `json` column of the same name. A missing row stays missing and `f` is not called for it. Another kind of column is `E_FRAME_KIND`.
- `fn column_map_dict_with(column: Column, keys: List[Scalar], values: List[Scalar], ignore_missing: Bool) -> Result[Column, StdError]`
  `Series.map(dict, na_action)`: each value is replaced by the entry of `values` at the position of its key in `keys` (numbers match by value); a value with no key is missing. A missing cell looks up a missing key, unless `ignore_missing` (pandas' `na_action="ignore"`) leaves it missing.
- `fn column_map_dict(column: Column, keys: List[Scalar], values: List[Scalar]) -> Result[Column, StdError]`
- `fn column_map_column(column: Column, keys: Column, values: Column) -> Result[Column, StdError]`
  `Series.map(series)`: the lookup Series is given as its labels, `keys`, and its `values`, two columns of the same length (a column carries no index of its own here).
- `fn column_map_series(column: Column, lookup: Frame) -> Result[Column, StdError]`
  `Series.map(series)` with the lookup Series as a frame: its single-level index gives the keys and its first data column the values.
- `record FrameRow`
  One row of a frame, read by column name: what `apply(axis=1)` passes to its function.
- `fn row_position(row: FrameRow) -> Int`
  The row's position in the frame.
- `fn row_get(row: FrameRow, name: Text) -> Scalar`
  The cell of column `name` as a scalar (missing for a missing cell or an unknown column).
- `fn row_has(row: FrameRow, name: Text) -> Bool`
- `fn row_i64(row: FrameRow, name: Text) -> Option[Int]`
- `fn row_f64(row: FrameRow, name: Text) -> Option[Float64]`
- `fn row_text(row: FrameRow, name: Text) -> Option[Text]`
- `fn row_bool(row: FrameRow, name: Text) -> Option[Bool]`
- `fn row_timestamp(row: FrameRow, name: Text) -> Option[Instant]`
- `fn frame_apply_rows_scalar(frame: Frame, f: fn(FrameRow) -> Scalar) -> Result[Column, StdError]`
  `apply(f, axis=1)` giving a scalar of any kind for each row (the result column is named `apply`; kinds combine as `column_from_scalars`). `f` runs for every row, missing cells included.
- `fn frame_apply_rows_f64(frame: Frame, f: fn(FrameRow) -> Float64) -> Result[Column, StdError]`
- `fn frame_apply_rows_i64(frame: Frame, f: fn(FrameRow) -> Int) -> Result[Column, StdError]`
- `fn frame_apply_rows_bool(frame: Frame, f: fn(FrameRow) -> Bool) -> Result[Column, StdError]`
- `fn frame_apply_rows_text(frame: Frame, f: fn(FrameRow) -> Text) -> Result[Column, StdError]`
- `fn frame_apply_rows_expand(frame: Frame, f: fn(FrameRow) -> Map[Text, Scalar]) -> Result[Frame, StdError]`
  `apply(f, axis=1, result_type="expand")`: `f` returns a map of column names to scalars for each row; the result has one column for each name in order of first appearance (a Guion map is ordered by key, so a row's names are taken alphabetically), missing where a row's map lacks it.
- `fn frame_apply_columns(frame: Frame, f: fn(Column) -> Result[Column, StdError]) -> Result[Frame, StdError]`
  `apply(f, axis=0)` with a function that returns a column: each data column is replaced by the result (which keeps the column's name and must have the frame's row count, `E_FRAME_SHAPE`). The index columns stay.
- `fn frame_reduce_columns(frame: Frame, f: fn(Column) -> Scalar) -> Result[Frame, StdError]`
  `apply(f, axis=0)` with a function that reduces a column to a scalar: a frame of one row with the same column names, each cell the scalar for that column (kind from the scalar).
- `fn frame_map_f64(frame: Frame, names: List[Text], f: fn(Float64) -> Float64) -> Result[Frame, StdError]`
  `DataFrame.map(f)` for the named columns (every data column when empty), as `column_map_f64`: the listed columns are mapped, the others unchanged. A column of another kind is `E_FRAME_KIND`.
- `fn frame_map_i64(frame: Frame, names: List[Text], f: fn(Int) -> Int) -> Result[Frame, StdError]`
- `fn frame_map_text(frame: Frame, names: List[Text], f: fn(Text) -> Text) -> Result[Frame, StdError]`
- `fn frame_map_scalar(frame: Frame, names: List[Text], f: fn(Scalar) -> Scalar, ignore_missing: Bool) -> Result[Frame, StdError]`
  `DataFrame.map(f)` for a function of scalars, any kind; a missing cell is passed unless `ignore_missing`.
- `fn frame_pipe(frame: Frame, f: fn(Frame) -> Result[Frame, StdError]) -> Result[Frame, StdError]`
  `df.pipe(f)`.
- `fn frame_pipe_all(frame: Frame, steps: List[fn(Frame) -> Result[Frame, StdError]]) -> Result[Frame, StdError]`
  `df.pipe(f).pipe(g)...`: each step's result is the next step's input; the first error stops.
- `fn frame_assign(frame: Frame, name: Text, f: fn(Frame) -> Result[Column, StdError]) -> Result[Frame, StdError]`
  `df.assign(name=lambda d: ...)`: the column `f` builds from the frame, named `name`, added at the end or replacing the column of that name. It must have the frame's row count (`E_FRAME_SHAPE`).
- `fn frame_agg(frame: Frame, specs: List[Text]) -> Result[Frame, StdError]`
  `DataFrame.agg` with `column:function` specs (the functions of `grouped_agg`): a frame with a row for each function (in order of first appearance, named in the `index` column) and a column for each aggregated column; a cell with no spec is missing. A column whose functions give different
- `fn frame_agg_all(frame: Frame, funcs: List[Text]) -> Result[Frame, StdError]`
  `DataFrame.agg(["f", "g"])`: every function on every data column (see `frame_agg`).
- `fn frame_transform(frame: Frame, specs: List[Text]) -> Result[Frame, StdError]`
  `DataFrame.transform` with `column:function` specs: each named column through a function that keeps its length (`cumsum`, `cumprod`, `cummax`, `cummin`, `diff`, `pct_change`, `shift`, `ffill`, `bfill`, `rank`; a reduction is `E_FRAME_SHAPE`, as pandas' "Function did not transform"). The
- `fn frame_transform_fn(frame: Frame, name: Text, f: fn(Column) -> Result[Column, StdError]) -> Result[Column, StdError]`
  `Series.transform(f)`: `f` maps the column to a column of the same length (`E_FRAME_SHAPE` otherwise), named as the source.

### Query and eval (`query.gu`)

- `record QueryVars`
  What the expression can see: the frame, further frames by name (`frames_eval`), the variables.
- `fn query_vars() -> QueryVars`
- `fn query_vars_scalar(vars: QueryVars, name: Text, value: Scalar) -> QueryVars`
- `fn query_vars_list(vars: QueryVars, name: Text, items: List[Scalar]) -> QueryVars`
- `fn query_vars_column(vars: QueryVars, name: Text, column: Column) -> QueryVars`
- `fn frame_query(frame: Frame, expr: Text) -> Result[Frame, StdError]`
  `DataFrame.query(expr)`: the rows where the boolean expression holds. A row whose condition is missing is dropped. An expression that is not boolean is `E_FRAME_EXPR`.
- `fn frame_query_with(frame: Frame, expr: Text, vars: Map[Text, Scalar]) -> Result[Frame, StdError]`
  `query` with `@name` variables: numbers and text (`vars`).
- `fn frame_query_vars(frame: Frame, expr: Text, vars: QueryVars) -> Result[Frame, StdError]`
  `query` with scalar, list and column variables.
- `fn frame_eval(frame: Frame, expr: Text) -> Result[Column, StdError]`
  `DataFrame.eval(expr)`: the expression as a column (a scalar repeats for every row), named `result`.
- `fn frame_eval_vars(frame: Frame, expr: Text, vars: QueryVars) -> Result[Column, StdError]`
- `fn frame_eval_assign(frame: Frame, exprs: List[Text]) -> Result[Frame, StdError]`
  `DataFrame.eval("c = a + b")`: each line assigns an expression to a column (added at the end or replacing the column of that name), later lines seeing earlier ones. A string may hold several lines, and the list several strings; a line with no assignment is `E_FRAME_EXPR`.
- `fn frame_eval_assign_vars(frame: Frame, exprs: List[Text], vars: QueryVars) -> Result[Frame, StdError]`
- `fn frames_eval(frames: Map[Text, Frame], expr: Text) -> Result[Column, StdError]`
  `pd.eval(expr)` over several frames: `name.column` reads a column of the frame called `name` (the keys of `frames`); the columns must all have the same number of rows (`E_FRAME_SHAPE`). The result is a column named `result`.

### Speed of the new kernels (1,000,000 rows, release build, best of three, milliseconds)

| lane | Guion | pandas 3.1.1 | ratio |
| --- | --- | --- | --- |
| groupby sum (1000 keys), `frame_groupby_agg` | 10 | 6.5 | 1.5x |
| groupby mean (1000 keys) | 11 | 7.6 | 1.4x |
| groupby two keys, sum and mean | 18 | 23.4 | 0.8x |
| merge inner, 1M by 100k, `frame_merge` | 67 | 8.9 | 7.5x |
| merge left, 1M by 100k | 49 | 6.3 | 7.8x |
| pivot_table, 1000 by 10, sum | 19 | 21.9 | 0.9x |
| drop_duplicates on 1M distinct floats | 79 | 19.9 | 4.0x |

Merge and drop_duplicates are more than 3x slower. Both spend their time in `array_factorize` (a hash pass over each key
column, 1.1M keys for the merge, 1M for drop_duplicates) followed by `array_join_index` and the gather of every output
column. A fused native `array_merge_index(left_key, right_key, how)` hash join over the raw key arrays, with a parallel
`array_take` for the gather, would remove the factorize pass and bring merge to pandas' range. The benchmark is
`evaluation/development/frames/programs_group/` (`group.gu`, `group_pd.py`).
