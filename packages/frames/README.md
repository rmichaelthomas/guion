# frames

Data frames for Guion (version 0.5.0): named columns of equal length, read from CSV, JSON, Parquet, Excel, Arrow, Stata, SAS, SPSS, XML, HTML or SQLite, filtered, sorted, grouped, joined and written back out. The heavy work runs in Guion's built-in array kernels.

Use it from a project with `guion add frames --path PATH/TO/frames --approve-capabilities` and `import "pkg:frames/src/lib.gu"`. Check the library with `guion check tests.gu` and test it with `guion test tests.gu`.

```
import "pkg:frames/src/lib.gu"

fn main() -> Unit:
    let sales = unwrap(frame_read_csv("sales.csv"))
    let totals = unwrap(frame_group(sales, ["region"], ["amount:sum", "amount:count"]))
    print(frame_show(unwrap(frame_sort(totals, ["amount_sum"], [false])), 20))
```

## Columns

A column has a name and one of these kinds: `i64`, `f64`, `bool`, `text`, `timestamp`, `bytes`, `list`, `struct`, `map` and `json`, and (see "Round 2" below) `category`, `date`, `time`, `duration`, `period`, `interval`, `decimal`, the narrow integers and floats and `sparse`. Text columns are stored as integer codes into a dictionary of distinct values, so grouping, joining and sorting compare integers. Any value can be missing.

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
- Timestamps: a `timestamp` column holds microseconds since 1970-01-01 00:00:00 UTC (as `std:time`'s `Instant`) and a missing-value mask, as pandas' `datetime64[us]` in UTC with no zone; `column_kind` reports `timestamp`. Build with `column_timestamp(name, List[Instant])`, `column_timestamp_opt(name, List[Option[Instant]])` or `column_from_timestamp(name, Array[i64], valid)`, or read one with `column_parse_timestamp`; `column_get_timestamp(column, row) -> Option[Instant]` reads a value and `column_ints` gives the microseconds. `column_compare_timestamp(column, op, instant)` is a mask like `column_compare`. Sorting, grouping, `frame_join` keys, `frame_concat`, `frame_drop_duplicates`, `column_unique`, `column_value_counts`, `frame_pivot` and `frame_melt` treat a timestamp like an `i64` (a join key must be a timestamp on both sides, `frame_fill_timestamp(frame, name, instant)` fills gaps), and `frame_group` takes `min` and `max` of a timestamp (the result is a timestamp) besides `count`, `size`, `nunique`, `first` and `last`; `sum`, `mean` and the other numeric functions, arithmetic, `column_sum`, `column_mean` and the numeric summaries are `E_FRAME_KIND`. `column_min_instant` and `column_max_instant` return `Option[Instant]` (`column_min_i64` and `column_max_i64` the microseconds). `column_year`, `column_month`, `column_day`, `column_hour`, `column_minute`, `column_second` and `column_weekday` return `Result[Column, StdError]` of an `i64` column of the UTC calendar parts (pandas' `dt.year` ... `dt.dayofweek`, Monday is 0; `E_FRAME_KIND` for another kind; the Gregorian calendar is extended before 1582, as `format_utc`). `column_cast` goes between `timestamp` and `i64` (microseconds), to `text`, and from `text` as an RFC 3339 time. Text, display and files: `frame_show`, `frame_write_csv`, `column_cast(..., "text")` and `column_timestamp_texts(column, joiner)` write a column as pandas shows it, `2024-03-01 10:20:30`, the date only when every value is midnight and `.123` or `.123456` on every value when any has a fraction; `frame_show` picks the style from the rows it shows. `frame_write_jsonl` writes ISO 8601 text with a `T` and at least milliseconds, `2024-03-01T10:20:30.000`, with six digits when any value has microseconds; pandas' default is epoch milliseconds, which it is changing to ISO, and its `date_format="iso"` keeps only milliseconds where this keeps all six digits. A file read back is text: `column_parse_timestamp` reads it again. A timestamp column is described by `frame_describe_with`.
- Function arguments: `column_map_i64(column, f)` (`f: fn(Int) -> Int`), `column_map_f64(column, f)` (`f: fn(Float64) -> Float64`; an `i64` column is read as `Float64`) and `column_map_text(column, f)` (`f: fn(Text) -> Text`) return a column of the same kind and name; `column_map_f64_to_i64` (`f: fn(Float64) -> Int`), `column_map_f64_to_bool` (`f: fn(Float64) -> Bool`) and `column_map_text_to_i64` (`f: fn(Text) -> Int`) change the kind. Each returns `Result[Column, StdError]` (`E_FRAME_KIND` for a column of another kind). A missing row stays missing and `f` is not called for it, as pandas' `map(na_action="ignore")`. `f` is a named function or a closure that captures values (`let scale = 3.0` then `fn(v: Float64) -> Float64: v * scale`); the text maps call `f` once per distinct value in the dictionary and share one entry among results that are equal. A result outside the `i64` range is `R_ARRAY_CONVERSION`. A column maps in chunks of 100,000 values, so its length is not limited by `max_collection_items`.
- `frame_apply_f64(frame, columns, f)` (`f: fn(List[Float64]) -> Float64`) and `frame_apply_i64(frame, columns, f)` (`f: fn(List[Int]) -> Int`) are a row-wise `apply(axis=1)`: for each row `f` gets the values of the named `columns`, in that order, as a list, and the result is a column named `apply` (`f64` or `i64`) of the frame's length. `frame_apply_f64` reads `i64` and `f64` columns (an `i64` converts); `frame_apply_i64` reads `i64` columns. A row where any named column is missing is missing in the result and `f` is not called for it (pandas passes `NaN`). A column of another kind is `E_FRAME_KIND`, an unknown one or an empty list `E_FRAME_COLUMN`. Guion has no row type that fits any frame, so the row is a list; read it by position (`row[0]`).
- `frame_describe(frame)` is pandas' `describe` for the numeric columns (`frame_describe_with(frame, describe_options())` also describes timestamp and duration columns): a frame whose `statistic` column holds `count`, `mean`, `std`, `min`, `25%`, `50%`, `75%` and `max`, with one `f64` column per `i64` or `f64` column (the count is a float, as in pandas). A statistic with nothing to report is missing; a frame with no numeric column is `E_FRAME_KIND`.

## Frames

Every operation that names a column or can meet bad input returns `Result[..., StdError]`, so `?` keeps a pipeline short. Error codes: `E_FRAME_COLUMN` (unknown or duplicate column), `E_FRAME_KIND` (wrong kind for the operation), `E_FRAME_SHAPE` (row count or schema mismatch), `E_FRAME_PARSE` (a value in a file, with its line and column). File errors keep their own codes.

- Shape: `frame_new(columns)`, `frame_empty()`, `frame_rows`, `frame_width`, `frame_names`, `frame_columns`, `frame_column(frame, name)`, `frame_has`, `frame_index(frame, name)` (the position of a column, or -1).
- Columns: `frame_select`, `frame_drop`, `frame_rename`, `frame_with_column` (replaces or appends). On one column: `column_rename(column, name)`, `column_take(column, rows)` and `column_take_or_missing(column, rows)` (an `Array[i64]` of row numbers; the second gives a missing value for -1), `column_filter(column, mask)`.
- Rows: `frame_filter(frame, mask)`, `frame_take(frame, indices)`, `frame_head`, `frame_tail`, `frame_slice`, `frame_concat(frames)` (same names and kinds; text matched by value; the fields of a `struct` column are matched by name, at any depth inside lists and maps, so reordered fields line up, and a field that is missing, renamed or of another kind is `E_FRAME_SHAPE`).
- Helpers: `frames_version()` returns the package version (`0.5.0`), `frame_error(code, message)` builds the `StdError` the package returns, `column_group_codes(column)` and `frame_group_codes(frame, keys)` give each row's group number (dense, in first-seen order, a missing value its own group), `float_cell(value)` is the text of a float as `frame_write_csv` writes it, and `display_width(text)` is the width `frame_show` aligns by.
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

- Time zones and units in operations follow pandas. A timestamp with a zone and one without are never mixed: subtraction, comparison, `searchsorted`, `where`, `mask`, `fillna` and `merge` are `E_FRAME_KIND` naming both kinds, `isin` finds nothing, and `frame_concat` gives `json`. Two different zones subtract, compare and merge on the instants; `where`, `mask` and `fillna` keep the first column's zone (an error when the first column's unit is coarser than the second's, as pandas gives an `object` column there); a merge on two zones keeps the left column's zone and unit; a merge on two units gives the finer unit, except that a `left` merge with no matching row keeps the left unit and an `inner` one with none gives the right key's; `merge_asof` on two zones is an error. A missing timestamp or duration key sorts first in an outer merge. `to_period` of a zoned column counts on its own clock. The mean and quantiles of timestamps and durations are cut toward zero from float64 arithmetic in the order numpy sums, so nanosecond values lose the same digits pandas loses, and `cut` takes its edges as pandas does. `resample` of an all-missing time column keeps its columns with no rows. Writers (CSV, JSON, JSON Lines, Excel, ODS, Feather, Arrow, Stata) write a piece file beside the target and rename it over the target, so a failure leaves the old file; a read-only target is `R_FILE_PERMISSION`; the ODS writer is an error over the memory limit. The Feather V1 reader spends one work budget over all its columns.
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

## Kinds, arithmetic, text, dates, missing data, ordering, statistics

The functions below were added with the new column kinds (`category`, `date`, `time`, `duration`, `period`, `interval`, `decimal`, the narrow integers and floats, `sparse`). Each file is listed with its public functions and what they do; every function that can meet bad input returns `Result[..., StdError]` with the codes above. Results are checked against pandas 3.1.1 in `tests.gu` (the generators are `expected_*.py` in [evaluation/development/frames](../../evaluation/development/frames/README.md)).

### Calendar helpers and shared helpers

**`src/core_calendar.gu`** Calendar arithmetic on single integers, for the kinds that count days, times of day, spans and periods: `date` (days since 1970-01-01), `time` (microseconds since midnight), `duration` (signed microseconds, or another unit) and `period` (an ordinal and a frequency). Nothing here knows about columns, so `column.gu` can use it to show a cell.

- `cal_zpad(value: Int, width: Int) -> Text` — `value` as decimal digits left-padded with zeros to `width` (a minus sign first for a negative value).
- `cal_days_from_civil(year: Int, month: Int, day: Int) -> Int` — The day number (days since 1970-01-01) of a year, month (1 to 12) and day.
- `cal_civil_from_days(days: Int) -> List[Int]`, `cal_is_leap(year: Int) -> Bool`, `cal_days_in_month(year: Int, month: Int) -> Int` — `[year, month, day]` of a day number.
- `cal_weekday(days: Int) -> Int`, `cal_date_text(days: Int) -> Text` — Monday is 0, Sunday 6 (1970-01-01 was a Thursday).
- `cal_time_text(micros: Int) -> Text` — The time of day as pandas shows it:
- `cal_unit_per_second(unit: Text) -> Int` — How many of a unit make one microsecond, or the other way:
- `cal_duration_text(value: Int, unit: Text) -> Text`, `record Freq` — A span of `value` units as pandas shows a Timedelta:
- `cal_month_of_name(name: Text) -> Int`, `cal_weekday_of_name(name: Text) -> Int` — The month number of a three-letter month name, 0 when it is not one.
- `cal_freq_parse(text: Text) -> Freq`, `cal_freq_text(freq: Freq) -> Text` — Reads a period frequency:
- `cal_freq_micros(base: Text) -> Int` — Microseconds in one step of the frequency, for the clock frequencies;
- `cal_period_of(freq: Freq, micros: Int) -> Int` — The ordinal of the period of `freq` that holds the instant `micros` (pandas' `Period.ordinal`).
- `cal_period_first_day(freq: Freq, ordinal: Int) -> Int` — The first day (a day number) of a period whose frequency counts whole days or more.
- `cal_period_after_day(freq: Freq, ordinal: Int) -> Int` — The first day after a period.
- `cal_period_start_micros(freq: Freq, ordinal: Int) -> Int` — The first instant of a period, in microseconds.
- `cal_period_end_micros(freq: Freq, ordinal: Int) -> Int` — The last microsecond of a period.
- `cal_period_text(freq: Freq, ordinal: Int) -> Text` — A period as pandas shows it:
- `dec_pack(value: Int, width: Int) -> Bytes` — The unscaled value of a decimal as `width` little-endian two's-complement bytes (16 for decimal128, 32 for decimal256), as Arrow lays it out.
- `dec_unpack(data: Bytes, start: Int, width: Int) -> Int` — The unscaled value stored in the `width` bytes of `data` from `start`.
- `dec_text(unscaled: Int, scale: Int) -> Text` — An unscaled value shown with `scale` digits after the point (`150` with scale 2 is `1.50`).

**`src/common.gu`** Helpers the column functions share: reading any numeric kind as `i64` or `f64` values, errors, and finding where values sit in a list of keys. Everything here takes columns and returns plain arrays, so a function written against these works on `i64`, `f64`, the narrow kinds and the kinds that count (`date`, `time`, `duration`, `period`, `timestamp`) alike.

- `value_error(message: Text) -> StdError`, `kind_failure(column: Column, wanted: Text) -> StdError`, `shape_failure(message: Text) -> StdError` — The `StdError` frames returns for a bad value (`E_FRAME_VALUE`), a wrong kind (`kind_failure`, `E_FRAME_KIND`) and a wrong shape (`shape_failure`, `E_FRAME_SHAPE`).
- `kind_is_floating(kind: Text) -> Bool` — `f32` and `f64`.
- `kind_is_integral(kind: Text) -> Bool` — The integer kinds whose values are numbers:
- `kind_is_numeric_value(kind: Text) -> Bool`, `column_is_numeric_value(column: Column) -> Bool` — A kind that holds numbers:
- `column_has_int_view(column: Column) -> Bool`, `column_int_view(column: Column) -> Array[i64]` — The stored integers of a column of an integer kind, `0` in every missing slot:
- `column_float_view(column: Column) -> Array[f64]` — The values of a numeric column as `f64` (`i64` and the narrow integers converted, a `u64` above the `i64` range as the number it is, `bool` as 0.0 and 1.0), `0.0` in every missing slot.
- `column_present_floats(column: Column) -> Array[f64]` — The present values of a numeric column as `f64`.
- `joint_valid(a: Column, b: Column) -> Array[bool]` — The mask of the rows present in both columns (empty when none is missing in either).
- `column_keys(column: Column) -> List[Text]` — A text of the cells of a column, one per row, in the form used to look values up (`NA` for a missing one).
- `column_lookup(values: Column, keys: Column) -> Array[i64]` — For each row of `values`, the position of its value among the rows of `keys` (a column of distinct values of the same kind), or -1 when it is not there or is missing.
- `ints_mod_scalar(values: Array[i64], modulus: Int) -> Array[i64]` — The remainder of each value divided by `modulus`, with the sign of the divisor (Python's `%`).

**`src/factorize.gu`** `pd.factorize` over a column: codes and the distinct values.

- `record Factorized` — The result of `column_factorize`:
- `column_factorize(column: Column, sort: Bool) -> Result[Factorized, StdError]` — `pd.factorize`: each value's position among the distinct values, as codes. `uniques` lists the distinct values in the order they first appear (ascending when `sort`), a missing value getting the code -1 and no place in `uniques`. The kinds that can be keys (`i64`, `f64`, `bool`, `timestamp`, `text`, `json`) work; another kind...

**`src/scalar.gu`** A value of any kind, and reading and writing single cells.

- `record Scalar`, `scalar_i64(value: Int) -> Scalar`, `scalar_f64(value: Float64) -> Scalar`, `scalar_bool(value: Bool) -> Scalar`, `scalar_text(value: Text) -> Scalar`, `scalar_timestamp(value: Instant) -> Scalar` — One value of any kind:
- `scalar_duration(micros: Int) -> Scalar` — A span of time as signed microseconds.
- `scalar_date(days: Int) -> Scalar`, `scalar_time(micros: Int) -> Scalar` — A calendar day as days since 1970-01-01, and a time of day as microseconds since midnight.
- `scalar_decimal(digits: Text) -> Scalar`, `scalar_bytes(value: Bytes) -> Scalar` — A decimal from its digits (`1.50`, `-0.005`, `42`).
- `scalar_json(value: Json) -> Scalar` — Any JSON value; a JSON `null` is `scalar_missing()`.
- `scalar_missing() -> Scalar`, `scalar_is_missing(scalar: Scalar) -> Bool` — No value (pandas' `pd.NA` / `NaN` / `None`).
- `column_get(column: Column, row: Int) -> Scalar` — The cell at `row` of `column`, as a scalar:
- `column_full(name: Text, scalar: Scalar, rows: Int) -> Result[Column, StdError]`, `scalar_text_of(scalar: Scalar) -> Text` — A column of `rows` copies of `scalar`.
- `column_set(column: Column, row: Int, scalar: Scalar) -> Result[Column, StdError]` — One row replaced. The scalar must fit the column: the same kind, a missing scalar in any column, an `i64` scalar in an `f64` column, or an `f64` scalar in an `i64` column (the whole column becomes `f64`, as pandas upcasts). A column of any other kind takes a scalar of another kind by becoming a `json` column (pandas' `object`...
- `frame_get(frame: Frame, row: Int, name: Text) -> Result[Scalar, StdError]` — The cell at `row` of the column `name` (`E_FRAME_COLUMN` for an unknown name, `E_FRAME_INDEX` for a row out of range), as `Series.iloc[i]` and `DataFrame.iat`.
- `frame_set(frame: Frame, row: Int, name: Text, scalar: Scalar) -> Result[Frame, StdError]` — The frame with the cell at `row` of the column `name` replaced (see `column_set` for what a scalar of another kind does to the column).

### Column kinds

**`src/kinds_category.gu`** The `category` kind (pandas' `CategoricalDtype`): each row is a code into a fixed list of categories, kept in `dictionary` as the categories' display text (and, for categories that are not text, in `children[0]` as a column of their kind), with the `ordered` flag in the meta. Categories can be unused. A value not among the categories is missing, as pandas.

- `column_category_with(column: Column, categories: Column, ordered: Bool) -> Result[Column, StdError]` — A `category` column from a column's values and the categories (a column of distinct values of the same kind, in category order).
- `column_category(column: Column, categories: List[Text], ordered: Bool) -> Result[Column, StdError]` — A `category` column from a text column and a list of categories.
- `column_category_values(column: Column) -> Column` — The values of a categorical column as a column of the categories' kind (`astype` from category back to the underlying values):
- `column_as_category(column: Column) -> Result[Column, StdError]` — `astype("category")`:
- `column_category_from_codes_with(name: Text, codes: Array[i64], categories: Column, ordered: Bool) -> Result[Column, StdError]`, `column_category_from_codes(name: Text, codes: Array[i64], categories: List[Text], ordered: Bool) -> Result[Column, StdError]`, `column_categories(column: Column) -> Result[Column, StdError]` — `Categorical.from_codes`:
- `column_category_codes(column: Column) -> Result[Column, StdError]`, `column_is_ordered(column: Column) -> Bool` — The code of each row as an `i64` column, -1 for a missing row, as `cat.codes`.
- `column_rename_categories(column: Column, names: List[Text]) -> Result[Column, StdError]` — The category column with the labels `names` for the categories, in order (`rename_categories` with a list).
- `column_rename_categories_map(column: Column, mapping: Map[Text, Text]) -> Result[Column, StdError]` — `rename_categories` with a mapping from old label to new;
- `column_rename_categories_fn(column: Column, change: fn(Text) -> Text) -> Result[Column, StdError]` — `rename_categories` with a function from old label to new.
- `column_reorder_categories(column: Column, order: List[Text], ordered: Bool) -> Result[Column, StdError]` — The new categories are the old ones in another order, and the column is ordered or not as `ordered` says (`reorder_categories`).
- `column_add_categories(column: Column, added: List[Text]) -> Result[Column, StdError]` — `add_categories`: new categories after the old ones (text categories only).
- `column_remove_categories(column: Column, removed: List[Text]) -> Result[Column, StdError]` — `remove_categories`: the rows holding a removed category become missing. A label that is not a category is `E_FRAME_VALUE`.
- `column_remove_unused_categories(column: Column) -> Result[Column, StdError]` — `remove_unused_categories`.
- `column_set_categories(column: Column, names: List[Text], ordered: Bool, rename: Bool) -> Result[Column, StdError]` — `set_categories`: exactly `names` become the categories. With `rename` false a row keeps its label (and is missing when the label is not among the new ones); with `rename` true the old categories are relabelled by position (`names` must not be shorter).
- `column_as_ordered(column: Column) -> Result[Column, StdError]`, `column_as_unordered(column: Column) -> Result[Column, StdError]` — `as_ordered` and `as_unordered`.

**`src/kinds_date.gu`** The `date` kind (days since 1970-01-01, pyarrow's `date32`) and the `time` kind (microseconds since midnight, `time64[us]`). A date shows as `2024-03-01`, a time as `10:20:30` or `10:20:30.500000`.

- `column_date(name: Text, values: List[Date]) -> Result[Column, StdError]`, `column_date_opt(name: Text, values: List[Option[Date]]) -> Result[Column, StdError]` — A `date` column from calendar dates;
- `column_from_days(name: Text, days: Array[i64], valid: Array[bool]) -> Column` — A `date` column from day numbers (days since 1970-01-01) and a mask.
- `column_days(column: Column) -> Array[i64]`, `column_get_date(column: Column, row: Int) -> Option[Date]` — The day numbers of a `date` column.
- `column_time(name: Text, micros: List[Int]) -> Result[Column, StdError]`, `column_from_micros_of_day(name: Text, micros: Array[i64], valid: Array[bool]) -> Result[Column, StdError]`, `column_get_time(column: Column, row: Int) -> Option[Int]` — A `time` column from microseconds since midnight (0 up to a day);

**`src/kinds_duration.gu`** The `duration` kind (pandas' `timedelta64`): a signed count of the column's unit (`us` by default, or `s`, `ms`, `ns` in the meta). It shows as `1 days 02:03:04.000005`.

- `column_duration(name: Text, micros: List[Int]) -> Column`, `column_duration_opt(name: Text, micros: List[Option[Int]]) -> Column` — A `duration` column in microseconds.
- `column_duration_units(name: Text, counts: Array[i64], valid: Array[bool], unit: Text) -> Result[Column, StdError]` — A `duration` column from counts of `unit` (`s`, `ms`, `us` or `ns`;
- `column_get_duration(column: Column, row: Int) -> Option[Int]` — The count of the column's unit at `row`.
- `column_micros(column: Column) -> Array[i64]` — The values of a duration (or timestamp) column in microseconds (rounded down), whatever its unit.

**`src/kinds_units.gu`** Units of time on `timestamp` and `duration` columns (`datetime64[s|ms|us|ns]`, `as_unit`, `dt.unit`). The unit is `meta.unit` (`us` when absent). The values count that unit since 1970-01-01 UTC (a timestamp) or are spans (a duration); a column in `ns` holds nanoseconds, so like pandas it covers the years 1677 to 2262 and a value outside is `E_FRAME_VALUE`.

- `column_get_unit(column: Column) -> Result[Text, StdError]` — The unit of a timestamp or duration column (`us` when it names none).
- `column_as_unit(column: Column, unit: Text) -> Result[Column, StdError]` — The column in another unit.

**`src/kinds_period.gu`** The `period` kind (pandas' `PeriodDtype`): an `i64` ordinal and the frequency in `meta.freq` (`Y-DEC`, `Q-DEC`, `M`, `W-SUN`, `D`, `B`, `h`, `min`, `s`, `ms`, `us`; the year, quarter and week frequencies take an anchor, `Y-JUN`, `W-MON`). A period shows as `2024Q1`, `2024-03`, `2024-02-26/2024-03-03`.

- `column_period_ordinals(name: Text, ordinals: Array[i64], valid: Array[bool], freq: Text) -> Result[Column, StdError]`, `column_get_period(column: Column, row: Int) -> Option[Int]` — A `period` column from ordinals (periods since 1970 of the frequency) and a frequency.
- `column_period_freq_text(column: Column) -> Result[Text, StdError]` — The frequency of a `period` column, as `Y-DEC`, `M` or `W-SUN`.
- `column_to_period(column: Column, freq: Text) -> Result[Column, StdError]` — `dt.to_period(freq)`:
- `column_period_to_timestamp(column: Column, how: Text) -> Result[Column, StdError]`, `column_period_start(column: Column) -> Result[Column, StdError]`, `column_period_end(column: Column) -> Result[Column, StdError]` — `PeriodIndex.to_timestamp(how)`:
- `column_period_asfreq(column: Column, freq: Text, how: Text) -> Result[Column, StdError]` — `asfreq(freq, how)`: each period as a period of another frequency, taken from its first (`start`) or last (`end`) instant.
- `column_period_shift(column: Column, count: Int) -> Result[Column, StdError]` — The periods `count` steps later (earlier when negative):

**`src/kinds_interval.gu`** The `interval` kind (pandas' `IntervalDtype`, the result of `cut`): two child columns `left` and `right` of one kind (`i64`, `f64` or `timestamp`) and `meta.closed` (`right`, `left`, `both` or `neither`). It shows as `(0, 10]`.

- `column_interval(name: Text, left: Column, right: Column, closed: Text) -> Result[Column, StdError]`, `column_interval_closed(column: Column) -> Result[Text, StdError]`, `column_interval_left(column: Column) -> Result[Column, StdError]`, `column_interval_right(column: Column) -> Result[Column, StdError]` — An `interval` column from the left and right ends.
- `column_interval_mid(column: Column) -> Result[Column, StdError]` — The midpoint of each interval:
- `column_interval_length(column: Column) -> Result[Column, StdError]` — The length (`right - left`) of each interval:
- `column_interval_contains(column: Column, value: Scalar) -> Result[Array[bool], StdError]` — A mask, true where the interval holds `value` (a missing interval is false).
- `column_interval_overlaps(column: Column, low: Scalar, high: Scalar, closed: Text) -> Result[Array[bool], StdError]` — A mask, true where the interval overlaps the interval from `low` to `high` that is `closed` on the sides `closed` names (the same rule as `Interval.overlaps`:

**`src/kinds_decimal.gu`** The `decimal` kind (pyarrow's `decimal128(p, s)` and `decimal256`): exact base-10 numbers kept as Arrow lays them out, each value 16 bytes (32 for precision above 38) of little-endian two's-complement unscaled integer in `data`, with `meta.precision` and `meta.scale`. A value shows with its scale's digits (`1.50`).

- `column_decimal_unscaled(name: Text, values: List[Option[Int]], precision: Int, scale: Int) -> Result[Column, StdError]` — A `decimal` column from unscaled integers (`150` with scale 2 is 1.50);
- `column_decimal_opt(name: Text, values: List[Option[Decimal]], precision: Int, scale: Int) -> Result[Column, StdError]`, `column_decimal(name: Text, values: List[Decimal], precision: Int, scale: Int) -> Result[Column, StdError]`, `column_decimal_precision(column: Column) -> Int` — A `decimal` column from `Decimal` values rescaled to `scale` digits;
- `column_get_decimal(column: Column, row: Int) -> Option[Decimal]` — The value at `row` as a `Decimal` (`None` for a missing row or another kind).
- `decimal_unscaled_values(column: Column) -> List[Int]` — The unscaled integers of a decimal column, 0 in a missing slot.
- `column_decimal_to_f64(column: Column) -> Column` — The values as `f64` (lossy past 15 digits).
- `decimal_rescale(unscaled: Int, from: Int, to: Int) -> Int`, `decimal_pow10(count: Int) -> Int` — The unscaled integers rescaled to `scale` (digits are lost by rounding half away from zero when it is smaller).

**`src/kinds_narrow.gu`** The narrow numeric kinds (`int8`/`int16`/`int32`, `uint8`/`uint16`/`uint32`/`uint64`, `float32`): `i8 i16 i32 u8 u16 u32 u64 f32`. A column keeps its values as little-endian bytes of the real width in `data`, so a million `i8` take a million bytes. Compute widens them (`narrow_ints`, `narrow_floats`); arithmetic follows numpy's promotion (`kind_common`) and a result that does not fit its kind is `E_FRAME_VALUE`.

- `column_narrow(name: Text, kind: Text, values: List[Int]) -> Result[Column, StdError]`, `column_narrow_opt(name: Text, kind: Text, values: List[Option[Int]]) -> Result[Column, StdError]`, `column_f32(name: Text, values: List[Float64]) -> Column` — A column of `kind` (`i8`, `i16`, `i32`, `u8`, `u16`, `u32`) from integers;
- `column_get_narrow(column: Column, row: Int) -> Option[Int]`, `column_get_f32(column: Column, row: Int) -> Option[Float64]` — The integer at `row` of a narrow integer column (a `u64` above 9223372036854775807 as its exact value).
- `column_widen(column: Column) -> Result[Column, StdError]` — The column as `i64` (or `f64` for `f32`), as the `widen` option of Parquet reading does.
- `column_downcast(column: Column, downcast: Text) -> Result[Column, StdError]` — `pd.to_numeric(downcast=)`:

**`src/kinds_sparse.gu`** The `sparse` kind (pandas' `SparseDtype`): a column that stores only the rows that differ from a fill value. `offsets` hold the positions of the stored rows, `children[0]` the stored values and then, as its last row, the fill value; `ints[0]` is the length. Operations that are not specialised densify first, as pandas does.

- `column_to_sparse(column: Column, fill: Scalar) -> Result[Column, StdError]`, `column_to_dense(column: Column) -> Column` — `Series.astype(SparseDtype(kind, fill))`:
- `column_sparse_density(column: Column) -> Result[Float64, StdError]`, `column_sparse_fill_value(column: Column) -> Result[Scalar, StdError]` — The share of rows that are stored (`Series.sparse.density`).
- `column_sparse_positions(column: Column) -> Result[Array[i64], StdError]` — The positions of the stored rows.
- `column_sparse_stored(column: Column) -> Result[Int, StdError]` — The number of stored rows.
- `record Coo`, `frame_sparse_to_coo(frame: Frame) -> Result[Coo, StdError]` — The nonzero entries of a frame of numeric columns as coordinates (`Series.sparse.to_coo`):
- `frame_from_coo(coo: Coo, names: List[Text]) -> Result[Frame, StdError]` — A frame of `f64` columns named `names` from coordinates (`from_coo`);

### Arithmetic, comparison and element-wise math

**`src/arith.gu`** Arithmetic, comparison and element-wise math on columns of every numeric kind and on the kinds that count time. Python's rules throughout: `//` rounds down, `%` takes the sign of the divisor, `**` of two integers is an integer. A missing row is missing in the result (`fill` forms replace a missing value by a number first). Where pandas gives `inf` or `NaN`, which a `Float64` column cannot hold, the function is `E_FRAME_VALUE` naming the row, or missing under `_or_missing`.

- `column_binary(a: Column, op: Text, b: Column) -> Result[Column, StdError]` — `a op b` for `op` one of `+ - * / // % **`, element by element.
- `column_binary_fill(a: Column, op: Text, b: Column, fill: Scalar) -> Result[Column, StdError]` — `s.add(t, fill_value=...)` and the other methods:
- `column_binary_or_missing(a: Column, op: Text, b: Column) -> Result[Column, StdError]`, `column_floordiv(a: Column, b: Column) -> Result[Column, StdError]`, `column_mod(a: Column, b: Column) -> Result[Column, StdError]`, `column_pow(a: Column, b: Column) -> Result[Column, StdError]` — The same, but a division by zero (and a power that is not a real number) is missing instead of `E_FRAME_VALUE`.
- `column_floordiv_i64(column: Column, value: Int) -> Result[Column, StdError]`, `column_floordiv_f64(column: Column, value: Float64) -> Result[Column, StdError]`, `column_mod_i64(column: Column, value: Int) -> Result[Column, StdError]`, `column_mod_f64(column: Column, value: Float64) -> Result[Column, StdError]`, `column_pow_i64(column: Column, value: Int) -> Result[Column, StdError]`, `column_pow_f64(column: Column, value: Float64) -> Result[Column, StdError]`, `column_rsub_i64(column: Column, value: Int) -> Result[Column, StdError]`, `column_rsub_f64(column: Column, value: Float64) -> Result[Column, StdError]`, `column_rdiv_i64(column: Column, value: Int) -> Result[Column, StdError]`, `column_rdiv_f64(column: Column, value: Float64) -> Result[Column, StdError]`, `column_rfloordiv_i64(column: Column, value: Int) -> Result[Column, StdError]`, `column_rfloordiv_f64(column: Column, value: Float64) -> Result[Column, StdError]`, `column_rmod_i64(column: Column, value: Int) -> Result[Column, StdError]`, `column_rmod_f64(column: Column, value: Float64) -> Result[Column, StdError]`, `column_rpow_i64(column: Column, value: Int) -> Result[Column, StdError]`, `column_rpow_f64(column: Column, value: Float64) -> Result[Column, StdError]` — Scalar forms for the operators with no form in `math.gu`:
- `column_scalar_operation(column: Column, op: Text, scalar: Scalar) -> Result[Column, StdError]` — `+ - * /` of a narrow or other non-`i64`/`f64` numeric column and a number:
- `column_compare_columns(a: Column, op: Text, b: Column) -> Result[Array[bool], StdError]` — A mask of rows where `a op b` holds (`op` one of `< <= > >= == !=`);
- `column_compare_columns_column(a: Column, op: Text, b: Column) -> Result[Column, StdError]` — `column_compare_columns` as a nullable `bool` column:
- `column_compare_column(column: Column, op: Text, value: Float64) -> Result[Column, StdError]` — `column_compare` (a `Float64` against a number column) as a nullable `bool` column.
- `column_compare_text(column: Column, op: Text, value: Text) -> Result[Array[bool], StdError]` — A mask of rows whose text compares true against `value` by Unicode scalar order (`<`, `<=`, `>`, `>=`, `==`, `!=`);
- `column_abs(column: Column) -> Result[Column, StdError]` — `abs`: the same kind (the most negative integer of a kind has no absolute value there: `E_FRAME_VALUE`).
- `column_round(column: Column, decimals: Int) -> Result[Column, StdError]` — `round(decimals)`: halves go to the even neighbour, as numpy. Negative `decimals` round integers to tens, hundreds, and so on. A decimal column keeps its type.
- `column_clip(column: Column, low: Option[Float64], high: Option[Float64]) -> Result[Column, StdError]` — `clip(lower, upper)`:
- `column_math(column: Column, fname: Text) -> Result[Column, StdError]` — `np.<fname>(series)` for `sqrt exp expm1 log log10 log2 log1p sin cos tan asin acos atan sinh cosh tanh floor ceil trunc sign neg`.
- `mask_xor(a: Column, b: Column) -> Result[Column, StdError]` — Exclusive or of two `bool` columns, three-valued:
- `column_any_with(column: Column, skipna: Bool) -> Result[Option[Bool], StdError]`, `column_all_with(column: Column, skipna: Bool) -> Result[Option[Bool], StdError]`, `column_any(column: Column) -> Result[Bool, StdError]`, `column_all(column: Column) -> Result[Bool, StdError]` — `Series.any(skipna)` and `all`:
- `column_combine_f64(a: Column, b: Column, f: fn(Float64, Float64) -> Float64) -> Result[Column, StdError]`, `column_combine_i64(a: Column, b: Column, f: fn(Int, Int) -> Int) -> Result[Column, StdError]`, `column_combine_text(a: Column, b: Column, f: fn(Text, Text) -> Text) -> Result[Column, StdError]` — `Series.combine(other, func)`:
- `record CaseWhen` — One case of `case_when`:
- `column_case_when(column: Column, cases: List[CaseWhen]) -> Result[Column, StdError]` — `Series.case_when(caselist)`:

**`src/frame_arith.gu`** Arithmetic, comparison and matrix products between whole frames, and between a frame and a scalar, a row or a column.

- `frame_binary(a: Frame, op: Text, b: Frame) -> Result[Frame, StdError]` — `df1 + df2` and the other operators (`+ - * / // % **`):
- `frame_binary_fill(a: Frame, op: Text, b: Frame, fill: Scalar) -> Result[Frame, StdError]` — `df1.add(df2, fill_value=...)`:
- `frame_binary_scalar(frame: Frame, op: Text, scalar: Scalar, names: List[Text]) -> Result[Frame, StdError]` — `df * 2`: the operator and the scalar applied to the named data columns (all of them that do arithmetic when `names` is empty). Other columns are kept.
- `frame_binary_row(frame: Frame, op: Text, row: Map[Text, Scalar]) -> Result[Frame, StdError]` — `df - row` (a Series on the columns):
- `frame_binary_column(frame: Frame, op: Text, column: Column) -> Result[Frame, StdError]` — `df.sub(series, axis=0)`:
- `frame_compare_scalar(frame: Frame, op: Text, scalar: Scalar) -> Result[Frame, StdError]` — `df > 0`: every data column compared with the scalar (`< <= > >= == !=`), as a frame of `bool` columns (a missing value stays missing); the index columns are kept.
- `frame_abs(frame: Frame, names: List[Text]) -> Result[Frame, StdError]` — `df.abs()` of the named columns (every column that does arithmetic when `names` is empty).
- `frame_round(frame: Frame, decimals: Map[Text, Int]) -> Result[Frame, StdError]` — `df.round({column: decimals})`: the columns named in `decimals` rounded, the others kept.
- `frame_round_all(frame: Frame, decimals: Int) -> Result[Frame, StdError]` — `df.round(decimals)` of every data column that does arithmetic.
- `frame_clip(frame: Frame, low: Option[Float64], high: Option[Float64], names: List[Text]) -> Result[Frame, StdError]` — `df.clip(lower, upper)` of the named columns (every numeric column when `names` is empty).
- `column_dot(a: Column, b: Column) -> Result[Float64, StdError]` — `a.dot(b)` as `Series.dot`:
- `frame_dot(a: Frame, b: Frame) -> Result[Frame, StdError]` — `a.dot(b)` as `DataFrame.dot`:

### Text methods

**`src/text.gu`** String methods on text columns. Each works on the column's dictionary of distinct values and gathers the result by code, so a column of a million rows with a hundred distinct values does a hundred text operations.

- `column_contains(column: Column, needle: Text) -> Result[Array[bool], StdError]`, `column_starts_with(column: Column, prefix: Text) -> Result[Array[bool], StdError]`, `column_ends_with(column: Column, suffix: Text) -> Result[Array[bool], StdError]` — True where the text holds `needle` (a literal, not a pattern;
- `column_lower(column: Column) -> Result[Column, StdError]`, `column_upper(column: Column) -> Result[Column, StdError]`, `column_strip(column: Column) -> Result[Column, StdError]` — Lowercase, uppercase and whitespace-stripped text, as pandas' `str.lower`, `str.upper` and `str.strip`.
- `record TextOptions` — Options of `column_contains_with` (pandas `str.contains(pat, case, flags, na, regex)`).
- `text_options() -> TextOptions`, `text_with_regex(options: TextOptions, value: Bool) -> TextOptions`, `text_with_case_sensitive(options: TextOptions, value: Bool) -> TextOptions` — pandas' defaults: a pattern is a regular expression, case matters, no flags, a missing row is false.
- `text_with_flags(options: TextOptions, value: Int) -> TextOptions` — flags: `std:regex` flags, for example `regex_multiline()` (`flags`).
- `text_with_na(options: TextOptions, value: Bool) -> TextOptions` — na: the result for a missing row (`na`).
- `column_contains_with(column: Column, pattern: Text, options: TextOptions) -> Result[Array[bool], StdError]` — `str.contains(pat, case, flags, na, regex)`:
- `column_match(column: Column, pattern: Text) -> Result[Array[bool], StdError]`, `column_fullmatch(column: Column, pattern: Text) -> Result[Array[bool], StdError]` — `str.match(pat)`: the pattern matches at the start of the text. `str.fullmatch(pat)`: it matches the whole text. A missing row is false.
- `column_starts_with_with(column: Column, prefix: Text, case_sensitive: Bool) -> Result[Array[bool], StdError]`, `column_ends_with_with(column: Column, suffix: Text, case_sensitive: Bool) -> Result[Array[bool], StdError]`, `column_contains_text_with(column: Column, needle: Text, case_sensitive: Bool) -> Result[Array[bool], StdError]` — `starts_with` / `ends_with` / `contains` with `case_sensitive` false compare case-folded text.
- `column_equals_with(column: Column, value: Text, case_sensitive: Bool) -> Result[Array[bool], StdError]` — True where the text equals `value` (case-folded when `case_sensitive` is false).
- `column_starts_with_any(column: Column, prefixes: List[Text]) -> Result[Array[bool], StdError]`, `column_ends_with_any(column: Column, suffixes: List[Text]) -> Result[Array[bool], StdError]` — `str.startswith(("a", "b"))`:
- `column_replace_text(column: Column, old: Text, new: Text, count: Int) -> Result[Column, StdError]` — `str.replace(old, new, n, regex=False)`:
- `column_replace_pattern(column: Column, pattern: Text, repl: Text, count: Int) -> Result[Column, StdError]` — `str.replace(pat, repl, n, regex=True)`:
- `column_replace_pattern_fn(column: Column, pattern: Text, f: fn(RegexMatch) -> Text) -> Result[Column, StdError]` — The same with a function from the match to the replacement text (pandas' callable `repl`).
- `column_split(column: Column, sep: Text, limit: Int) -> Result[Column, StdError]`, `column_rsplit(column: Column, sep: Text, limit: Int) -> Result[Column, StdError]` — `str.split(sep, n)` as a `list` of text column:
- `column_split_pattern(column: Column, pattern: Text, limit: Int) -> Result[Column, StdError]` — `str.split(pat, n, regex=True)`:
- `column_split_expand(column: Column, sep: Text, limit: Int) -> Result[Frame, StdError]`, `column_rsplit_expand(column: Column, sep: Text, limit: Int) -> Result[Frame, StdError]` — `str.split(sep, n, expand=True)`:
- `column_partition(column: Column, sep: Text) -> Result[Frame, StdError]`, `column_rpartition(column: Column, sep: Text) -> Result[Frame, StdError]` — `str.partition(sep)` and `str.rpartition(sep)`:
- `column_extract(column: Column, pattern: Text) -> Result[Frame, StdError]` — `str.extract(pat)`: one text column per group (named groups give their names, the others `0`, `1`, ...) from the first match in each row; no match is missing. A pattern without a group gives the whole match in a column `0`.
- `column_extract_all(column: Column, pattern: Text) -> Result[Frame, StdError]` — `str.extractall(pat)`:
- `column_findall(column: Column, pattern: Text) -> Result[Column, StdError]` — `str.findall(pat)`: the matches of each row as a `list` of text column (the first group of each match when the pattern has one group, as Python's `re.findall`).
- `column_count_pattern(column: Column, pattern: Text) -> Result[Column, StdError]` — `str.count(pat)`: the number of non-overlapping matches of a regular expression in each row.
- `column_find(column: Column, sub: Text, start: Option[Int], stop: Option[Int]) -> Result[Column, StdError]`, `column_rfind(column: Column, sub: Text, start: Option[Int], stop: Option[Int]) -> Result[Column, StdError]` — `str.find(sub, start, end)`:
- `column_index_of(column: Column, sub: Text, start: Option[Int], stop: Option[Int]) -> Result[Column, StdError]`, `column_rindex_of(column: Column, sub: Text, start: Option[Int], stop: Option[Int]) -> Result[Column, StdError]` — `str.index` and `str.rindex`:
- `column_text_len(column: Column) -> Result[Column, StdError]` — `str.len()`: the number of Unicode scalars of each row.
- `column_slice_text(column: Column, start: Option[Int], stop: Option[Int], step: Int) -> Result[Column, StdError]` — `str.slice(start, stop, step)` with Python's negative indices;
- `column_char_at(column: Column, index: Int) -> Result[Column, StdError]` — `str.get(i)` / `str[i]`:
- `column_slice_replace(column: Column, start: Option[Int], stop: Option[Int], repl: Text) -> Result[Column, StdError]` — `str.slice_replace(start, stop, repl)`:
- `column_lstrip(column: Column) -> Result[Column, StdError]`, `column_rstrip(column: Column) -> Result[Column, StdError]` — `str.strip()`, `lstrip()`, `rstrip()`:
- `column_strip_chars(column: Column, chars: Text) -> Result[Column, StdError]`, `column_lstrip_chars(column: Column, chars: Text) -> Result[Column, StdError]`, `column_rstrip_chars(column: Column, chars: Text) -> Result[Column, StdError]` — `str.strip(to_strip)`, `lstrip(to_strip)`, `rstrip(to_strip)`:
- `column_remove_prefix(column: Column, prefix: Text) -> Result[Column, StdError]`, `column_remove_suffix(column: Column, suffix: Text) -> Result[Column, StdError]` — `str.removeprefix(prefix)` and `str.removesuffix(suffix)`.
- `column_title(column: Column) -> Result[Column, StdError]`, `column_capitalize(column: Column) -> Result[Column, StdError]`, `column_swapcase(column: Column) -> Result[Column, StdError]`, `column_casefold(column: Column) -> Result[Column, StdError]` — `str.title()`, `str.capitalize()`, `str.swapcase()` and `str.casefold()` by Python's rules (`title` capitalises after every uncased scalar, `capitalize` lowers the rest).
- `column_pad(column: Column, width: Int, side: Text, fill: Text) -> Result[Column, StdError]`, `column_center(column: Column, width: Int, fill: Text) -> Result[Column, StdError]`, `column_ljust(column: Column, width: Int, fill: Text) -> Result[Column, StdError]`, `column_rjust(column: Column, width: Int, fill: Text) -> Result[Column, StdError]` — `str.pad(width, side, fillchar)`:
- `column_zfill(column: Column, width: Int) -> Result[Column, StdError]` — `str.zfill(width)`: zeros on the left, after a leading sign.
- `column_is_text_class(column: Column, class: Text) -> Result[Array[bool], StdError]` — `str.isalnum`, `isalpha`, `isdigit`, `isspace`, `islower`, `isupper`, `istitle`, `isnumeric`, `isdecimal` and `isascii` by Python's definitions (an empty text is false except for `isascii`).
- `column_concat_text(columns: List[Column], sep: Text, na_rep: Option[Text]) -> Result[Column, StdError]` — `str.cat(others, sep, na_rep)`:
- `column_cat_all(column: Column, sep: Text) -> Result[Text, StdError]` — `str.cat(sep=sep)`: the whole column joined into one text; missing rows are left out.
- `column_list_join(column: Column, sep: Text) -> Result[Column, StdError]` — `str.join(sep)` on a `list` of text column:
- `column_repeat(column: Column, times: Int) -> Result[Column, StdError]` — `str.repeat(n)`: each text `n` times.
- `column_encode(column: Column, encoding: Text, errors: Text) -> Result[Column, StdError]` — `str.encode(encoding, errors)`:
- `column_decode(column: Column, encoding: Text, errors: Text) -> Result[Column, StdError]` — `bytes.decode(encoding, errors)`:
- `column_normalize(column: Column, form: Text) -> Result[Column, StdError]` — `str.normalize(form)`:
- `column_translate(column: Column, table: Map[Text, Text]) -> Result[Column, StdError]` — `str.translate(table)`:
- `column_wrap(column: Column, width: Int) -> Result[Column, StdError]` — `str.wrap(width)`: Python's `textwrap.fill`: breaks at white space and after hyphens, splits words longer than `width`, drops the white space at the line ends and joins the lines with a line feed.
- `column_text_dummies(column: Column, sep: Text) -> Result[Frame, StdError]` — `str.get_dummies(sep)`:

### Dates and times

**`src/timestamp.gu`** Timestamp columns: the parts of a date and time (UTC), and the earliest and latest value.

- `column_year(column: Column) -> Result[Column, StdError]`, `column_month(column: Column) -> Result[Column, StdError]`, `column_day(column: Column) -> Result[Column, StdError]`, `column_hour(column: Column) -> Result[Column, StdError]`, `column_minute(column: Column) -> Result[Column, StdError]`, `column_second(column: Column) -> Result[Column, StdError]`, `column_weekday(column: Column) -> Result[Column, StdError]` — Each part of a `timestamp` column in UTC, as an `i64` column named like the source (a missing row stays missing):
- `column_min_instant(column: Column) -> Option[Instant]`, `column_max_instant(column: Column) -> Option[Instant]` — The earliest and latest present value of a `timestamp` column as an `Instant`;
- `column_microsecond(column: Column) -> Result[Column, StdError]`, `column_nanosecond(column: Column) -> Result[Column, StdError]` — `dt.microsecond` (0 to 999999) and `dt.nanosecond` (0 to 999, nonzero only for a `ns` column).
- `column_day_of_year(column: Column) -> Result[Column, StdError]`, `column_quarter(column: Column) -> Result[Column, StdError]`, `column_days_in_month(column: Column) -> Result[Column, StdError]`, `column_is_leap_year(column: Column) -> Result[Column, StdError]` — `dt.dayofyear` / `day_of_year` (1 to 366), `dt.quarter`, `dt.days_in_month`, `dt.is_leap_year`.
- `column_day_of_week(column: Column) -> Result[Column, StdError]` — `dt.dayofweek` under its other name (Monday is 0).
- `column_isocalendar(column: Column) -> Result[Frame, StdError]`, `column_is_month_start(column: Column) -> Result[Column, StdError]`, `column_is_month_end(column: Column) -> Result[Column, StdError]`, `column_is_quarter_start(column: Column) -> Result[Column, StdError]`, `column_is_quarter_end(column: Column) -> Result[Column, StdError]`, `column_is_year_start(column: Column) -> Result[Column, StdError]`, `column_is_year_end(column: Column) -> Result[Column, StdError]` — `dt.isocalendar()`: a frame of `year`, `week` (1 to 53) and `day` (Monday is 1) by ISO 8601.
- `column_day_name(column: Column) -> Result[Column, StdError]`, `column_month_name(column: Column) -> Result[Column, StdError]` — `dt.day_name()` and `dt.month_name()` in English, pandas' default locale.
- `column_day_name_in(column: Column, locale: Text) -> Result[Column, StdError]`, `column_month_name_in(column: Column, locale: Text) -> Result[Column, StdError]` — The `locale` forms accept the English locales (`en`, `en_US`, `en_GB`, `C`);
- `column_strftime(column: Column, format: Text) -> Result[Column, StdError]` — `dt.strftime(format)` with Python's directives (`%Y %y %C %m %d %e %H %I %M %S %f %p %a %A %b %B %h %j %U %W %w %u %G %g %V %z %Z %% %n %t %F %D %T %R %c %x %X`;
- `column_floor_time(column: Column, freq: Text) -> Result[Column, StdError]`, `column_ceil_time(column: Column, freq: Text) -> Result[Column, StdError]`, `column_round_time(column: Column, freq: Text) -> Result[Column, StdError]`, `column_normalize_time(column: Column) -> Result[Column, StdError]` — `dt.floor(freq)`, `dt.ceil(freq)`, `dt.round(freq)` for fixed frequencies from the Unix epoch, and `dt.normalize()` (midnight of the same day).
- `column_date_part(column: Column) -> Result[Column, StdError]`, `column_time_part(column: Column) -> Result[Column, StdError]` — `dt.date`: the day of each timestamp as a `date` column; `dt.time`: the time of day as a `time` column.
- `column_duration_days(column: Column) -> Result[Column, StdError]`, `column_duration_seconds(column: Column) -> Result[Column, StdError]`, `column_duration_microseconds(column: Column) -> Result[Column, StdError]`, `column_duration_nanoseconds(column: Column) -> Result[Column, StdError]` — `dt.days`, `dt.seconds` (0 to 86399), `dt.microseconds` (0 to 999999), `dt.nanoseconds` (0 to 999) of a duration:
- `column_duration_components(column: Column) -> Result[Frame, StdError]` — `dt.components`: a frame of `days hours minutes seconds milliseconds microseconds nanoseconds`.
- `column_total_seconds(column: Column) -> Result[Column, StdError]` — `dt.total_seconds()`:
- `column_epoch(column: Column, unit: Text) -> Result[Column, StdError]` — The time since 1970-01-01 in `unit` (`s`, `ms`, `us`, `ns`), rounded down, as an `i64` column.
- `column_from_epoch(column: Column, unit: Text) -> Result[Column, StdError]` — `to_datetime(values, unit=...)`:
- `record BusinessCalendar` — Which weekdays count (Monday first) and which days do not (days since 1970-01-01), as numpy's `busdaycalendar`.
- `business_calendar() -> BusinessCalendar`, `calendar_with_weekmask(calendar: BusinessCalendar, weekmask: List[Bool]) -> BusinessCalendar`, `calendar_with_holidays(calendar: BusinessCalendar, holidays: List[Int]) -> BusinessCalendar` — Monday to Friday, no holidays.
- `column_is_business_day(column: Column, calendar: BusinessCalendar) -> Result[Column, StdError]` — `np.is_busday` over a `timestamp` or `date` column:

**`src/timestamp_parse.gu`** `pd.to_datetime` in full: strptime formats of Python's directives (`%Y %y %m %d %e %H %I %M %S %f %p %a %A %b %B %h %j %z %Z %U %W %w %u %G %g %V %%`, `%T %F %D %R`), ISO 8601, `mixed` (each value read on its own, `dayfirst` and `yearfirst` deciding the order of ambiguous numbers), numbers since an origin in a unit (Excel serial dates are `unit` `D` from `1899-12-30`), a frame of year/month/day columns, `errors` of `raise` or `coerce`. Pure Guion: no dependence on `std:time`'s parser.

- `record DatetimeOptions`, `datetime_options() -> DatetimeOptions`, `datetime_with_format(options: DatetimeOptions, value: Text) -> DatetimeOptions`, `datetime_with_errors(options: DatetimeOptions, value: Text) -> DatetimeOptions`, `datetime_with_dayfirst(options: DatetimeOptions, value: Bool) -> DatetimeOptions`, `datetime_with_yearfirst(options: DatetimeOptions, value: Bool) -> DatetimeOptions`, `datetime_with_utc(options: DatetimeOptions, value: Bool) -> DatetimeOptions`, `datetime_with_unit(options: DatetimeOptions, value: Text) -> DatetimeOptions`, `datetime_with_origin(options: DatetimeOptions, value: Text) -> DatetimeOptions`, `datetime_with_exact(options: DatetimeOptions, value: Bool) -> DatetimeOptions` — `format`: empty (ISO 8601 and the common layouts), `ISO8601`, `mixed` or a strptime format. `errors`: `raise` (the first value that does not read is `E_FRAME_VALUE`) or `coerce` (missing). `dayfirst` / `yearfirst` order ambiguous numbers. `utc` tags the result UTC. `unit` (`D s ms us ns`, empty is `ns`) and `origin` (`unix` o...
- `column_to_datetime_with(column: Column, options: DatetimeOptions) -> Result[Column, StdError]` — `pd.to_datetime(column, ...)` of a text column (read by `format`), a number column (read by `unit` and `origin`), a `date` column or a `timestamp` column (kept;
- `column_to_datetime(column: Column) -> Result[Column, StdError]` — `pd.to_datetime(column)` with pandas' defaults:
- `frame_to_datetime(frame: Frame, part_names: Map[Text, Text]) -> Result[Column, StdError]` — `pd.to_datetime(frame)`:
- `column_from_excel_dates(column: Column) -> Result[Column, StdError]` — Excel's serial dates (days since 1899-12-30, a fraction is the time of day) as a `timestamp` column.

### Missing data

**`src/missing.gu`** Missing data: fill, forward and backward fill, drop with options, replace, row counts, combine_first and update. Interpolation is in `interpolate.gu`.

- `column_fill(column: Column, scalar: Scalar) -> Result[Column, StdError]` — `fillna(value)`: a missing row takes `scalar`, of any kind. A category column only takes one of its categories (`E_FRAME_VALUE` otherwise, as pandas).
- `column_fill_column(column: Column, other: Column) -> Result[Column, StdError]` — `Series.fillna(other)`:
- `column_fill_limit(column: Column, scalar: Scalar, limit: Int) -> Result[Column, StdError]` — `fillna(value, limit=n)`:
- `frame_fill(frame: Frame, values: Map[Text, Scalar]) -> Result[Frame, StdError]` — `DataFrame.fillna({"a":
- `column_ffill(column: Column) -> Result[Column, StdError]`, `column_bfill(column: Column) -> Result[Column, StdError]` — `ffill()` and `bfill()`:
- `column_ffill_with(column: Column, limit: Option[Int], limit_area: Text) -> Result[Column, StdError]`, `column_bfill_with(column: Column, limit: Option[Int], limit_area: Text) -> Result[Column, StdError]` — `ffill(limit=, limit_area=)`:
- `frame_ffill(frame: Frame, names: List[Text]) -> Result[Frame, StdError]`, `frame_bfill(frame: Frame, names: List[Text]) -> Result[Frame, StdError]` — `DataFrame.ffill()` / `bfill()` over the named columns (all when `names` is empty).
- `frame_drop_missing_with(frame: Frame, names: List[Text], how: Text, thresh: Option[Int]) -> Result[Frame, StdError]` — `dropna(how=, thresh=, subset=)`:
- `frame_drop_missing_columns(frame: Frame, how: Text, thresh: Option[Int]) -> Result[Frame, StdError]`, `column_has_missing(column: Column) -> Bool` — `dropna(axis=1, how=, thresh=)`:
- `frame_count_rows(frame: Frame, names: List[Text]) -> Result[Column, StdError]` — `DataFrame.count(axis=1)`:
- `column_replace(column: Column, old: Scalar, new: Scalar) -> Result[Column, StdError]` — `replace(old, new)`: every cell equal to `old` becomes `new` (a missing `old` replaces the missing cells).
- `column_replace_map(column: Column, olds: List[Scalar], news: List[Scalar]) -> Result[Column, StdError]` — `replace([a, b], [x, y])` and `replace({a:
- `column_replace_regex(column: Column, pattern: Text, repl: Text) -> Result[Column, StdError]` — `replace(pattern, repl, regex=True)`:
- `frame_replace_column(frame: Frame, name: Text, old: Scalar, new: Scalar) -> Result[Frame, StdError]` — `df.replace({"col": {old: new}})` for one column.
- `frame_replace(frame: Frame, names: List[Text], old: Scalar, new: Scalar) -> Result[Frame, StdError]` — `df.replace(old, new)` over every column (`names` empty) or the named ones.
- `frame_combine_first(a: Frame, b: Frame) -> Result[Frame, StdError]` — `a.combine_first(b)`:
- `frame_update(frame: Frame, other: Frame, overwrite: Bool) -> Result[Frame, StdError]` — `a.update(b, overwrite=)`:

**`src/interpolate.gu`** `Series.interpolate`: the NaN-filling methods of pandas and the spline family of SciPy, in Guion.

- `record InterpolateOptions` — What `column_interpolate_with` does:
- `interpolate_options() -> InterpolateOptions`, `interpolate_with_method(options: InterpolateOptions, value: Text) -> InterpolateOptions` — method `linear`, no limit (-1), direction `forward`, area unrestricted (empty).
- `interpolate_with_order(options: InterpolateOptions, value: Int) -> InterpolateOptions` — order: the degree of `spline` and `polynomial` (`order`).
- `interpolate_with_limit(options: InterpolateOptions, value: Int) -> InterpolateOptions` — limit: the most consecutive missing rows filled, -1 for no limit (`limit`).
- `interpolate_with_limit_direction(options: InterpolateOptions, value: Text) -> InterpolateOptions` — limit_direction: `forward`, `backward` or `both` (`limit_direction`); empty is `forward` (`backward` for `bfill`).
- `interpolate_with_limit_area(options: InterpolateOptions, value: Text) -> InterpolateOptions` — limit_area: `inside` fills only between present values, `outside` only beyond them (`limit_area`).
- `column_interpolate_with(column: Column, x: Column, options: InterpolateOptions) -> Result[Column, StdError]` — `Series.interpolate(method, limit, limit_direction, limit_area)` with `x` the index values for the methods that use them (an empty column, or any column of another length, means the row positions 0, 1, 2, ...).
- `column_interpolate(column: Column, method: Text) -> Result[Column, StdError]` — `interpolate(method)` on the row positions with no limit.
- `frame_interpolate(frame: Frame, names: List[Text], options: InterpolateOptions) -> Result[Frame, StdError]` — `DataFrame.interpolate(method)` over the named numeric columns (all the numeric columns when `names` is empty).

### Sorting, ranking and selection by order

**`src/rank.gu`** Ordering a column: sort, argsort, rank, searchsorted, monotonic and unique tests, and the position of the smallest and largest value.

- `record OrderKey`, `order_key(column: Column) -> Result[OrderKey, StdError]` — A number per row that orders the rows like the values, equal for equal values, and which rows are present.
- `column_sort_order(column: Column, ascending: Bool, na_first: Bool) -> Result[Array[i64], StdError]` — The row positions in order:
- `column_sort(column: Column, ascending: Bool, na_first: Bool) -> Result[Column, StdError]` — `Series.sort_values(ascending, na_position)`:
- `column_argsort(column: Column, ascending: Bool) -> Result[Array[i64], StdError]` — `Series.argsort()`: the row positions in sorted order, ties by position, missing rows last (pandas 3.1; `ascending` false gives the descending order, the missing rows still last).
- `column_rank(column: Column, options: RankOptions) -> Result[Column, StdError]` — `Series.rank(method, ascending, na_option, pct)` as an `f64` column (a missing value is missing under `na_option` `keep`).
- `frame_rank(frame: Frame, names: List[Text], options: RankOptions) -> Result[Frame, StdError]` — `DataFrame.rank(...)` of the named columns (all when `names` is empty;
- `column_searchsorted(column: Column, values: Column, side: Text) -> Result[Array[i64], StdError]` — `Series.searchsorted(values, side)`:
- `column_is_monotonic(column: Column, increasing: Bool, strict: Bool) -> Result[Bool, StdError]` — `is_monotonic_increasing` / `is_monotonic_decreasing`, and with `strict` the same without equal neighbours (`is_unique` as well when sorted).
- `column_is_unique(column: Column) -> Result[Bool, StdError]` — `Series.is_unique`: no value appears twice (a missing value counts as a value).
- `column_argmin(column: Column) -> Result[Option[Int], StdError]`, `column_argmax(column: Column) -> Result[Option[Int], StdError]` — `Series.argmin()` / `argmax()` (skipna):
- `column_idxmin(column: Column, index: Column) -> Result[Scalar, StdError]`, `column_idxmax(column: Column, index: Column) -> Result[Scalar, StdError]` — `Series.idxmin()` / `idxmax()`:
- `frame_idxmin(frame: Frame, names: List[Text]) -> Result[Frame, StdError]`, `frame_idxmax(frame: Frame, names: List[Text]) -> Result[Frame, StdError]` — `DataFrame.idxmin()` / `idxmax()`:

### Statistics

**`src/stats.gu`** Statistics of one column: reductions with options (skipna, min_count, ddof), quantiles, mode, distinct values and their counts, minimum, maximum, sum and mean of every kind that has them, `between`, duplicates, and shifted and differenced columns.

- `column_stat_with(column: Column, func: Text, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_sum_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_prod_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_mean_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_median_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_min_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_max_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_std_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_var_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_sem_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_skew_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]`, `column_kurt_with(column: Column, options: ReduceOptions) -> Result[Option[Float64], StdError]` — The reduction `func` (`sum prod mean median min max std var sem skew kurt count nunique`) with the options of `ReduceOptions` (`skipna`, `min_count`, `ddof`), as pandas'.
- `column_prod(column: Column, min_count: Int) -> Result[Option[Float64], StdError]` — `prod(min_count)`: the product of the present values (1.0 for none unless `min_count` asks for more).
- `column_sem(column: Column, ddof: Int) -> Result[Option[Float64], StdError]`, `column_skew(column: Column) -> Result[Option[Float64], StdError]`, `column_kurt(column: Column) -> Result[Option[Float64], StdError]` — `sem(ddof)`, `skew()`, `kurt()`:
- `column_std_ddof(column: Column, ddof: Int) -> Result[Option[Float64], StdError]`, `column_var_ddof(column: Column, ddof: Int) -> Result[Option[Float64], StdError]` — `std(ddof)` and `var(ddof)`.
- `column_dense_codes(column: Column) -> Result[Array[i64], StdError]` — One code per row, equal for equal values, numbered by first appearance;
- `column_nunique(column: Column, dropna: Bool) -> Result[Int, StdError]` — `Series.nunique(dropna)`:
- `frame_nunique(frame: Frame) -> Result[Frame, StdError]` — `DataFrame.nunique()`:
- `column_mode(column: Column, dropna: Bool) -> Result[Column, StdError]` — `Series.mode(dropna)`:
- `frame_mode(frame: Frame, names: List[Text]) -> Result[Frame, StdError]` — `DataFrame.mode()`: a frame with each named column's modes (all columns when `names` is empty); shorter columns are missing at the end.
- `column_quantiles(column: Column, qs: List[Float64], interpolation: Text) -> Result[Column, StdError]` — `Series.quantile(q)` for several `q`:
- `frame_quantile(frame: Frame, names: List[Text], qs: List[Float64], interpolation: Text) -> Result[Frame, StdError]` — `DataFrame.quantile(q)`:
- `column_value_counts_with(column: Column, options: ValueCountsOptions) -> Result[Frame, StdError]` — `Series.value_counts(...)` with its options.
- `column_min_scalar(column: Column) -> Result[Scalar, StdError]`, `column_max_scalar(column: Column) -> Result[Scalar, StdError]` — `Series.min()` / `max()` (skipna) as a scalar of the column's kind:
- `column_sum_scalar(column: Column) -> Result[Scalar, StdError]` — `Series.sum()` (skipna) as a scalar:
- `column_mean_scalar(column: Column) -> Result[Scalar, StdError]` — `Series.mean()` (skipna) as a scalar:
- `column_median_scalar(column: Column) -> Result[Scalar, StdError]` — `Series.median()` of a timestamp, date, time or duration column (the midpoint of the two middle values, rounded to the unit), or of a number column as an `f64`;
- `column_between_with(column: Column, low: Scalar, high: Scalar, inclusive: Text) -> Result[Column, StdError]` — `Series.between(left, right, inclusive)`:
- `column_duplicated(column: Column, keep: Text) -> Result[Array[bool], StdError]` — `Series.duplicated(keep)`:
- `column_drop_duplicates(column: Column, keep: Text) -> Result[Column, StdError]` — `Series.drop_duplicates(keep)`:
- `column_shift(column: Column, periods: Int, fill: Option[Scalar]) -> Result[Column, StdError]` — `Series.shift(periods, fill_value)`:
- `column_diff(column: Column, periods: Int) -> Result[Column, StdError]` — `Series.diff(periods)`:
- `column_pct_change(column: Column, periods: Int) -> Result[Column, StdError]` — `Series.pct_change(periods)`:
- `frame_shift(frame: Frame, names: List[Text], periods: Int) -> Result[Frame, StdError]` — `DataFrame.shift(periods)` of the named columns (all columns when `names` is empty);
- `frame_shift_many(frame: Frame, name: Text, periods: List[Int]) -> Result[Frame, StdError]` — `Series.shift(periods=[...])` (pandas 2.1+):

**`src/correlate.gu`** Correlation and covariance between columns and between the columns of a frame.

- `column_corr_with(a: Column, b: Column, method: Text, min_periods: Int) -> Result[Option[Float64], StdError]`, `column_corr(a: Column, b: Column, method: Text) -> Result[Option[Float64], StdError]` — `Series.corr(other, method, min_periods)`.
- `column_cov_with(a: Column, b: Column, ddof: Int, min_periods: Int) -> Result[Option[Float64], StdError]`, `column_cov(a: Column, b: Column, ddof: Int) -> Result[Option[Float64], StdError]` — `Series.cov(other, min_periods, ddof)`.
- `column_autocorr(column: Column, lag: Int) -> Result[Option[Float64], StdError]` — `Series.autocorr(lag)`:
- `frame_corr(frame: Frame, method: Text, min_periods: Int) -> Result[Frame, StdError]` — `DataFrame.corr(method, min_periods)`:
- `frame_cov(frame: Frame, min_periods: Int, ddof: Int) -> Result[Frame, StdError]` — `DataFrame.cov(min_periods, ddof)`.
- `frame_corrwith(frame: Frame, other: Frame, method: Text) -> Result[Frame, StdError]` — `DataFrame.corrwith(other, method)` (axis 0, `drop` false):

**`src/describe.gu`** Describing a frame: `describe` with its options, whole-frame and row-wise reductions, `info`, memory usage, and counts of present values.

- `frame_describe_with(frame: Frame, options: DescribeOptions) -> Result[Frame, StdError]` — `DataFrame.describe(percentiles, include, exclude)`.
- `column_describe(column: Column) -> Result[Frame, StdError]` — `Series.describe()`: the statistics of one column, as a frame of `statistic` and one column named like it.
- `frame_reduce_columns(frame: Frame, names: List[Text], func: Text, options: ReduceOptions) -> Result[Frame, StdError]`, `frame_reduce(frame: Frame, func: Text, options: ReduceOptions) -> Result[Frame, StdError]` — `df.sum()`, `mean`, `min`, `max`, `std`, `var`, `median`, `count`, `prod`, `sem`, `skew`, `kurt`, `nunique` over the named columns (the number and `bool` columns when `names` is empty):
- `frame_count(frame: Frame) -> Result[Frame, StdError]` — `DataFrame.count()`: a frame of `column` and `count` (the number of present values of each column).
- `frame_row_reduce(frame: Frame, names: List[Text], func: Text, options: ReduceOptions) -> Result[Column, StdError]` — `df.sum(axis=1)` and the others:
- `column_memory_bytes(column: Column) -> Int` — The bytes the column holds:
- `frame_memory_usage(frame: Frame) -> Result[Frame, StdError]` — `DataFrame.memory_usage()`:
- `frame_size(frame: Frame) -> Int` — `DataFrame.size`: rows times columns.
- `frame_is_empty(frame: Frame) -> Bool` — `DataFrame.empty`: no rows or no columns.
- `frame_info_with(frame: Frame, counts: Bool) -> Text`, `frame_info(frame: Frame) -> Text` — `DataFrame.info()` as text, laid out as pandas':

**`src/hash.gu`** Row hashes that equal pandas' `hash_array` and `hash_pandas_object` bit for bit.

- `siphash24(data: Bytes) -> Int` — SipHash-2-4 of `data` under the 16-byte key `0123456789123456`.
- `column_hash(column: Column) -> Result[Array[i64], StdError]` — `pd.util.hash_array` of the column as signed `i64` (see the file comment).
- `frame_hash_rows(frame: Frame, names: List[Text]) -> Result[Array[i64], StdError]` — `pd.util.hash_pandas_object(df, index=False)`:

### Running computations

**`src/window.gu`** Running and rolling computations over a numeric column.

- `column_cumsum(column: Column) -> Result[Column, StdError]` — The running total of a numeric column.
- `column_rolling_sum(column: Column, window: Int) -> Result[Column, StdError]`, `column_rolling_mean(column: Column, window: Int) -> Result[Column, StdError]` — The sum of each run of `window` rows, ending at the row;
- `column_cumsum_with(column: Column, skipna: Bool) -> Result[Column, StdError]` — `cumsum(skipna)`: like `column_cumsum`, and with `skipna` false every row from the first missing one on is missing.
- `column_cumprod_with(column: Column, skipna: Bool) -> Result[Column, StdError]`, `column_cumprod(column: Column) -> Result[Column, StdError]` — `cumprod(skipna)`: the running product of an `i64` or `f64` column (`i64` stays `i64`; a product outside the 64-bit range raises `R_ARRAY_OVERFLOW`). A missing row stays missing and is skipped; with `skipna` false every row from the first missing one on is missing.
- `column_cummax_with(column: Column, skipna: Bool) -> Result[Column, StdError]`, `column_cummin_with(column: Column, skipna: Bool) -> Result[Column, StdError]`, `column_cummax(column: Column) -> Result[Column, StdError]`, `column_cummin(column: Column) -> Result[Column, StdError]` — `cummax(skipna)` / `cummin(skipna)`:
- `column_cumcount(column: Column, ascending: Bool) -> Column` — `cumcount(ascending)`:
- `frame_cumsum(frame: Frame, names: List[Text]) -> Result[Frame, StdError]`, `frame_cumprod(frame: Frame, names: List[Text]) -> Result[Frame, StdError]`, `frame_cummax(frame: Frame, names: List[Text]) -> Result[Frame, StdError]`, `frame_cummin(frame: Frame, names: List[Text]) -> Result[Frame, StdError]` — The frame forms: the named columns (all numeric ones when `names` is empty) replaced by their running values.

### Nested kinds

**`src/nested.gu`** Accessors for the nested kinds: the `.list` accessor on `list` columns, the `.struct` accessor on `struct` columns, key and value access on `map` columns, and building nested columns from others.

- `column_list_len(column: Column) -> Result[Column, StdError]` — `.list.len()`: the number of elements of each list (missing for a missing row), as `i64`.
- `column_list_get(column: Column, index: Int) -> Result[Column, StdError]` — `.list[i]`: the element at position `index` of each list, counted from the end when negative. A present list with no such position is `E_FRAME_VALUE` (pyarrow's `IndexError`); a missing list gives a missing element.
- `column_list_slice(column: Column, start: Int, stop: Option[Int], step: Int) -> Result[Column, StdError]` — `.list[start:stop:step]`:
- `column_list_flatten(column: Column) -> Result[Column, StdError]` — `.list.flatten()`: the elements of every list one after another; a missing list gives none.
- `column_struct_kinds(column: Column) -> Result[Map[Text, Text], StdError]` — `.struct.dtypes`: each field's name and kind.
- `column_struct_names(column: Column) -> Result[List[Text], StdError]` — The field names of a struct, in order.
- `column_struct_field(column: Column, name: Text) -> Result[Column, StdError]` — `.struct.field(name)`:
- `column_struct_field_at(column: Column, index: Int) -> Result[Column, StdError]` — `.struct.field(index)`:
- `column_struct_field_path(column: Column, path: List[Text]) -> Result[Column, StdError]` — `.struct.field([a, b, c])`:
- `column_struct_explode(column: Column) -> Result[Frame, StdError]` — `.struct.explode()`: a frame with one column per field.
- `frame_to_struct(frame: Frame, names: List[Text], name: Text) -> Result[Column, StdError]` — Combine columns into a `struct` column of the given name, one field each (no missing rows).
- `column_from_lists(name: Text, rows: List[Option[Column]]) -> Result[Column, StdError]` — A `list` column from a column per row (a missing row is `None`), for every element kind.
- `column_map_keys(column: Column) -> Result[Column, StdError]`, `column_map_values(column: Column) -> Result[Column, StdError]` — Key access on a `map` column.
- `column_map_lookup(column: Column, key: Scalar) -> Result[Column, StdError]` — `.map` lookup: the value of `key` in each row's map (the first entry with that key), missing where the row is missing or has no such key.

### How missing values and options behave, and where Guion differs from pandas

- Missing values (NA-12): `i64` is nullable, so `i64 / i64` is `f64` with a missing value where either side is missing, and `i64 + i64` stays `i64` with a missing value; a comparison that gives a `bool` column (`column_compare_columns_column`, `column_compare_column`, `frame_compare`) is missing where either side is missing (`missing == missing` is missing, not true), while the `Array[bool]` mask forms (`column_compare_columns`, `column_compare`) are false there. Reductions skip missing values unless `ReduceOptions.skipna` is false; `min_count` and `ddof` act as in pandas. Every `_with` reduction in `stats.gu` takes a `ReduceOptions`.
- Division by zero is `E_FRAME_VALUE` (pandas gives `inf` or `NaN`); the `_or_missing` forms and `column_pct_change` give a missing value instead.
- `str` methods work on `text` and on a `category` of text (K-12), as pandas applies `.str` to a categorical; the result of a method that returns text is a `text` column.
- `column_argsort` follows pandas 3.1: the row positions in sorted order, the missing rows last. `column_rank` returns `f64` for every method (pandas gives `UInt64` for `min`, `max`, `first` and `dense` of nullable data; the values are equal). `frame_describe_with` does not add a 50% row to a percentile list that lacks it (pandas 3.1.1 does not either).
- `column_interpolate` `spline` is the interpolating spline (`UnivariateSpline` with `s=0`); pandas 3.1.1 leaves SciPy's smoothing factor on for `spline`, so compare with `spline(order=k, s=0)`. Float arrays cannot hold NaN, so a spline value that is not defined outside the present points is left missing.
- `frame_cov` and `column_cov`: as pandas, `ddof` of `frame_cov` is ignored (the divisor is `n - 1`) when any column has a missing value.
- `column_strftime` implements Python's directives itself; `column_day_name` and `column_month_name_in` know the English locales only; the parts of a time-zone-aware timestamp are read in UTC until the zone lookup from an instant exists.
- Hashes (`column_hash`, `frame_hash_rows`) equal `pd.util.hash_array` and `hash_pandas_object(index=False)` bit for bit for the kinds pandas hashes (integers, floats, `bool`, text, category, timestamp, duration); the others hash their stored integers.

## Files

- `frame_read_csv(path)` reads a file with a header row and pandas' defaults: the missing texts are pandas' list (`""`, `#N/A`, `#N/A N/A`, `#NA`, `-1.#IND`, `-1.#QNAN`, `-NaN`, `-nan`, `1.#IND`, `1.#QNAN`, `<NA>`, `N/A`, `NA`, `NULL`, `NaN`, `None`, `n/a`, `nan`, `null`); `csv_read_options_legacy_na()` keeps only the empty field as missing, as earlier versions did. Each column's kind is the first of `i64`, `f64`, `bool` (`true`/`false`, `True`/`False`, `TRUE`/`FALSE`) and `text` that holds every non-missing value; integers beyond the `i64` range make the column `f64` (pandas keeps Python integers there), and a column with no value at all is `f64` with every value missing. Blank lines are skipped; a leading byte-order mark is not part of the first column name. `frame_read_csv_with(path, {"name": "kind"})` fixes kinds; a value that does not fit is `E_FRAME_PARSE`, naming the column and the line. A column with `inf`, `-inf` or `Infinity` in it is a `text` column (a `f64` column holds no infinity, and `nan` is a missing value): to get numbers from it, read it as `text`, replace the infinite values with `column_replace` (or drop those rows), and turn the column into numbers with `column_cast(column, "f64")`; asking for `f64` is an `Err` that names the column and the line of the first infinity. Every other option of `read_csv` is in "Text input and output" below.
- `frame_read_jsonl(path)` reads one JSON object per line; any other JSON value is `E_FRAME_PARSE`. The columns are the keys of every object, in the order they are first seen, as pandas' `read_json(lines=True)` has them: the first line's keys in the order its text writes them, then the keys each later line adds, in the order that line writes them; an object without a key has a missing value there. A missing key or `null` is missing; kinds follow the JSON types, and integers mixed with other numbers become `f64`. Nested values become their JSON text. `frame_read_json` reads every orient and is documented below.
- `frame_write_csv(frame, path)` writes a header and the rows, each record ending in a newline; missing values are empty fields and floats are written as Python writes them (`1.0`, `1e+20`, `1.5e-07`), so the file reads back with the same kinds and values. An empty text value is written as `""`, so it reads back as empty text, distinct from missing. It writes no row numbers (`frame_write_csv_opts` is `to_csv` with every option).
- `frame_show(frame, max_rows)` returns an aligned table with a `[rows x columns]` footer, showing the first and last rows with a `…` row when there are more than `max_rows`. Columns are aligned by display width (East Asian wide characters count as 2, combining marks as 0), and a newline or tab in a value shows as `\n` or `\t`.
- `frame_write_jsonl(frame, path)` writes one JSON object per row in column order, with no spaces and `null` for a missing value, and returns the number of rows. It is `to_json(orient="records", lines=True)` with `date_format="iso"`: dates are ISO text, a float is the shortest text that reads back the same, and text keeps its non-ASCII characters (`frame_write_json_with` writes pandas' own text: epoch milliseconds, ten decimals, `\uXXXX`). The file is written through a streaming writer (`fs_open_writer` of `std:fs`) 20,000 rows at a time, so a frame whose file is larger than `max_text_bytes` or `max_file_bytes` (16 MiB each by default) writes with the default limits. `frame_read_jsonl` reads the file back with the same values and the same column order; a column whose every value was missing comes back as `i64`.

### Parquet

- `frame_read_parquet(path)` reads every column of a Parquet file, and `frame_read_parquet_columns(path, ["name", ...])` only the named ones, in the order given (an empty list reads them all; a name that is not in the file is `E_PARQUET_COLUMN`). The file is read one row group at a time and a text column is merged into one dictionary in order of first appearance, so text stays as codes and a dictionary from file to frame. A null is a missing value.
- `frame_write_parquet(frame, path)` writes a file with Snappy pages, as pandas and pyarrow do, and `frame_write_parquet_with(frame, path, codec)` with `"none"`, `"snappy"`, `"gzip"`, `"zstd"`, `"brotli"` (quality 4, 4 MiB window) or `"lz4_raw"` (any other name is `E_PARQUET_ARGUMENT`). Both return the number of rows written. The file holds row groups of at most 1,048,576 rows, every column optional, data pages of about 1 MiB, dictionary-encoded text and per-chunk statistics; pyarrow, pandas and DuckDB read it, and writing the same frame twice gives the same bytes. A frame with no column writes a file with no column and no rows, as pyarrow does. The file is written through a sibling temporary file and renamed into place, so a failed write leaves nothing behind.
- What a column is read as: `INT32`, `INT64`, every signed or unsigned `INT(8, 16, 32)` and `TIME` (microseconds since midnight) as `i64`; `UINT_64` as `i64`, a value above the largest `i64` being `E_PARQUET_VALUE`; `FLOAT`, `DOUBLE`, `FLOAT16` and `DECIMAL` as `f64` (a decimal becomes the nearest `f64`, which is exact up to 15 significant digits); `BOOLEAN` as `bool`; `STRING`, `ENUM`, `JSON`, `UUID` (as `8-4-4-4-12` hexadecimal text) and `BYTE_ARRAY` holding UTF-8 as `text`; `TIMESTAMP` in milliseconds, microseconds or nanoseconds, `INT96` and `DATE` as `timestamp` (microseconds since the epoch; nanoseconds are floored to a microsecond, a date is midnight UTC). A timestamp written with `isAdjustedToUTC` false reads as the same wall-clock microseconds, as pandas' `datetime64[us]` with no zone does. A `timestamp` column is written as `TIMESTAMP(MICROS, isAdjustedToUTC=true)`.
- Codecs read: uncompressed, Snappy, gzip, zstd, Brotli, `LZ4_RAW` and the Hadoop-framed `LZ4`. Encodings read: PLAIN, RLE, dictionary, `DELTA_BINARY_PACKED`, `DELTA_LENGTH_BYTE_ARRAY`, `DELTA_BYTE_ARRAY` and `BYTE_STREAM_SPLIT`, in data pages of versions 1 and 2.
- Refused: any other encoding or codec, a group with no field (it holds no values), BSON, INTERVAL, a column of only nulls (`UNKNOWN`) and a `UINT_64` value frames cannot hold (`E_PARQUET_UNSUPPORTED`, naming the column, or `E_PARQUET_VALUE` for the value, which names the row). A float column holds NaN as a missing value and no infinity: a NaN in a float column of a Parquet, Arrow or Feather file reads as a missing cell, and an infinity is an `Err` (`E_PARQUET_VALUE` or `E_FRAME_PARSE`) naming the column and the first row, with the way out (read the other columns by naming them). A NaN under a null stays missing; an infinity under a null is ignored; a NaN inside a list or struct is missing too and an infinity inside one names the top-level column and its row (`column `l`: row 3 of the file ...`). A row group with a NaN is never skipped for its statistics (a NaN in a minimum or maximum is dropped), and a filter on a float column never matches a missing row (so `x != 0` leaves out the rows whose `x` is NaN, where pyarrow's dataset filters count NaN as a number that is not 0; the NaN rule above is the reason, and a filter that should keep them can test `is_missing` on the frame afterwards). A pandas range index that is not the plain `0, 1, 2, ...` (a start or step of its own, or a name) is the index column of a read that uses the `pandas` metadata (`__index_level_0__` when it has no name), as pandas rebuilds it; a range whose length is not the file's rows is dropped, as pandas drops it. A name asked for twice in `frame_read_parquet_columns` is read once and the frame repeats it as `k`, `k.1`. A file that is not Parquet, is cut short or is damaged is `E_PARQUET_FORMAT`; a value that cannot be read as its kind (invalid UTF-8 in a `STRING` column, a `UINT_64` above the largest `i64`, an infinity) is `E_PARQUET_VALUE`, naming the column and the row in the file (counting from 0). A page that decompresses past `[runtime] decompress_limit_bytes` is `E_COMPRESS_LIMIT`.
- Nested, bytes, LZO and encrypted files (artifact format 112): a LIST column is a `list` column, a MAP a `map`, a group a `struct`, to any depth (the three-level forms and the older two-level and `repeated` ones read), and a `BYTE_ARRAY` or `FIXED_LEN_BYTE_ARRAY` column with no annotation is `text` when every value is UTF-8 and `bytes` when one is not. LZO pages (raw or Hadoop-framed) read. `frame_write_parquet` writes `list`, `struct`, `map` and `bytes` columns as LIST, group, MAP and `BYTE_ARRAY` columns that pyarrow, pandas and DuckDB read; a `bytes` column whose every value is UTF-8 reads back as `text`, since the file does not record the difference.
- `frame_read_parquet_with(path, keys)`, `frame_read_parquet_columns_with(path, columns, keys)` and `frame_write_parquet_keyed(frame, path, codec, keys)` read and write files encrypted with Parquet Modular Encryption (`AES_GCM_V1` and `AES_GCM_CTR_V1`, an encrypted or a plaintext footer, one key for the file or one for each column, an AAD prefix stored or supplied). `keys` is a `ParquetKeys` from `std:parquet` (this package re-exports it): `parquet_keys(footer_key)`, `parquet_keys_with_column(keys, "column.path", key)`, `parquet_keys_with_aad_prefix(keys, prefix, store)`, `parquet_keys_ctr(keys)` and `parquet_keys_plaintext_footer(keys)`; a key is 16, 24 or 32 bytes and the caller holds it. A wrong or missing key is `E_PARQUET_KEY`, naming the column that needs one; so are keys given for a file that is not encrypted (it has no encryption metadata), which would otherwise read as plaintext whatever was done to the file.
- Error codes: `E_PARQUET_FORMAT`, `E_PARQUET_UNSUPPORTED`, `E_PARQUET_VALUE`, `E_PARQUET_COLUMN`, `E_PARQUET_ARGUMENT`, `E_PARQUET_SHAPE` and `E_PARQUET_KEY` pass through unchanged (they are not renamed to `E_FRAME_*`), as `R_FILE_NOT_FOUND` and the other file errors do; the `StdError` names the file in `path`. The Parquet functions need a Guion build with artifact format 96 (`std:parquet` is in the release after 0.11.0), and the nested, bytes, LZO and encrypted forms one with artifact format 112.
- Parquet needs the same `files` read and write capabilities the package already declares, and runs in the native runtime only: the browser VM answers `R_HOST_UNSUPPORTED`.

`frame_read_csv` streams the file, so there is no file-size limit for CSV (a single record is still bounded by `max_file_bytes`). Memory is limited by `allocation_limit_bytes` (256 MiB by default); raise it under `[runtime]` in `guion.toml` for very large files.

Not yet provided: time zones other than a fixed offset in the text (and the time-zone lookup from an instant; `column_hour` and the other parts read UTC); rolling functions other than `sum` and `mean`, and `min_periods`, `center` and time-based windows; joins on key columns with different names, `merge_asof` and `resample`; `groupby` with `transform` or `apply`; a pivot that aggregates repeated cells (`pivot_table`); and Arrow files. The column kinds, text methods, date and time parts and formatting, parsing, missing-data fills and interpolation, ordering, statistics, hashing, frame arithmetic and nested accessors that this paragraph used to list are in the next section.

## Speed

On a seeded 1,000,000-row frame (Apple M1 Pro, pandas 3.1.1, outputs checked against pandas; method and every lane in [evaluation/development/frames](../../evaluation/development/frames/README.md)): group `std` and `var` take 0.7 of pandas' time, a right join 0.75, `drop_duplicates` on two keys 0.3, `melt` 0.7, `cumsum` 0.6, `value_counts` 0.08 and the text methods 0.02 to 0.1 (text works once per distinct value); `group` `median` is 1.8 times pandas, `nunique` 1.4, an outer join 1.3, `rolling` mean level, `drop_duplicates` on a column of mostly distinct floats 2.9, `pivot` 3.1, `describe` 3.0 and `column_year` 2.9. Two are slower still: `column_parse_timestamp` (33.8 times, 3.3 s for a million distinct values, one `parse_timestamp_with` call of about 3.1 microseconds per value) and `frame_write_jsonl` (the earlier Python-style writer, kept as `frame_write_jsonl`; `frame_to_json_text` with `lines` writes the same text in 0.5 of pandas' time). Results: `evaluation/development/frames/results_breadth.json`.

## Grouping, index, join, reshape, apply, query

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
  `None` for a missing cell or another kind. An `Instant` counts whole microseconds, so a cell of a nanosecond column is floored to the microsecond; read the cell with `row_get` for the exact value (its `Scalar` carries the nanoseconds in `nanos`).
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
- `fn frame_apply_reduce(frame: Frame, f: fn(Column) -> Scalar) -> Result[Frame, StdError]`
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
| groupby sum (1000 keys), `frame_groupby_agg` | 6 | 6.1 | 1.0x |
| groupby mean (1000 keys) | 6 | 6.4 | 1.0x |
| groupby two keys, sum and mean | 17 | 19.6 | 0.9x |
| merge inner, 1M by 100k, `frame_merge` | 16 | 7.7 | 2.1x |
| merge left, 1M by 100k | 15 | 5.1 | 3.0x |
| pivot_table, 1000 by 10, sum | 18 | 17.9 | 1.0x |
| drop_duplicates on 1M distinct floats | 28 | 13.6 | 2.1x |

The speed round (artifact format 114) added `array_merge_index` (a hash join over the raw key arrays, with a parallel
probe and gather), a parallel `array_take` and a faster `array_factorize`; a single key column no longer has its codes
renumbered. Other lanes of `evaluation/development/frames/programs_round2/` (Guion, pandas): ffill 5 and 2.0,
interpolate 31 and 22.4, rank 49 and 121, cummax 15 and 5.4, hash 8 and 4.8, text_len 13 and 5.0, text_slice 20 and
13.6, text_contains_regex 44 and 53, strftime 220 and 643, describe_all 115 and 63, corr_spearman 103 and 247.
`text_replace` is about 140 against 36.9 (3.8x, from 172): its 1,000,000 results are all distinct, so the cost is
building a million texts. Mapping and hashing now run on all cores; about 80 ms of the rest is making the million
`Text` values (allocator refills and page faults) and dropping them again, which one thread does. The benchmarks are `evaluation/development/frames/programs_group/` (`group.gu`, `group_pd.py`).

## Time zones, windows, time series

Stage 3 of frames round 2 adds time zones to timestamp columns, locale names, rolling, expanding, exponentially weighted and weighted windows, pandas' offsets and frequencies, `date_range`, holiday calendars, resampling and the other time-series reindexing functions. `ewm.gu`, `offsets.gu`, `holidays.gu`, `timeseries.gu` and `weights.gu` are new modules; the rest extend `timestamp.gu` and `window.gu`. Every function below is checked against pandas 3.1.1 (and scipy 1.18 for the window weights) by `tests_time.gu`, built from `evaluation/development/frames/expected_time_*.py`. The runtime's time zone data is tzdata 2026c; the pandas used for the checks reads 2026f, and no date in the checks falls on a rule that differs.

### Time zones (`timestamp.gu`)

A `timestamp` column holds UTC microseconds; the zone is `meta.tz`. Parts (`column_hour`, `column_day_name`, ...), `column_strftime` (`%z` is the zone's offset), `column_floor`, `column_ceil`, `column_round` and `column_normalize` read the local clock of the zone.

- `column_tz(column) -> Option[Text]`: the zone, if the column has one.
- `column_tz_localize(column, zone, ambiguous, nonexistent)`: gives a naive column a zone. `ambiguous` is `raise`, `NaT`, `infer`, `earliest` or `latest`; `nonexistent` is `raise`, `NaT`, `shift_forward`, `shift_backward` or a duration such as `1h` or `-1h`. An error is `E_FRAME_TZ`. `column_tz_localize_flags(column, zone, dst, nonexistent)` takes `ambiguous` as an array of booleans (true for the first, daylight-saving, reading).
- `column_tz_convert(column, zone)`: the same instants on another zone's clock.
- `frame_tz_localize(frame, names, zone)` and `frame_tz_convert(frame, names, zone)`: the same over named columns.
- `column_wall_micros(column)` and `column_from_wall_micros(like, wall, valid, ambiguous, nonexistent)`: the local clock of a column as microseconds and back, for code that does calendar arithmetic on the local clock.
- `zone_offsets(micros, valid, zone)`: the offset in seconds east of UTC at each instant.
- `column_tz_texts(column)`: the values as `2024-03-10 03:00:00-04:00`, for display.
- `column_day_name_in(column, locale)` and `column_month_name_in(column, locale)`: names in `en`, `fr`, `de`, `es`, `it`, `pt`, `nl`, `ja`, `zh`, `ko`, `sv`, `da`, `ru`, `pl` or `tr`, as pandas' `day_name(locale=)` and `month_name(locale=)` give them.

pandas differs from the zone rules in one place: `shift_forward` over a half-hour gap (Lord Howe) gives 03:00 in pandas but the first valid instant, 02:30, here; the test records the rules' answer. 

In tables and files a zone is kept the way pandas keeps it. `frame_show` and the CSV writer give an aware column's wall clock with its offset (`2024-03-01 11:20:30+01:00`, the time always shown, one fraction style for the column); `column_timestamp_display(column, joiner)` gives the same texts (a space) or, with `T`, the UTC instant with a `Z` that `frame_write_jsonl` writes (`2024-03-01T10:20:30.000Z`, as `to_json(date_format="iso")`). The Parquet writer records the zone in the `pandas` key-value metadata and writes an aware column adjusted to UTC and a naive one not; the reader gives a timestamp the zone that metadata names (`Europe/Paris`, `+05:30`), `UTC` for a column the file marks adjusted to UTC with no metadata, and none for a naive column, an INT96 or a date. `column_to_datetime` of text that carries one shared offset gives a column in that zone (`UTC` for `Z`); text with different offsets reads as the same instants on a naive column unless `utc` is set (pandas refuses mixed offsets).

### Rolling, expanding and exponentially weighted windows (`window.gu`, `ewm.gu`)

A window is a `WindowSpec` (`window_spec(n)` with `window_with_min_periods`, `window_with_center`, `window_with_closed`, `window_with_step`, `window_with_window_offset` for a time span such as `"2h"`, and `window_with_on`). The function is a text: `count sum mean median min max first last nunique skew kurt var:DDOF std:DDOF sem:DDOF quantile:Q[:interpolation] rank[:method[:pct]]`.

- `column_rolling(column, spec, func)`, `column_rolling_on(column, times, spec, func)` (a time span read from a timestamp column), `frame_rolling(frame, names, spec, func)`, `column_rolling_agg(column, spec, funcs)` and `column_rolling_apply(column, spec, f)`. `f` is given the present values of each window.
- `column_expanding(column, min_periods, func)`, `frame_expanding(frame, names, min_periods, func)` and `column_expanding_apply(column, min_periods, f)`.
- `window_fixed_bounds(rows, window, center, closed)`, `window_time_bounds(micros, span, center, closed)` and `duration_micros(text)`: the `[start, end)` row ranges a spec gives, for code that runs its own reductions over them.
- `ewm_spec_alpha`, `ewm_spec_com`, `ewm_spec_span`, `ewm_spec_halflife`, with `ewm_with_adjust`, `ewm_with_ignore_na`, `ewm_with_min_periods` and `ewm_with_times` (a half-life in time units, for irregular times): `column_ewm(column, spec, func)` with `mean`, `sum`, `var`, `std` (and `var:bias`, `std:bias`), `column_ewm_times(column, times, spec, func)`, `column_ewm_cov(a, b, spec, bias)`, `column_ewm_corr(a, b, spec)` and `frame_ewm(frame, names, spec, func)`.
- `grouped_rolling(grouped, name, spec, func)`, `grouped_expanding(grouped, name, min_periods, func)` and `grouped_ewm(grouped, name, spec, func)`: the window runs inside each group (it never crosses a group) and the result is in the source frame's row order. `grouped_to_source(grouped, column)` in `group.gu` puts a per-group column back in the source order.

A centred `rank` differs from pandas only on the truncated last window. `apply` functions get the present values only (pandas passes NaN into `raw` functions).

### Weighted windows (`weights.gu`)

`window_weights(win_type, size, params)` gives the weights of scipy's symmetric windows: boxcar, triang, hann, hamming, general_hamming, blackman, blackmanharris, nuttall, flattop, bartlett, parzen, bohman, barthann, cosine, lanczos, exponential (tau), tukey (alpha), gaussian (std), general_gaussian (p, sig), kaiser (beta), kaiser_bessel_derived (beta), taylor (nbar, sll, norm), chebwin (attenuation) and dpss (NW), each checked against scipy at 1e-9. `weighted_window(win_type, window)` with `weighted_with_params`, `weighted_with_min_periods`, `weighted_with_center` and `weighted_with_step`, and `column_rolling_weighted(column, spec, func)` for `sum`, `mean`, `var` and `std` (`var:0`, `std:0` for ddof) are pandas' `rolling(window, win_type=...)`. pandas' weighted `var` gives row `i` the weight `i % window` whatever the window position; `column_rolling_weighted` reproduces that, so its `var` equals pandas' and not the textbook weighted variance. Windows whose end weights are about 1e-17 (blackman of length 3) are rounding noise in pandas and are not matched.

### Frequencies, offsets and `date_range` (`offsets.gu`)

- `freq_parse(text) -> Result[Offset, StdError]` reads pandas 3 frequency strings: `D h min s ms us ns`, `W[-DAY]`, `ME MS SME SMS QE[-MON] QS[-MON] YE[-MON] YS[-MON]`, `B C bh cbh BME BMS CBME CBMS BQE BQS BYE BYS`, `WOM-nDAY`, `LWOM-DAY` and a leading count (`15min`, `2ME`). The removed spellings (`M`, `H`, `T`, `A`, `Y`, `Q`, `BM`, ...) are refused with pandas' message. `freq_text(offset)` is the canonical text.
- Builders: `offset_date_offset(years, months, days, micros)`, `offset_custom_business_day(weekmask, holidays)`, `offset_easter()`, `offset_with_count`, `offset_with_calendar(offset, weekmask, holidays)` and `offset_with_hours(offset, open_minute, close_minute)`.
- `column_add_offset(column, offset, n)`, `column_roll_forward(column, offset)`, `column_roll_back(column, offset)` and `column_is_on_offset(column, offset)` over a column, and `offset_apply`, `offset_roll_forward`, `offset_roll_back` and `offset_is_on` over one instant. Clock steps on an aware column are elapsed time; calendar steps are on the local clock.
- `date_range(start, end, periods, freq)`, `date_range_ending(end, periods, freq)`, `date_range_with(..., options)` with `date_range_options()`, `date_range_with_tz`, `_with_normalize`, `_with_name`, `_with_inclusive` (`both left right neither`) and `_with_unit`, and `bdate_range(start, end, periods, weekmask, holidays)`.
- `offset_fixed_micros`, `offset_is_clock`, `offset_is_end_type`, `offset_range_wall`, `offset_wall_forward`, `offset_wall_back` and `offset_wall_add` serve code that works on wall-clock microseconds.

### Holiday calendars (`holidays.gu`)

pandas' `Holiday` and `AbstractHolidayCalendar`: `holiday_rule(name, month, day)` and `holiday_once(name, year, month, day)`, moved by `holiday_with_weekday(holiday, weekday, n)` (the nth weekday on or after the date, or the last before it when n is negative), `holiday_with_days`, `holiday_with_easter`, `holiday_with_offset` or by an observance with `holiday_with_observance` (`nearest_workday sunday_to_monday next_monday next_monday_or_tuesday previous_friday next_workday previous_workday before_nearest_workday after_nearest_workday weekend_to_monday`), limited with `holiday_with_start`, `holiday_with_end`, `holiday_with_days_of_week` and `holiday_with_excluded`. `holiday_calendar(name, rules)`, `calendar_with_rule`, and the named rules `holiday_us_new_years_day`, `_martin_luther_king`, `_presidents_day`, `_memorial_day`, `_juneteenth`, `_independence_day`, `_labor_day`, `_columbus_day`, `_veterans_day`, `_thanksgiving`, `_christmas`, `holiday_good_friday` and `holiday_easter_monday`; `calendar_us_federal()` is `USFederalHolidayCalendar`. `holiday_days(holiday, from_day, to_day)`, `calendar_holidays(calendar, start, end)` (a timestamp column, a date two rules give appears twice as in pandas), `calendar_holiday_names(calendar, start, end)` (a frame of `date` and `name`), `calendar_business(calendar, start, end)` (a `BusinessCalendar` for `column_is_business_day` and the business-day offsets) and `offset_custom_business_calendar` (a `CustomBusinessDay` over the calendar).

### Resampling and the time-series functions (`timeseries.gu`)

- `frame_resample(frame, time_name, rule, aggs)` and `frame_resample_with(..., options)` (`ResampleOptions`: `resample_with_closed`, `_label`, `_origin`, `_offset`). `aggs` are `"column:function"` with a `frame_group` function (`sum mean min max count std var median first last nunique size`) or `ohlc` (columns `x_open x_high x_low x_close`). Bins follow pandas: fixed-width frequencies count from `origin` (`start_day`, `epoch`, `start`, `end`, `end_day` or a timestamp, plus `offset`), calendar frequencies run between their own dates, month, quarter, year and week ends are closed and labelled on the right, aware columns bin on local midnight for fixed frequencies and on the local calendar for days and longer, and empty bins appear (sum, count, size and nunique give 0, the others missing).
- `grouped_resample(grouped, time_name, rule, aggs)` (GB-12): each group resampled, group keys leading.
- `frame_asfreq(frame, time_name, rule, method)`: the frame on a regular axis (method `ffill`, `bfill`, `nearest` or empty). `frame_upsample(frame, time_name, rule, method)`: `resample(rule).asfreq()` and the fills, and `interpolate` (linear on the bin labels).
- `frame_shift_time(frame, time_name, rule, n)`: `shift(n, freq=rule)`.
- `frame_at_time(frame, time_name, "HH:MM[:SS]")` and `frame_between_time(frame, time_name, start, end, inclusive)`: on the local clock; a start after the end wraps past midnight.
- `column_infer_freq(column)`: `pd.infer_freq` (the empty text when none fits). pandas answers `WOM-4FRI` for a `LWOM-FRI` series that does not reproduce it; that is not mirrored.
- `period_range(start, end, periods, freq)`, `timedelta_range(start, end, periods, freq)`, `interval_range(start, end, periods, freq, closed)` and `interval_range_time(start, end, periods, freq, closed)`.

### Speed of the windows, resampling, pivot, describe and calendar parts (1,000,000 rows, release build, median of seven, milliseconds)

The programs are `evaluation/development/frames/programs_time/time.gu` and `time_pd.py` (run `guion run --allow-clock time.gu`; the data is generated, and the checksums agree with pandas 3.1.1).

| lane | Guion | pandas 3.1.1 | ratio |
| --- | --- | --- | --- |
| rolling sum, window 10 | 12 | 8.5 | 1.4x |
| rolling mean, window 10 | 12 | 7.9 | 1.5x |
| rolling std / var, window 10 | 15 / 15 | 15.9 / 15.2 | 0.9x / 1.0x |
| rolling min / max, window 10 | 18 / 17 | 9.2 / 8.7 | 1.9x |
| rolling max, window 1000 | 18 | 9.0 | 2.0x |
| rolling median, window 10 | 58 | 103 | 0.6x |
| ewm mean / std / sum (span 10) | 9 / 11 / 6 | 5.9 / 8.4 / 4.0 | 1.5x / 1.3x / 1.5x |
| resample 5min, sum and mean | 15 | 7.4 | 2.0x |
| resample ME, sum | 9 | 3.4 | 2.6x |
| pivot (100,000 rows by 10 columns) | 17 | 32 | 0.5x |
| describe (two columns) | 12 | 21 | 0.6x |
| `column_year` | 3 | 4.6 | 0.65x |
| `column_parse_timestamp` with a format, 1M distinct values | about 60 | n/a | was 3,300 |

Seven array kernels (artifact format 114) do this: `array_rolling_min`, `array_rolling_max`, `array_rolling_quantile` and `array_rolling_moments` (sum, mean, var, std, sem of every window in one pass), `array_ewm` (the exponentially weighted recurrences), `array_calendar` (a calendar part of every instant) and `array_select` (order statistics without a full sort). They took rolling std from 79 to 15, ewm mean from 65 to 9, rolling median from 1,335 to 58 and `column_year` from 13 to 3. Resampling over sorted times aggregates by the bin of each row directly (no hashing group); pivot counts a short integer range instead of hashing it; `frame_describe` selects the extremes and quartiles instead of sorting.

### Categoricals (CAT-04)

`frame_sort` follows category order (also for a key that is not `i64`, `f64`, `bool` or `text`), `column_value_counts_with` lists every category in category order with a count of 0 for an unused one (then orders by count, stable; `dropna` false adds the missing rows), `column_min_scalar` and `column_max_scalar` follow the order of an ordered category, a group by a category column can list the unused categories (`group_with_observed(options, false)`), and `column_union_categoricals(columns, sort_categories)` joins category columns into one whose categories are the union of theirs in order of first appearance (or sorted); ordered columns join only when their categories are identical (`E_FRAME_VALUE`), a column of another kind is `E_FRAME_KIND`.

## Text input and output (`source.gu`, `cells.gu`, `csv_io.gu`, `json_io.gu`, `render.gu`, `style.gu`)

### Shared input and output (`source.gu`)

Every reader and writer opens its input and output the same way. `source_read_bytes(path, compression)`, `source_read_text(path, compression, encoding, errors)` and `source_read_utf8(path)` read a file or an `http://` / `https://` address (the package declares the `net` capability; an address is read as text through `http_get`, so a compressed body is read only when the server sends a `Content-Encoding` the client decodes, and an address read with a compression named is `E_FRAME_FORMAT`). `compression` is `infer` (the extension decides: `.gz .bz2 .zst .xz .zip .tar .tar.gz .tgz .tar.bz2 .tar.xz .tar.zst`), `none`, `gzip`, `bz2`, `zstd`, `xz`, `zip`, `tar` or `tar.gz`; a zip or tar archive is read as one file and must hold exactly one. A decompressed size over `source_max_output()` (1 GiB, the runtime's own ceiling) is `E_FRAME_FORMAT`. `source_decode(bytes, encoding, errors, path)` reads any WHATWG encoding label and `latin-1`; `errors` is `strict`, `replace` or `ignore`; a leading byte-order mark is removed. `source_write_text(path, text, compression, encoding, errors, append)` and `source_write_bytes(path, bytes, compression, append)` write plain or compressed files (gzip, bz2, zstd, xz and zip; `append` adds a member to a gzip, bz2, zstd or xz file and is `E_FRAME_FORMAT` for a zip or tar). `source_encode(text, encoding, errors, path)` writes UTF-8, `utf-8-sig`, ASCII, Latin-1 and UTF-16 (`utf-16` little-endian with a mark, as Python writes it). `source_compression(path, compression)` names the compression a path gets, `source_is_url(path)` and `source_pack(bytes, path, compression)` are the pieces. Differences from pandas: writing a tar archive is not supported (write the file, then archive it); an address is text only.

### Text cells to columns (`cells.gu`)

`cells_column(name, cells, rules)`, `cells_frame(names, columns_of_cells, rules)` and `cells_frame_rows(names, rows, rules)` turn text cells into columns with pandas' rules. `cell_rules()` builds the rules with pandas' defaults and `cell_rules_with_na_values`, `_keep_default_na`, `_na_filter`, `_column_na_values`, `_true_values`, `_false_values`, `_thousands`, `_decimal`, `_kinds` (pandas `dtype` by column), `_default_kind`, `_parse_dates`, `_date_format` and `_dayfirst` set one field each. `cells_default_na()` is pandas' list of missing texts (`""`, `#N/A`, `#N/A N/A`, `#NA`, `-1.#IND`, `-1.#QNAN`, `-NaN`, `-nan`, `1.#IND`, `1.#QNAN`, `<NA>`, `N/A`, `NA`, `NULL`, `NaN`, `None`, `n/a`, `nan`, `null`). A column is `i64` when every present cell is an integer that fits 64 bits, else `f64` when every one is a number, else `bool` when every one is `True`/`true`/`TRUE`/`False`/`false`/`FALSE` or in `true_values`/`false_values`, else `text`; a column with no present cell is `f64` with every row missing. A cell that does not fit a fixed kind is `E_FRAME_PARSE`. `cells_column_converted(name, cells, convert)` is pandas' `converters`: `convert` is a `fn(Text) -> Scalar`. A column in `parse_dates` is read with `column_to_datetime_with`; without a `date_format` a column that does not read as dates stays text, with one it is `E_FRAME_PARSE`. The two readers (the native one and `cells_column_in_guion`) give the same column for every cell: a randomized comparison of 20,000 cells, with every kind of space among their characters, in `tests_cells_native.gu` finds no difference, and 1,500 more cells agree with `pandas.read_csv`. A number is padded with ASCII white space only (space, tab, line ends, vertical tab, form feed); a non-breaking or other Unicode space makes the cell text, as in pandas. A thousands mark before the first digit makes the cell text (`,1`); after a digit it is dropped. `parse_dates` reads a column in one layout, taken from its first value as pandas does (a first value such as `13/02/2020` makes the whole column day first, one such as `01/02/2020` month first), and a column that has a value of another shape or another UTC offset, or one the layout cannot read, stays text. Differences from pandas: `inf`, `-inf`, `Infinity` and a number too large for a float (`1e400`) stay text (a `f64` column cannot hold an infinity); a whole number outside 64 bits reads as `f64` up to 18,446,744,073,709,551,615 where pandas keeps `uint64`, and stays text beyond that and below -9,223,372,036,854,775,808, as pandas keeps it.

### CSV and fixed-width files (`csv_io.gu`, `numfmt.gu`)

`frame_read_csv_opts(path, options)`, `frame_read_csv_bytes(data, options)` and `frame_read_csv_text(text, options)` are `read_csv` with every option, taken from `csv_read_options()` and changed with `csv_read_with_<field>(options, value)`: `separator` (one character; `\s+` for runs of white space; several characters as a regular expression; empty to sniff the separator from the first lines), `header` and `header_row` (`header=N`) and `header_rows` (`header=[0, 1]`, the names of a column joined with `_`), `names`, `index_col` and `index_positions`, `usecols` (names) and `usecols_index` (positions), `kinds` (`dtype` by column; `i64`, `f64`, `bool`, `text`, `timestamp` and any kind `column_cast` knows) and `default_kind` (`dtype=str` is `"text"`), `skiprows`, `skiprows_lines` (the lines to skip), `skipfooter`, `nrows`, `na_values`, `column_na_values` (by column), `keep_default_na`, `na_filter`, `true_values`, `false_values`, `skip_blank_lines`, `skipinitialspace`, `parse_dates`, `date_format`, `dayfirst`, `thousands`, `decimal`, `lineterminator`, `quotechar`, `doublequote`, `escapechar`, `quoting` (`minimal`, `all`, `nonnumeric`, `none`), `comment`, `encoding` (`utf-8`, `utf-8-sig`, `ascii`, `latin-1`, `utf-16`, `utf-16-le`, `utf-16-be`), `encoding_errors`, `index_false` (`index_col=False`), `on_bad_lines` (`error`, `skip`, `warn`) and `compression` (`infer` by extension, or `none`, `gzip`, `bz2`, `zip`, `xz`, `zstd`, `tar`). A header name that is empty is `Unnamed: N` and a repeated one gets `.1`, `.2`, as pandas names them (`a,a,a.1` gives `a`, `a.2`, `a.1`; named columns are made unique before empty ones). A line of nothing but spaces and tabs is a blank line, skipped unless `skip_blank_lines` is false (a line with a separator, a quoted blank or a non-breaking space is a row). The first data row says how wide the data is, as in pandas: when it has more fields than the header (or than `names`), its leading fields are the index, one level for each field more (a single level is named `index`, several `level_0`, `level_1`..., with a `_` added where a header has that name), so `a,b` over `1,2,3` reads columns `a` and `b` indexed by `1`; `usecols` and `usecols_index` choose among the header's columns and keep the index; `csv_read_with_index_false(options, true)` is `index_col=False`, which cuts every row to the header's width instead; a later row longer than the first is a bad line (`on_bad_lines`), a shorter one is padded, and `index_col` may name the leading columns only as `index_positions` `[0]` (`[0, 1]` for two), anything else is `E_FRAME_PARSE` (pandas gives columns that do not match their labels, or an error). Every reader follows it: `frame_read_csv`, the bytes and text readers, the parallel and chunked reads, regular-expression separators and the converters, skipping and bad-line readers. `frame_read_table(path, options)` is `read_table` (tab separated, `csv_table_options()`); `frame_read_csv_converters(path, options, converters)` applies a `fn(Text) -> Scalar` to the cells of named columns, `frame_read_csv_skipping(path, options, skip)` skips the lines a `fn(Int) -> Bool` names and `frame_read_csv_bad_lines(path, options, fix)` repairs a record of the wrong length with a `fn(List[Text]) -> Option[List[Text]]`. `frame_read_fwf(path, colspecs, options)`, `frame_read_fwf_widths`, `frame_read_fwf_infer(path, rows, options)` and `frame_read_fwf_text` read fixed-width columns. `frame_csv_reader(path, options, chunk_rows)`, `frame_csv_next(reader)` and `frame_csv_close(reader)` read a file in frames of `chunk_rows` rows (`read_csv(chunksize=)`); a compressed file or an address is first read whole to a temporary file. A chunk is read by several threads at once when it can be cut at line ends (the scan follows quotes, line ends inside quotes, blank lines and comments) and gives the columns the single-threaded read gives; a chunk that cannot be cut cleanly is read by one thread. A standard file (a single-character separator, no regular expression, no `skipfooter`) is read by the native reader, and anything else by a Guion reader that gives the same frame. Malformed input is `E_FRAME_PARSE` (`E_FRAME_FORMAT` for a broken compressed file), never a fault, and no input is held in memory beyond the file itself.

`frame_to_csv_text(frame, options)`, `frame_write_csv_opts(frame, path, options)` are `to_csv`, with `csv_write_options()` and `csv_write_with_<field>`: `separator`, `na_rep`, `float_format` (a printf format such as `%.2f`, `%.3e`, `%.4g`), `columns`, `header` and `header_names`, `index` (row labels written first, the label `index_label` or empty), `mode` (`w` or `a`; appending to a file that already holds data writes no second byte-order mark, and a file whose existence cannot be told is an error, never replaced), `encoding`, `compression`, `quoting`, `quotechar`, `lineterminator`, `date_format`, `doublequote`, `escapechar` (written character by character as Python's `csv.writer` writes it, the escape character itself escaped), `decimal` and `errors`. A plain UTF-8 file is written in pieces, so the file may be larger than `max_text_bytes`. `numfmt.gu` has the formatter behind `float_format`: `float_formatted(spec, value)` (`%[flags][width][.precision]` with `f`, `F`, `e`, `E`, `g`, `G`, `d`, `i` and `%%`), `fixed_text`, `exp_text`, `general_text` and `group_digits`, all rounding the exact binary value as C's `printf` does.

Where this differs from pandas: an integer column that has a missing value stays `i64` (pandas gives `float64` with `NaN`); integers beyond the `i64` range read as `f64` (pandas keeps Python integers in an `object` column); `warn` for `on_bad_lines` skips the line without a warning; a `converters` function is a Guion function value.

### JSON (`json_io.gu`)

`frame_read_json(path, orient)` and `frame_read_json_text(text, orient)` are `read_json` for the orients `columns`, `records`, `index`, `split`, `values` and `table` (the schema's types and primary key are used); `frame_read_json_with(path, options)` and `frame_read_json_text_with(text, options)` take `json_read_options()` changed with `json_read_with_<field>`: `orient`, `lines` (one object per line), `nested` (arrays become `list` columns and objects `struct` columns, a key an object lacks is missing; otherwise a nested value is its JSON text), `kinds` (`dtype`), `convert_dates` (the columns named `date`, `datetime`, `modified`, ending `_at` or `_time` or starting `timestamp`, as pandas guesses, and the columns in `date_columns`; epoch numbers in `date_unit` `s`, `ms`, `us`, `ns`, detected when empty), `numeric_text` (text that is all numbers reads as numbers, and a float column of whole numbers as integers, as pandas does), `encoding`, `compression` and `nrows`. Row labels that are not 0, 1, 2, ... become the index, in a column named `index`. `frame_read_jsonl(path)` is the lines form, and `frame_read_jsonl_nested(path)` reads nested values as `list` and `struct` columns.

`frame_to_json_text(frame, options)`, `frame_write_json(frame, path, orient)` and `frame_write_json_with(frame, path, options)` are `to_json`, with `json_write_options()` and `json_write_with_<field>`: `orient` (the six above), `date_format` (`epoch` or `iso`), `date_unit`, `double_precision` (0 to 15; -1 writes the shortest text that reads back), `force_ascii`, `lines`, `indent`, `index`, `compression`, `encoding` and `mode` (`a` appends, with `lines`). The text is pandas' own, byte for byte: floats rounded to ten decimals (a magnitude of 1e16 or more in exponent form), `/` written as `\/`, non-ASCII as `\uXXXX` unless `force_ascii` is false, the `table` orient with its `schema` and `pandas_version`; DEL is written as it is and years below 1000 with four digits (`0001-01-01`, in `%Y` and `%G` too). Reading checks the shape of every orient (a wrong shape is `E_FRAME_PARSE` naming the place, never a fault; `split` rows must be as long as `columns` and `index` as long as `data`); numbers in a column named like a date (`date`, `timestamp`, `*_at`, `*_time`) become dates only when every value is above 31,536,000, as pandas has it, and `split` labels stay text unless they all read as integers or dates. An error in the input names its line and column in the input. An orient that needs unique labels (`index`, `columns`) is `E_FRAME_VALUE` when the index repeats. `json_float_text(value, precision)` and `json_string_text(text, ascii_only)` are the two encoders. A `records` file with `lines` or no indentation is written in pieces of 20,000 rows.

`frame_json_normalize(data, options)` and `frame_json_normalize_text(text, options)` are `pd.json_normalize` (`normalize_options()` changed with `normalize_with_<field>`: `record_path`, `meta` (paths written `a.b`), `meta_prefix`, `record_prefix`, `errors`, `sep`, `max_level`, `nested`), and `frame_flatten_structs(frame, sep, max_level)` flattens the struct columns of a frame into `column<sep>field` columns. A value left unflattened by `max_level` is its JSON text where pandas shows the Python dict.

A column of nothing but `NaN` or `null` is `f64` with every row missing (pandas reads `float64`), in every orient. The words `NaN`, `Infinity` and `-Infinity`, which pandas reads, follow the rule of the rest of the package: a `NaN` is a missing value (`null`; inside a nested value it is written `null` in the value's text, as pandas shows `None`), and an infinity is `E_FRAME_PARSE` naming the column and the row (`column `b` row 3 holds an infinity, which a frame cannot hold`; rows count from 0, and a nested value names the column it is in). This holds for every orient, for JSON lines (read by the runtime in one pass, or line by line for a file too large to hold) and for text. `std:json` stays strict; a text that does not parse is rewritten first, outside its strings only, so `"NaN"` as a string is left alone. A number such as `1e999` that does not fit a float is `E_FRAME_PARSE` too. Tests: `tests_json_nan.gu`.

Where this differs from pandas: an integer column with a missing value stays `i64` (pandas gives `float64`); row labels are named `index` when read (pandas leaves the index unnamed); a `timestamp`, `duration` or `time` scalar (from `column_get`, `column_min_scalar` and the like) holds whole microseconds in `int` and the nanoseconds below them in `nanos` (`scalar_of_nanos(kind, nanoseconds)` makes one, `scalar_ticks(scalar, unit)` counts it in a unit), so a nanosecond column loses no digit through a scalar; a scalar with nanoseconds put into a column of a coarser unit makes the column nanoseconds (`fillna`, `column_set`, `shift`), where pandas refuses or rounds; `date_range` takes the nanoseconds of the start and end from `date_range_with_nanos` and steps in nanoseconds for a frequency below a microsecond (`100ns`; not on a zoned range); `frame_describe` is the numeric summary and `frame_describe_with` is `describe` for numbers, timestamps (any unit) and durations; `frame_query` reads a quoted date next to a timestamp column as a timestamp on the zone of the column; a spreadsheet read (`.ods`) keeps every digit of a date cell as pandas does (`.xlsx` rounds to the millisecond, as openpyxl); the mean, median and quartiles of nanoseconds are exact here where pandas goes through float64 and loses the last digits; `frame_groupby_time` accepts a count (`15min`) for a clock unit that divides a day and keeps the unit and zone of the column. Every writer and operation counts the unit of its timestamp and duration columns (`s`, `ms`, `us`, `ns`), and two columns of different units are compared, joined, concatenated and merged in the finer one; `tests_units.gu` holds the cases against pandas 3.1.1 (`evaluation/development/frames/expected_units.py` writes them).

### Showing a frame (`show.gu`, `render.gu`)

`frame_show(frame)` prints a frame as pandas' `print(df)` does: the index first, numbers right-aligned, floats with pandas' six significant digits and a common width, `NaN`, `<NA>` (an `i64` or `bool` cell that is missing) and `NaT`, a MultiIndex with repeated outer labels blanked, `...` for the rows and columns that do not fit (`max_rows` 60, `min_rows` 10, `max_columns` and `width` from the options), columns that are too wide wrapped in blocks with a `\`, and a `[R rows x C columns]` line when rows or columns are cut. `frame_show_with(frame, options)` and `frame_to_string(frame, options)` take `show_options()` changed with `show_with_<field>`: `max_rows`, `min_rows`, `max_columns`, `width`, `precision`, `na_rep`, `float_format`, `index`, `header`, `show_dimensions` (`true`, `false` or `truncate`), `line_width`, `col_space`, `justify`, `sparsify`, `max_colwidth` and `east_asian_width` (wide characters count two columns). `column_show(column)` and `column_show_with(column, options)` print a column as `print(series)` does, ending with the `Name:` and `dtype:` line; `column_pandas_name(column)` and `kind_pandas_name(kind)` give that dtype name (`int64`, `float64`, `bool`, `str`, `datetime64[us]`, `category`, ...).

`frame_to_html(frame, options)` is `to_html` (`html_options()` and `html_with_<field>`: `index`, `header`, `na_rep`, `escape`, `border`, `classes`, `justify`, `max_rows`, `max_cols`, `show_dimensions`, `table_id`, `render_links`, `col_space`, `bold_rows`, `float_format`, `precision`, `sparsify`), `frame_to_latex(frame, options)` is `to_latex` (`latex_options()` and `latex_with_<field>`: `index`, `header`, `na_rep`, `escape`, `caption`, `short_caption`, `label`, `position`, `column_format`, `longtable`, `float_format`, `precision`, `bold_rows`, `multirow`, `headers`), and `frame_to_markdown(frame, format)` is `to_markdown` through `tabulate` for the formats `pipe`, `github`, `grid` and `simple`. `to_html` strips white space from both ends of every cell and label and writes each pair of spaces inside as `&nbsp;&nbsp;` (three spaces are `&nbsp;&nbsp; `), as pandas does; the Styler keeps its spaces. Each returns pandas' text byte for byte (75 cases in `tests_display.gu`, written by `evaluation/development/frames/expected_display.py`). Differences from pandas: `render_links` writes the address in `href` with its quotes and ampersands escaped (pandas leaves it raw); `to_latex` escapes `& % $ # _ { } ~ ^ \` by default (pandas does not, `escape` false turns it off); a float column cannot hold `inf`, so none is shown; the caption, short caption and label of `to_latex` are written as given, as pandas writes them (they are the program's own LaTeX, so markup in them is meant), where the Styler escapes its caption; a Markdown cell with a line end takes a line of the table for each of its lines, as tabulate writes it.

### Styler (`style.gu`, `colormaps.gu`)

`frame_style(frame)` starts a `Style`, a frame with its formats, cell styles, table styles and table attributes; every function below returns a new `Style` (or `Result[Style, StdError]` when it can refuse its arguments), and `style_with_uuid(style, uuid)` fixes the table id (`T_<uuid>`; without it the id comes from the column names and the row count). Values: `style_format(style, columns, pattern)` and `style_format_with(style, StyleFormat)` take a Python format string (`{:.2f}`, `{:,.1f}`, `{:.1%}`, `{:+.2e}`, `{:>8.1f}`, `{:08.2f}`, `{:03d}`, `#{}`) with the fill, align, sign, `#`, `0`, width, grouping and precision of Python's format mini-language (the types `d f F e E g G n % x X o b c s` and the conversions `!r` `!s` `!a`; 60 specifications are checked against pandas in `tests_style.gu`), plus `na_rep`, `precision`, `decimal`, `thousands`, `escape` (`html`, `latex` or none) and `hyperlinks`; `style_format_map(style, columns, fn(Scalar) -> Text)` uses a function; `style_format_index(style, axis, pattern)` formats the row or column labels; `style_set_precision`, `style_set_caption` and `style_set_short_caption`. Cell styles: `style_set_properties(style, columns, "color: red; border: 1px solid")`, `style_map(style, columns, fn(Scalar) -> Text)`, `style_apply(style, columns, fn(Column) -> List[Text])` and `style_apply_rows`, `style_highlight_max`, `_min`, `_null`, `_between` (`both`, `neither`, `left`, `right`) and `_quantile` (each also `_with` a `props` text, axis -1 for the whole frame), `style_background_gradient` and `style_text_gradient` with `gradient_options()` and `gradient_with_<field>` (`cmap`, with `_r` for reversed, 59 colormaps from `colormap_names()` generated from matplotlib 3.11.2's tables, `axis`, `low`, `high`, `vmin`, `vmax`, `gmap`, `text_color_threshold`), and `style_bar` with `bar_options()` and `bar_with_<field>` (`align` `left`, `zero`, `mid`, `mean` or a number, one or two `color`s, `cmap`, `width`, `height`, `vmin`, `vmax`, `props`). Table: `style_set_table_styles(style, [style_rule(selector, props)], overwrite)`, `style_set_column_styles`, `style_set_row_styles`, `style_set_table_attribute`, `style_set_sticky(style, axis, pixels)`, `style_hide_index`, `style_hide_columns`, `style_hide_rows`, `style_hide_names` and `style_concat(style, other)` (the second table's rows follow as footer rows).

`style_to_html(style)` and `style_to_html_with(style, options)` (`style_html_options()` with `doctype_html`, `exclude_styles`, `bold_headers`, `sparse_index`) write pandas' HTML: one `<style>` block in which cells with identical declarations share a rule, in the order they first appear reading by rows, then the table with `id` and `class` attributes as pandas writes them, `rowspan` for MultiIndex labels and the index-name row. `style_to_string(style)` and `style_to_string_with(style, delimiter)` write `Styler.to_string`, and `style_to_latex(style)` and `style_to_latex_with(style, options)` (`style_latex_options()` with `column_format`, `position`, `position_float`, `hrules`, `label`, `environment`, `clines`, `convert_css`, `multirow_align`, `multicol_align`, `siunitx`) write `Styler.to_latex`, `\multirow`, `\cline`, `longtable` and, with `convert_css`, `\cellcolor`, `\color`, `\bfseries` and `\itshape`. 149 cases in `tests_style.gu` (written by `expected_style.py`) agree with pandas 3.1.1 byte for byte. Differences from pandas: one rule decides escaping for HTML, CSS and LaTeX: text that comes from data or from a function you give (cells, labels, the caption, table attributes, `na_rep`, and what a `style_format_map` function returns) is escaped for the output unless `escape` is empty (`style_format_map_with(style, columns, function, "")` writes it as it is), where pandas writes cell text as it is, so markup in a cell would run; the literal text of a format pattern (`"<b>{}</b>"`) is written as given, as pandas does; a style value cannot close the `<style>` element (the characters `<` and `>` in a declaration are written as CSS escapes), a CSS value with `/*`, unbalanced brackets or an unclosed quote is dropped, and `url(...)` passes through unchanged; a selector with `{`, `}`, `;`, `/*` or unbalanced brackets is dropped and `<` in one is a CSS escape; a hyperlink's address is escaped once (pandas escapes it twice when `escape` is on); LaTeX colours are written for hexadecimal, `rgb()`, `rgba()` and plain colour names only, anything else is dropped; decimal and thousands marks apply to numbers, never to text or links; a missing float in a Python format shows as `nan`; callbacks are Guion function values, not Python callables; `Styler.to_excel` is not here.

### Smaller columns (`column.gu`)

`column_compact(column)` drops the entries of a `text` column's dictionary that no present row uses and renumbers the codes in the dictionary's order (a `category` keeps all its categories, and any other kind comes back unchanged). `column_take` and `column_filter` do this themselves when the dictionary has more than 32 entries and more than twice the entries the rows use, so a few rows cut from a large text column no longer hold the whole dictionary (`take` of 3 rows from a million-row column with 1,000 distinct values leaves a dictionary of 3); a take that keeps most of the dictionary keeps it. The check is one count over the codes, under a millisecond at a million rows.

## Documents, databases and the clipboard (`excel.gu`, `ods.gu`, `xml_io.gu`, `xpath.gu`, `html.gu`, `sql.gu`, `clipboard.gu`, `parquet.gu`)

Every reader here turns a file that is damaged or hostile into an `Err` (`E_FRAME_PARSE` for text that is not well formed, `E_FRAME_FORMAT` for a package, a limit or a value that is refused); none loops, and none builds more than it has a limit for. The files are read with the file grants the package declares; the clipboard also needs the `process` grant for the tools it runs. All of it is Guion code over `std:xml`, `std:zip`, `std:sqlite` and `std:process`, and it runs wherever those do (the clipboard and SQLite are native only). The values are checked against pandas 3.1.1 in `tests_docio_pandas.gu` (65 cases written by `evaluation/development/frames/expected_docio.py`), and the files written here are opened by pandas, openpyxl, odfpy, sqlite3 and pyarrow in `evaluation/development/frames/verify_docio.py`.

A worksheet is read whole, so it must fit `[runtime] max_file_bytes` (16 MiB by default) when unpacked: a sheet of 100,000 rows and 10 columns is about 35 MB of XML, so raise the limit for a sheet that size (a larger sheet stops with `R_FILE_LIMIT`, a runtime fault, not an `Err`). A sheet may hold at most 20,000,000 cells, a workbook 50,000 parts and 8 GiB unpacked, and the table of shared strings at most `max_collection_items` (a million by default) different strings.

### Excel (`excel.gu`)

Reading (`read_excel`, xlsx and xlsm):

- `frame_read_excel(path)` reads the first sheet; `frame_read_excel_sheet(path, name)` one sheet; `frame_read_excel_with(path, options)`, `frame_read_excel_bytes(data, options)` take `ExcelReadOptions`. `excel_sheet_names(path)` and `excel_sheet_names_bytes(data)` list the sheets. `frame_read_excel_sheets(path, options)` reads every sheet into a list of frames and `frame_read_excel_all(path)` is the same with the default options.
- `excel_read_options()` is the default; each `excel_read_with_*` returns a changed copy: `_sheet(options, name, index)` (a name, or the position when the name is empty), `_header(options, rows)` (the header rows; an empty list for none), `_names(options, names)`, `_index_col(options, names)`, `_usecols(options, range, names)` (a range such as `"A:C,E"`, or column names; the columns keep the order of the sheet whatever order `usecols` lists them), `_skiprows(options, first, rows)`, `_nrows(options, nrows, skipfooter)`, `_comment(options, text)` and `_rules(options, CellRules)` (NA strings, `dtype`, booleans, dates, `thousands`: the same rules as the CSV reader).
- Kinds: a column of whole numbers is `i64`, with a missing value for a blank cell (pandas gives `f64` there, which cannot hold every 64-bit integer; a whole number too large for `f64` is kept exactly, as an integer, or as text when it does not fit `i64`); other numbers `f64`; booleans `bool` (`f64` with blanks); a date or time format makes `timestamp`, a time of day alone the text `HH:MM:SS`, an elapsed-time format such as `[h]:mm:ss` a `duration`; text cells take the CSV rules; a column that mixes kinds is `json`. The 1900 system (including the 1900-02-29 that does not exist, so a serial under 60 is one day later, as pandas) and the 1904 system are both read. A cell with an error (`#N/A`, `#DIV/0!`) is missing. Merged cells give their value to the first cell only, as openpyxl. A header repeated gets `.1`, `.2`; a blank one `Unnamed: n`.
- Refused with `E_FRAME_FORMAT`: a file that is not a zip, has no workbook, or has a part larger than the limit; a `DOCTYPE` in any XML part; a shared-string index outside the table; a cell or row beyond `XFD1048576`; a cell number that is not a number; a used range over 20,000,000 cells or over the cells the allocation limit allows (`[runtime] max_allocation_bytes` / 256), and more rows than `max_collection_items` (a sheet whose `<dimension>` says it is huge but holds a few cells costs nothing: the dimension is not read).

Writing (`to_excel`, `ExcelWriter`):

- `frame_write_excel(frame, path, sheet)` writes a workbook with one sheet; `frame_write_excel_with(frame, path, sheet, options)` takes `ExcelWriteOptions`; `frame_write_excel_bytes(frame, sheet, options)` returns the file as `Bytes`; `frames_write_excel(path, sheets, frames, options)` writes several sheets at once. All give the number of rows or bytes written as `Result`.
- `excel_write_options()` and `excel_write_with_*`: `_columns(options, names)`, `_header(options, header, names)`, `_index(options, index, labels)`, `_na_rep(options, text, float_format)` (`float_format` such as `"%.2f"` rounds the stored number), `_start(options, startrow, startcol)`, `_freeze(options, rows, columns)`, `_merges(options, merge_cells, ranges)` (ranges such as `"A1:C1"`; `merge_cells` merges the cells of a multi-row header as pandas), `_formats(options, datetime_format, date_format, time_format)`, `_date1904(options, value)`, `_formulas(options, value)` and `_styles(options, ExcelCellStyles)`.
- As `to_excel`, the index is written as the first column (a default range index too, with a blank header, as pandas); `index = false` leaves it out. Timestamps need a date format (`yyyy-mm-dd hh:mm:ss` by default, `yyyy-mm-dd` for a column of dates); a timestamp with a time zone, a date before 1900-01-01 and a sheet name that is empty, over 31 characters, holds one of `[]:*?/\` or begins or ends with `'` are `E_FRAME_VALUE`, as is a text with a control character that XML cannot hold, or a table that does not fit 1,048,576 rows by 16,384 columns.
- Text that starts with `=` is written as a string cell. This is a choice: Excel and `openpyxl` would turn it into a formula, which lets a cell of data run as an expression when the sheet is opened. `excel_write_with_formulas(options, true)` writes such text as a formula, as pandas does.
- `ExcelStyle`: `excel_style()` and `excel_style_with_font(style, name, size, bold, italic, underline, strike, color)`, `_fill(style, color)`, `_border(style, kind, color)` (all four sides), `_side(style, side, kind, color)` (one of `top`, `right`, `bottom`, `left`; the kinds are `thin`, `medium`, `thick`, `dashed`, `dotted`, `double`, `hair`, `dashDot`, `dashDotDot`, `mediumDashed`, `mediumDashDot`, `mediumDashDotDot` and `slantDashDot`), `_alignment(style, horizontal, vertical, wrap)` and `_number_format(style, code)` (colors are `RRGGBB` or `AARRGGBB`, with or without a leading `#`). `ExcelCellStyles` pairs a list of styles with the style of each cell of the table (row-major, header included; `excel_cell_styles_none()` for none), so a styled export can be written by a later module without changes here.
- Styler to Excel (`style_excel.gu`; `Styler.to_excel`): `style_to_excel(style, path, sheet)` writes a `Style` (see `frame_style`) to a new workbook and returns the bytes written; `style_to_excel_with(style, path, sheet, options)` takes `ExcelWriteOptions` (`style_excel_write_options()` is pandas' default for a Styler: the index written, a multi-level index's repeated labels merged); `style_to_excel_bytes(style, sheet, options)` returns the file as `Bytes`; `style_excel_options(style, options)` gives the options with the Styler's cell styles in them, for `excel_writer_add` and the other writers. The data is written as values (numbers as numbers, dates as dates, never the text a `format` made of them). The CSS of each cell becomes its style as pandas converts it: `font-family` (the first name, lowercased unless quoted), `font-size` (`px`, `pt`, `em`, `rem`, `in`, `cm`, `mm`, `pc`, `q`, `%` and the size keywords), `font-weight`, `font-style`, `text-decoration` (`underline`, `line-through`), `color` and `background-color` (a solid fill; `#rgb`, `#rrggbb` or one of the 148 CSS color names), `text-align`, `vertical-align`, `white-space` (wrap), the `border` shorthands and each side's `-style`, `-width` and `-color`, and `number-format` (an Excel code, `§` for `;`). Every other property (`background` shorthands, so bars and gradients made of them, `width`, `margin`, `text-shadow`) is left out, as in pandas. As pandas does, hidden rows and columns are written, and the index and header cells get no style. A color that is neither a hexadecimal code of 3 or 6 digits nor a name, or a `text-align` that Excel has no name for, is `E_FRAME_VALUE` (pandas raises too); a color name that is not a CSS color gives no color (pandas writes a black fill). `tests_style_excel.gu` checks each property; 1,200 random styled cells written by Guion and by pandas 3.1.1 agree in every value and style read through openpyxl, apart from the font family number and the theme color openpyxl adds.
- `ExcelWriter` writes several sheets, and opens an existing workbook to add to it: `excel_writer(path)` and `excel_writer_new(path, date1904)` start a new workbook; `excel_writer_open(path, mode, if_sheet_exists)` takes the mode `"w"` or `"a"` (append: the workbook is read and its styles, sheets and other parts are kept) and, for a sheet name that is already there, `"error"` (the default), `"new"` (the sheet gets another name, as `Sheet1`), `"replace"` (the old sheet goes) or `"overlay"` (the cells are written over the old ones, which stay where they are not written); `excel_writer_add(writer, frame, sheet, options)` adds a sheet, `excel_writer_bytes(writer)` gives the file and `excel_writer_close(writer)` writes it to the path. `excel_layout(frame, options)` and `excel_round_float(value, format)` are the helpers the writer uses; `excel_grid_frame(rows, cols, kinds, values, strings, options)` turns a grid of cells into a frame (the ods reader uses it).
- Files written here open in Excel, LibreOffice, openpyxl and pandas. Strings are written inline (not as a shared-string table), and the date formats are registered as custom number formats, so a cell holds the same value to every reader. Differences from pandas: its engine (`openpyxl` or `xlsxwriter`) is not a choice here; there is one writer.

### OpenDocument spreadsheets (`ods.gu`)

- `frame_read_ods(path)`, `frame_read_ods_with(path, options)` and `frame_read_ods_bytes(data, options)` read an `.ods` with the same `ExcelReadOptions` as xlsx; `ods_sheet_names(path)` lists the sheets. A cell repeated across columns or rows (`number-columns-repeated`, `number-rows-repeated`) is read as that many cells, except that repeated empty cells and rows cost nothing (a sheet ends with a million empty rows in files that LibreOffice saves); a cell repeated more than 4,096 times, a sheet of more than 20,000,000 cells and a data row beyond the limits are `E_FRAME_FORMAT`. Floats, percentages, currency, dates, times, durations, booleans and text are read as pandas' `odf` reader does.
- `frame_write_ods(frame, path, sheet)`, `frame_write_ods_with(frame, path, sheet, options)`, `frames_ods_bytes(sheets, frames, options)` and `frames_write_ods(path, sheets, frames, options)` write with `ExcelWriteOptions` (the options that need a spreadsheet's own features, `freeze`, `merges` and `styles`, are not written). A boolean is written with the text `TRUE` or `FALSE` because pandas reads a boolean from the text of the cell. The `mimetype` entry is deflated and not stored (a zip reader needs nothing else; LibreOffice and pandas read it).

### XML and XPath (`xml_io.gu`, `xpath.gu`)

- `xpath_check(expression)`, `xpath_elements(doc, expression, namespaces)`, `xpath_text`, `xpath_number_text`, `xpath_boolean` and `xpath_count` evaluate XPath 1.0 over a `std:xml` document: every axis, the node tests and the predicates, the operators and every function of the specification, the unions, and the namespaces given as a map from prefix to URI (a prefix that is not in the map is `E_FRAME_EXPR`). A relative path starts at the root element, as pandas' `read_xml`. An expression is limited to 4,096 characters, 1,024 tokens and a nesting depth of 64, evaluation to 20,000,000 nodes visited and 400,000 nodes in one node-set; past one of them it is `E_FRAME_EXPR`, never a hang.
- `frame_read_xml(path)` reads the rows of `./*` (the children of the root); `frame_read_xml_xpath(path, xpath)`, `frame_read_xml_with(path, options)`, `frame_read_xml_text(text, options)` and `frame_read_xml_bytes(data, options)` take `XmlReadOptions`: `xml_read_options()` and `xml_read_with_xpath`, `_namespaces`, `_elems_only`, `_attrs_only`, `_names`, `_rules`, `_encoding`, `_compression` (`"infer"`, `"gzip"`, `"zip"`, `"zstd"`, ... as the other readers) and `_iterparse(options, map)`. A row's columns are its attributes, then its own text under its tag name, then the text of each child, as pandas; the names have their namespaces dropped. `iterparse` takes a map from the row element's name to the attribute and element names to keep and reads the file as a stream, one row at a time.
- A `DOCTYPE` with an internal subset (so entity declarations and the expansion bombs) and external entities are refused with `E_FRAME_FORMAT`; nesting, name and text sizes are limited by `std:xml`.
- `frame_to_xml_text(frame, options)`, `frame_write_xml(frame, path)` and `frame_write_xml_with(frame, path, options)` write `to_xml`'s document: `XmlWriteOptions` from `xml_write_options()` with `xml_write_with_index`, `_names(options, root_name, row_name)`, `_na_rep`, `_columns(options, attr_cols, elem_cols)`, `_namespaces(options, map, prefix)`, `_encoding`, `_layout(options, xml_declaration, pretty_print)`, `_parser` (`"lxml"`, the default, writes the declaration with single quotes and `"etree"` with double quotes, as pandas' two parsers do) and `_compression`. Text and attribute values are escaped; a name that is not an XML name, or a text with a character XML cannot hold, is `E_FRAME_VALUE`.

### HTML tables (`html.gu`)

A table's cells are held in lists, each at most `[runtime] max_collection_items` long (a million by default): a table of 100,000 rows and 10 columns needs the limit raised (for example to 8,000,000 in `guion.toml`). A page is parsed natively into at most the smaller of `max_collection_items` and 20,000,000 nodes, within the allocation limit, and a page past either is `E_FRAME_PARSE`, not a fault; so is a table whose colspans and rowspans add more than 2,000,000 cells (or the allocation limit divided by 512, when that is fewer: 524,288 by default). The same holds for XML documents with more than a million nodes. A page is decoded as its byte order mark or `<meta charset>` says (windows-1252 when it says `iso-8859-1`, as browsers read it), UTF-8 when it says nothing, and invalid UTF-8 that nothing declares is `E_FRAME_PARSE`; named character references come from the full HTML5 table (2,231 names), a number between 128 and 159 is read as windows-1252, and a `&` that starts no reference stays text.

- `frames_read_html(path)`, `frames_read_html_with(path, options)` and `frames_read_html_text(text, options)` give one frame for each table of the page that matches (a page with no table is `E_FRAME_PARSE`). `HtmlReadOptions` from `html_read_options()`: `html_read_with_match(options, regex)`, `_header(options, rows)`, `_index_col(options, names)`, `_skiprows(options, first, rows)`, `_attrs(options, map)`, `_rules`, `_encoding`, `_displayed_only(options, value)` and `_extract_links(options, "header" | "body" | "footer" | "all")` (a cell with a link is the text and the address). `html_decode(text)` decodes character references (numeric and the named references of HTML).
- Colspan and rowspan are expanded as pandas; a header of several rows gets names joined with `_`; the page is read the way pandas' `lxml` parser reads it, which is the one `read_html` tries first (any case, missing end tags, no quotes, bad nesting, `<script>` text as part of the cell's text and `<style>` as raw text, CDATA and `<?...>` as comments, no row implied: a `td` straight in a `table`, or a `tr` inside a `form`, is not read, as in lxml). pandas' other parser (`bs4` with html5lib) builds other trees for broken pages, and where the two differ Guion follows lxml; 1,247 random broken pages are tested against pandas 3.1.1 (`tests_html_random.gu`, made by `evaluation/development/frames/expected_html.py`). Nesting over 512 elements, more than 20,000,000 nodes or cells and a colspan or rowspan over 1,000 (clamped) are limited; none takes more memory than the limits allow.

### SQL (`sql.gu`)

- `frame_read_sql(db, query, params)`, `frame_read_sql_with(db, query, params, options)`, `frame_read_sql_table(db, table, columns)`, `frame_read_sql_table_with(db, table, columns, options)`: the `Db` is the value `sqlite_open` gives. A value goes to the database as a bound parameter, never into the SQL text; `sql_quote_identifier(name)` quotes a table or column name (the table readers and the writer quote theirs). `SqlReadOptions` from `sql_read_options()`: `sql_read_with_index(options, columns)`, `_dates(options, columns)` (columns of ISO-8601 text read as `timestamp`) and `_chunks(options, size)`.
- Chunks: `frame_read_sql_chunks(db, query, params, size)` returns a list of frames of at most `size` rows; `sql_chunks(db, query, params, size, options)` and `sql_chunks_next(chunks)` read one at a time (a `SqlChunkStep` with the `frame` and the reader to continue with as `chunks`; the reader's `done` is true after the last chunk). Each chunk is read with `LIMIT` and `OFFSET` in its own read transaction, so memory is held to a chunk; give the query an `ORDER BY`, and do not change the table between chunks, or rows can repeat or be missed.
- Typed reads and writes (`std:sqlite`'s `sqlite_query_columns` and `sqlite_insert_columns`, artifact format 115): a query whose columns are all integer, real or text (NULLs allowed) is read straight into typed columns, and a frame whose columns are integer, real, boolean, text or timestamp is inserted from typed columns with every value bound; a column that mixes text with numbers, holds a BLOB or holds only NULL, and any other kind, take the row-by-row path, with the same result. `SqlColumn` (in `std:types`) is the record that carries a column across.
- Kinds: integers `i64` (also with a NULL among them, which is missing; pandas gives `f64`, which cannot hold every 64-bit integer), reals `f64`, text `text`, a BLOB `bytes`, NULL missing; a column that mixes text and numbers is `json`. `frame_from_query_rows(names, rows)` builds a frame from rows in memory with the same rules (a row of the wrong length is `E_FRAME_VALUE`).
- `frame_write_sql(frame, db, table, options)` (`to_sql`) with `SqlWriteOptions` from `sql_write_options()`: `sql_write_with_if_exists(options, "fail" | "replace" | "append")`, `_index(options, index, labels)`, `_chunks(options, size, method)` (`"multi"` or `"single"`; rows to a statement for `"multi"`) and `_dtype(options, map)` (a SQLite type name for a column; a name that is not a type name, such as `INTEGER); DROP TABLE t; --`, is `E_FRAME_VALUE`). The write is one transaction, rolled back on an error, and returns the number of rows.

### Clipboard (`clipboard.gu`)

- `frame_read_clipboard(options)` and `frame_write_clipboard(frame, options)` read and write the clipboard through `pbpaste` and `pbcopy`, `wl-paste` and `wl-copy`, `xclip`, `xsel` or PowerShell, run directly with their arguments (never through a shell); the first that starts is used. `clipboard_text(options)`, `clipboard_set_text(text, options)`, `frame_from_clipboard_text(text, options)` and `frame_to_clipboard_text(frame, options)` are the parts. `ClipboardOptions` from `clipboard_options()`: `clipboard_with_commands(options, read_command, write_command)` (another tool, as the tests do with `cat` and `tee`), `_sep`, `_excel` and `_rules`.
- Reading takes tab-separated text when every line has the same number of tabs, otherwise runs of whitespace; a header one name short names the columns after the first, which becomes the index (named `index`); a field in double quotes may hold the separator. A missing tool, a tool that fails and an empty clipboard are `E_FRAME_VALUE`. The tool is a process the program runs, so the program's `guion.toml` must list it under `[process] commands`.

### Parquet options, filters, datasets and pandas metadata (`parquet.gu`)

- `ParquetReadOptions` from `parquet_read_options()`: `parquet_read_with_columns(options, names)`, `_filters(options, filters)`, `_row_groups(options, groups)`, `_keys(options, keys)` and `_pandas_metadata(options, value)`; `frame_read_parquet_options(path, options)` reads with them and `frame_read_parquet_filtered(path, filters)` is the short form for filters alone.
- Filters are in disjunctive normal form like pyarrow's: a list (OR) of lists (AND) of `ParquetFilter` values made by `parquet_filter_int(column, op, value)`, `_float`, `_text`, `_bool`, `_timestamp(column, op, micros)` and, for `in` and `not in`, `_ints`, `_floats` and `_texts`. The operators are `==`, `!=`, `<`, `<=`, `>`, `>=`, `in` and `not in`; a missing value matches none of them. Row groups whose statistics cannot hold a match are not read, then the rows are tested exactly, so the result is the same with or without statistics. An unknown column is `E_FRAME_COLUMN`, a value of the wrong kind `E_FRAME_KIND`, an unknown operator or an empty group `E_FRAME_VALUE`.
- pandas metadata, read: the index columns the `pandas` entry of the file names become the frame's index, `category` columns come back as categories (the order and the `ordered` flag kept, from the entry `guion:categories` written here or from pandas' schema), and a time zone as the column's `tz`. `parquet_read_with_pandas_metadata(options, false)` ignores them. A pandas-written categorical keeps all its categories in the file's dictionary page, the unused ones too, in order; the reader gives that dictionary as the categories (pandas 3.1.1 gives the same for string categories and `ordered` from the `pandas` entry; a categorical of integers is a plain integer column in pandas, and here).
- pandas metadata, written: `ParquetWriteOptions` from `parquet_write_options()`: `parquet_write_with_codec(options, name)`, `_index(options, "auto" | "true" | "false")` (`auto` writes a named index only), `_keys(options, keys)` and `_pandas_metadata(options, value)`; `frame_write_parquet_options(frame, path, options)` writes the file with a `pandas` entry (index columns, each column's type and `metadata`), `guion:categories` and, when a column is a category, an `ARROW:schema` entry, so pandas and pyarrow read the categories, their order and `ordered` back.
- Compression and row groups, written: `parquet_write_with_compression_level(options, level)` (gzip 0 to 9, zstd 1 to 19, brotli 0 to 11) and `parquet_write_with_row_group_size(options, rows)` (1 or more rows to a row group); a level the codec does not take or a size under 1 is `E_PARQUET_ARGUMENT` when the file is written. `frame_write_parquet_with(frame, path, "zstd;level=9;row_group_rows=100000")` takes the same two settings in the codec text. The files are read by pyarrow and pandas.
- `parquet_key_values(path)` returns the file's key/value metadata as a map; `parquet_set_key_values(path, keys, values)` replaces it by rewriting the footer only (the data pages are not touched). A file with an encrypted footer is `E_PARQUET_UNSUPPORTED`.
- Datasets: `frame_write_parquet_partitioned(frame, directory, partition_by, codec)` and `frame_write_parquet_dataset(frame, directory, partition_by, options)` write a hive-style folder tree (`k=v/part-0.parquet`) with the partition columns removed from the files; the names and values are percent-encoded (`..`, `/`, `%` and every other unsafe character), so no value can make a path leave the folder; empty text is the folder `k=`, a missing value is `k=__HIVE_DEFAULT_PARTITION__` (a value that is that text is written with its first character escaped, so it stays a value), a column name that begins with `_` or `.`, and partitioning by every column, are `E_FRAME_VALUE` (a folder starting with `_` is skipped by readers), and a call whose partitions would differ only in case is refused before anything is written, because one disk folder would hold both. A folder name that does not decode to UTF-8 is `E_FRAME_FORMAT`, and `columns = ["k"]` of a dataset where `k` is only a partition column gives that column alone. `frame_read_parquet_dataset(directory, options)` reads such a folder, as `pyarrow.dataset`: the folder values come back as `category` columns, and a filter on a partition column skips the folders that cannot match.

### Older Excel files and SAS files (`xls.gu`, `xlsb.gu`, `sas.gu`)

`frame_read_excel`, `frame_read_excel_with` and `frame_read_excel_bytes` read an `.xls` (BIFF2 to BIFF8, in a compound file or alone; xlrd's rules for dates, booleans, errors and the 1904 system), an `.xlsb` (BIFF12 in a zip; the shared strings, RK and floating numbers, formulas' cached values, the style table for dates) and an `.xlsx` by the file's own bytes, not its name, with the same `ExcelReadOptions`. A damaged, truncated or hostile workbook is an `Err` (`E_FRAME_FORMAT` or `E_FRAME_PARSE`), never a fault; an encrypted one says so. A sheet larger than the run's allocation limit is an `Err` that names the limit. Code pages 437, 720, 737, 775, 850 to 866, 874, 932, 936, 949, 950 and 1250 to 1258 and the Mac sets are read (`codepages.gu`), and a BIFF8 string is read as UTF-16, compressed or not, with its rich-text and phonetic parts skipped.

SAS data sets: `frame_read_sas(path, options)`, `frame_read_sas_bytes(data, options)` read a `.sas7bdat` (32 and 64-bit, both byte orders, uncompressed, SASYZCRL run-length and SASYZCR2 Ross Data Compression, mixed pages, metadata continued on later pages, every encoding code pandas knows, dates and datetimes by their formats) and a transport file (`.xpt`, version 5 and the long-name version 8; several members by `member`). `SasReadOptions(format, encoding, index, convert_dates, convert_text, convert_header_text, blank_missing, compression, member)` has pandas' `read_sas` options, from `sas_read_options()`; `format` `""` is read from the file's first bytes. `frame_sas_reader(path, options, chunk_rows)` with `frame_sas_chunk` and `sas_advance` (or `frame_sas_chunks`) reads in chunks of rows without holding the file's rows as one frame. Missing numbers (`.`, `.A` to `.Z`, `._`) are missing, a text cell of only spaces is missing (`blank_missing`), numbers of width 3 to 7 are the high bytes of a double, and a date format reads as a timestamp (days or seconds since 1960, with pandas' 4000-year correction, rounded as numpy rounds). Two natives do the work that has to be fast: `native_sas_pages` (the walk over the pages' subheaders) and `native_sas_expand` (the rows held in compressed subheaders); both check every page, offset and length against the bytes before they allocate, never copy outside a row and charge the result to the allocation limit. The rest of the format is in `sas.gu`.

Differences from pandas, on purpose:

- Excel: a date cell is read as a date for `.xlsb` (pyxlsb gives the serial number); an error cell is missing (pandas gives the text `#DIV/0!`, or for `.xlsb` `0x2a`); a byte-order mark at the start of a string is kept; inline strings of an `.xlsb` are read; a cell holding infinity is an `Err` (a `Float64` cannot hold it); an `.xlsb` that is password-protected is an `Err`. Guion refuses two damaged workbooks pandas reads (`shared_string_index_out_of_range` and `short_cell_record` of the calamine set) and reads two pandas refuses (`short_ws_dim_record`, `zip_local_header_mismatch`). A whole-number column with missing cells stays `i64` (pandas has `float64`).
- SAS: a transport file's zero is `0.0` (pandas gives 5.4e-79, a defect of its conversion); `convert_dates` applies to a transport file too (pandas does not convert), and `blank_missing` does not (an empty text stays `""`); a NaN (a SAS missing value) is missing, and an infinity is an `Err` naming the column and the first row (a `Float64` cannot hold it, where pandas keeps it); `convert_header_text` false is an `Err` because frame names are text; two columns with one name are made unique as an Excel header is (`a`, `a.1`, `a.2`; pandas keeps both); a date beyond about 292,000 years is an `Err` where pandas' `datetime64[s]` holds more; a page longer than 16 MiB, a file that ends inside a page and a numeric column narrower than two bytes are `Err`s; a file whose metadata continues after a mixed page (`amd_page`) is read, where pandas stops with an error; a CPORT file (`**COMPRESSED**`) is an `Err`; a transport file whose length is not a multiple of 80 is an `Err` (pandas warns). Timestamps are in microseconds.

Review fixes (older Excel and SAS): a byte that the file's code page does not define is an `Err` naming the byte and the page (as xlrd's decoder raises), except where pandas reads it; code page 950 reads its lead bytes `C6` and `C7` as Windows has them; a `comment` character ends its row in an `.xls` or `.xlsb` read, as pandas ends it; an `.xlsb` date outside the range Excel has (a 1904 serial above 2,957,003) is the number, not a date; an error cell or a NaN cell at the end of an `.xlsb` sheet makes its row and column part of the sheet (pandas keeps them), while an empty text and a blank cell do not; an infinity in an RK or MULRK cell of an `.xls` and in an RK cell of an `.xlsb` is an `Err` like any other infinity; a compound file whose directory names a stream of more than 4 GiB is an `Err`. The limit on cells of a sheet comes from the run's `allocation_bytes` (48 bytes a cell, at most 20 million), so a 65,535 x 25 sheet reads at the default limits. Every reader of binary files (Excel, SAS, Stata, SPSS, Arrow, Feather, Parquet) reads an `http://` or `https://` address as bytes, as `frame_read_csv` does, with the program's network permission; an answer other than 2xx is `E_FRAME_FORMAT`. Encrypted `.xls` files (XOR, RC4 and RC4 CryptoAPI in a FILEPASS record) are an `Err` that says they are encrypted.

A large workbook is read as it is: the `.xlsb` sheet part and the `.xls` workbook stream are scanned in windows of 1 MiB, so a part of any size that fits the run's limits is read (`xlsb_big_sheet.xlsb` holds a 10 MiB sheet part), and the only refusals are the run's own limits (`allocation_bytes`, `file_bytes`).

Speed (Apple M1 Pro, release build, median of five calls in one process; 40,000 rows by 10 columns for the workbooks, 150,000 rows by 9 columns for SAS; pandas 3.1.1 with xlrd 2.0.2, pyxlsb 1.0.10 and its own SAS reader; `evaluation/development/frames/bench_binary.py`):

| Lane | Guion | pandas | pandas time / Guion time |
| --- | --- | --- | --- |
| `.xls` read | 385 ms | 482 ms | 1.25 |
| `.xlsb` read | 389 ms | 945 ms | 2.4 |
| `.sas7bdat` raw | 38 ms | 21 ms | 0.56 |
| `.sas7bdat` RLE | 51 ms | 59 ms | 1.16 |
| `.sas7bdat` RDC | 55 ms | 80 ms | 1.46 |

Only `.xlsb` is above 2 times; the uncompressed SAS read is 1.8 times pandas' time. The `.xls` read is mostly the frame the grid becomes (the code `.xlsx` shares), and an uncompressed SAS file is mostly its text columns and its width-5 numbers, which pandas reads in C.

### Speed of the document readers and writers (release build, median of three, milliseconds)

A 100,000-row, 10-column table as xlsx, XML and HTML, and the 1,000,000-row benchmark table as SQLite and Parquet (Apple M1 Pro, pandas 3.1.1 with openpyxl, lxml, `sqlite3` and pyarrow; the two programs run in turn and the outputs are checked against each other; `evaluation/development/frames/bench_docio.py`). The `[runtime]` limits are raised as described above.

| Lane | Guion | pandas | Guion / pandas |
|---|---|---|---|
| xlsx read | 9,970 | 3,820 | 2.6 |
| xlsx write | 1,509 | 5,910 | 0.26 |
| SQL read, 1,000,000 rows | 219 | 823 | 0.27 |
| SQL write, 1,000,000 rows | 377 | 879 | 0.43 |
| XML read (`read_xml`) | 3,662 | 1,930 | 1.9 |
| HTML read (`read_html`) | 4,943 | 3,194 | 1.5 |
| Parquet read with a filter | 39 | 15.0 | 2.6 |

Text cells are read as typed columns by one native function (`native_text_parse_column`) that applies the delimited-file reader's rules, so a CSV file and the cells of an HTML table, an XML document or the clipboard agree on which texts are missing, how numbers and booleans are written and which kind a column has; the older reading in Guion (`cells_column_in_guion`) is kept for the rules the native one does not take (a fixed kind, extra boolean texts, dates), and `tests_cells_native.gu` compares the two over random columns. HTML pages are parsed by a native tokenizer and tree builder (`native_html_parse`); Reading an xlsx sheet takes 9.7 s of which most is the event reader of the sheet's XML (about 2 million cells); it does not use the text-cell rule set for numbers.

### Differences from pandas

- Parquet files that pandas reads and Guion refuses, each with an error naming the column: an infinity in a float column (a `Float64` holds none; a NaN reads as a missing value) and an unsigned 64-bit value above the largest `i64`. An integer column with missing values stays `i64` here in every reader (xlsx, ods, SQL, JSON, CSV), where pandas has `float64`. SQL `decimal` columns are written as `TEXT`, so their digits stay (pandas writes the number as a float). XPath numbers are written with 15 significant digits, as libxml2 does. An xml, html or text writer in `ascii` or `latin-1` writes a character the encoding cannot hold as a numeric reference, as lxml does. Files are written through a temporary file that is renamed over the old one, so a failed write leaves the old file whole; its permissions are kept, and a symbolic link stays a link while its target is replaced.
- One workbook writer, not a choice of engine; strings are written inline and the date formats registered as custom number formats. An `.ods` file's `mimetype` is its first entry, stored, with no extra field (`zip_pack_stored` in `std:zip`), as the OpenDocument package format requires. `frame_read_sql` and the other readers give `f64` for an integer column that holds a gap, as pandas does.
- Text that starts with `=` is written to a workbook as a string, not as a formula, unless `strings_to_formulas` is set; pandas' `to_excel` with openpyxl writes it as a formula.

## Arrow, Stata and SPSS files (`arrow_ipc.gu`, `stata.gu`, `spss.gu`)

### Arrow IPC and Feather (`arrow_ipc.gu`)

Reads and writes Arrow's IPC file format (what pandas calls Feather version 2), the IPC stream format and, for reading, Feather version 1. `frame_read_feather(path)`, `frame_read_arrow_file(path)`, `frame_read_arrow_bytes(data)` and `frame_read_arrow_stream(data)` find the format from the bytes (`FEA1`, `ARROW1` with its footer, or a stream). `frame_read_feather_columns(path, names)` and `frame_read_arrow_bytes_columns(data, names)` decode only the named columns, in the order given (`pd.read_feather(columns=...)`); a name that is not there is `E_FRAME_COLUMN`. Everything is checked before it is allocated: a damaged or hostile file is an `Err` (`E_FRAME_PARSE`, or `E_FRAME_FORMAT` for a feature this reader does not have), never a fault, a hang or a runaway allocation; compressed buffers are limited to the runtime's decompression ceiling. A file that is bigger than the run's allocation limit, or whose buffers unpack to more than half of it, is an `Err` naming the limit (`allocation_limit_bytes`), and so is a write whose bytes would pass `max_file_bytes` or the 64 MiB of one in-memory `Bytes` value, and a text column too big to lay out end to end under the allocation limit: none of these stops the program. A file is read through the footer's block offsets and lengths (as pyarrow does), so Feather written by polars, whose first message has no continuation marker and whose dictionaries follow the batches that use them, reads like any other; a stream is read message by message. A stream of thousands of dictionary-delta batches is read in time linear in its size.

What is read: every Arrow type that has a frames column kind — signed and unsigned integers (`i8` to `i64`, `u8` to `u64`, exact beyond 2^53), `float16` (widened to `f32`), `float32`, `float64`, booleans, `utf8`, `large_utf8` and `utf8_view`, `binary`, `large_binary`, `binary_view` and `fixed_size_binary`, `decimal32`, `decimal64`, `decimal128` and `decimal256`, `date32` and `date64`, `time32` and `time64`, timestamps of all four units with their zone, durations, intervals (year-month as `i32`, the other two as structs), lists (`list`, `large_list`, `list_view`, `large_list_view`, `fixed_size_list`), structs, maps, run-end-encoded arrays and dictionary-encoded arrays of any value type (they become `category`, ordered if the schema says so). Dictionaries that arrive in several batches are unified in the order values first appear, as pyarrow does, and dictionary deltas and replacements are applied in order. LZ4-frame and Zstandard compressed bodies are read. The pandas metadata of a file written by pandas is used as `frame_read_parquet` uses it: the index columns become the frame's index (`frame_index_names`), and a `pandas.period` or `pandas.interval` extension type is restored as a `period` or `interval` column.

Durations in Parquet. Parquet has no duration type, so a `duration` column is written as INT64 with the Arrow schema in the file's metadata, as pyarrow writes one (every unit, nested columns too); a file whose Arrow schema names a duration reads as a `duration` column in its unit, and the time zone the Arrow schema names reads as the column's `tz`.

Time units. A `timestamp` or `duration` column in seconds, milliseconds, microseconds or nanoseconds keeps its unit through Parquet, as pandas does: `TIMESTAMP(MILLIS)` reads as `datetime64[ms]`, `MICROS` as `[us]`, `NANOS` and INT96 as `[ns]` with every digit (a seconds column is written as milliseconds, as pyarrow writes it, and reads back as milliseconds; a value that does not fit is `E_FRAME_VALUE`, never a wrap). An INT96 or nanosecond value outside the years 1677 to 2262 does not fit nanoseconds in 64 bits: when every such value is a whole number of microseconds the column is read in microseconds (pandas wraps it into the wrong year), and when any has digits below the microsecond the read is `E_PARQUET_VALUE` naming the column and row. In a dataset of several files the unit of the first file is the column's, and a later file is cast to it when no digit is lost (`E_FRAME_VALUE` otherwise), as pyarrow reads them; times of day follow the same rule. Lists, structs and maps that hold timestamps and times are written and read in each unit. Filters (`parquet_filter_timestamp`, in microseconds) compare a nanosecond column with every digit, and its row-group statistics are widened to the microsecond so no group is cut that holds a match. A `time` column may hold nanoseconds (meta `unit` = `ns`; microseconds when absent): `time64[ns]` of Arrow and `TIME(NANOS)` of Parquet and polars read exactly and are written back as themselves, `column_from_nanos_of_day` builds one, `column_as_unit(column, "us" | "ns")` changes the unit (rounding down to microseconds), and time comparisons and differences use the finer unit of the two. A Parquet `TIME` column now reads as a `time` column (it was `i64` microseconds). The std:parquet functions keep microseconds in `ints`; the unit rides beside them in `offsets` and `codes` (see `language/stdlib/parquet.gu`).

Written: `frame_write_feather(frame, path, codec)` (codec `"lz4"`, `"zstd"` or `"none"`, record batches of 65,536 rows, as `DataFrame.to_feather`), `frame_write_arrow_file(frame, path)`, `frame_write_arrow_file_bytes(frame, options)`, `frame_write_arrow_stream(frame)` (bytes) and the `_with` forms that take an `ArrowWriteOptions` (`arrow_write_options()`, `feather_write_options()`, `arrow_write_with_compression`, `_with_level`, `_with_chunk_rows`, `_with_index`, `_with_pandas_metadata`). Files are written atomically. A category column is written dictionary-encoded, a `text` column as `utf8` (or `large_utf8` when its bytes would not fit 32-bit offsets), timestamps keep their unit and zone, and the pandas metadata is written so that `pd.read_feather` restores the index and the categories. A frame with an index of its own is written with the index as columns and the metadata, as `DataFrame.to_feather` (pyarrow 26) and `pa.Table.from_pandas` do; `arrow_write_with_index(options, "false")` drops it. A `columns` list in a read leaves out an index it does not name (the rows then have a default index), as pandas does. Compression names are exact (`uncompressed`, `none`, `lz4`, `zstd`) and `uncompressed` takes no level. Feather version 1 is read, not written. The files are read by pandas, pyarrow and polars with equal values (`evaluation/development/frames/verify_arrow.py` opens every file Guion wrote in `tests_arrow.gu` with all three).

Differences from pandas: a NaN in a float column is a missing cell, and an infinity is `E_FRAME_PARSE` naming the column and the first row (a `f64` column holds no infinity; the Parquet reader has the same rule; the rest of the file can be read by naming the other columns); repeated column names get pandas' suffixes (`a`, `a.1`; pandas keeps the repeats, and a repeated field name inside a struct is suffixed too, where pandas loses a value), and the writer refuses them (`E_FRAME_COLUMN`); an Arrow `null`-typed column is an all-missing `f64` (pandas has `object` of `None`); a union becomes a `json` column (the JSON of each row's active child, which pandas cannot hold) and an empty struct a `json` column of `{}`; big-endian files are read (every numeric buffer is swapped by its value width), except view types and month-day-nano intervals, which are `E_FRAME_FORMAT`; a `time64[ns]` value that is not a whole microsecond or is outside a day is `E_FRAME_PARSE` (pandas fails too), and a `date64` that is not a whole day reads as a `timestamp` column; a dictionary with a null entry has it dropped and one with a repeated value has the repeats merged (pandas refuses both); a dictionary of nested values reads as the nested values themselves; strings are written as `utf8` where pandas 3 writes `large_string`; interval Arrow types read as structs. a name asked for twice in `frame_read_feather_columns` is read once and repeated as `a`, `a.1` (pandas returns both); a pandas range index with a start, step or name of its own (`RangeIndex(5, 11, 2)`, or a named one) becomes the index column it stands for (`__index_level_0__` when unnamed), as pandas rebuilds it; a table with no columns keeps its row count; a Feather V1 `date32` (an `int32` array whose column metadata says `DATE`) is a `date` column and a V1 time a `time` column; an infinity inside a list, struct, run-end or map column names the top-level column and the row of the table (`column `v` row 2 ...`); a value that a timestamp, date or duration column of microseconds cannot hold (a `date64` or a `timestamp[ms]` of about 2^62, a `duration[s]` of 2^50) is `E_FRAME_PARSE` naming the column, and `column_cell_text` prints every timestamp a column can hold, years below 0 and above 9999 included. A `time64[ns]` column with a sub-microsecond value refuses the whole file, as pandas does (`has non-zero nanoseconds`), naming the column; the other columns are read by naming them. Ten small files from the Apache `arrow-testing` repository (`fixtures/binary/arrow/real/README.md` gives the origin and licence) are read and compared with pyarrow in the tests.

Tests: `tests_arrow.gu` (generated by `evaluation/development/frames/expected_arrow.py`) holds the expected values from pandas 3.1.1 and pyarrow 26.0.1 for fixtures of every type under `fixtures/binary/arrow`, Feather V1, V2 (none, LZ4, Zstandard), streams, dictionaries with deltas and replacement, run-end encoding, nested and view types, large offsets, decimals and pandas indexes, a write-and-read-back for 65 combinations, and damaged files (cut at 120 to 200 lengths and with 60 to 300 flipped bytes from a fixed seed each, for every shape). Speed (`bench_arrow.py`) follows.

Speed of Arrow and Feather (`bench_arrow.py`, 1,000,000 rows of an integer, a text, two float and a boolean column, release build, median of seven calls in one process, median of three runs, milliseconds; pandas 3.1.1, pyarrow 26.0.1):

| lane | frames | pandas (`read_feather`, `to_feather`) | frames / pandas | pyarrow (table functions) | frames / pyarrow |
|---|---|---|---|---|---|
| `read_feather` | 64 | 10 | 6.4 | 8 | 8.0 |
| `read_feather_zstd` | 79 | 14 | 5.6 | 11 | 7.2 |
| `read_feather_none` | 39 | 8 | 4.9 | 5 | 7.8 |
| `read_ipc_stream` | 39 | 4 | 9.8 | 1 | 39 |
| `write_feather` | 101 | 32 | 3.2 | 24 | 4.2 |
| `write_feather_none` | 50 | 14 | 3.6 | 17 | 2.9 |
| `write_ipc_stream` | 40 | 11 | 3.6 | 8 | 5.0 |

These are slower than pandas on the reads, by 5 to 10 times, and the 2-times target is not met there; the writes are 3.2 to 3.6 times (the pandas figure for `write_feather_none` has been 10, 14 and 37 ms in three runs, so that ratio is not steady). pyarrow does not decode an uncompressed Arrow file: it points its arrays at the file's bytes (the `none` and stream lanes take 1 to 6 ms for a 27 MB file) and hands them to pandas, while `frames` copies each column into its own arrays, unpacks the validity bits and checks every float for NaN and infinity (a `f64` column holds neither). Where the time goes in a read of the uncompressed file (about 34 ms of the 40): the text column 21 (the one native call over every batch is about 4, the other 17 is per-batch work on 26 batches of offsets and bytes), each float column 7, the integer column 5, the boolean column 3, reading the file 5. Where the time goes in an uncompressed write of 48 ms: building the bytes takes about 30 (text 18, float 5, integer 5, boolean 2) and the rest is the language's durable file write, about 18 ms, of which the disk's full flush (`F_FULLFSYNC` on macOS, which Python's `os.fsync` does not issue; with it Python takes the same 22 ms for 40 MB) is nearly all: a file that survives a power cut costs that. The validity bits, the float checks and the text column run in native functions, and the batches of a text, float, integer or boolean column are joined by one pass (text: one native call over every batch).

### Stata (`stata.gu`)

Reads and writes Stata's `.dta` files. `frame_read_stata(path)`, `frame_read_stata_with(path, options)`, `frame_read_stata_bytes(data)` and `frame_read_stata_chunks(path, rows, options)` read every format pandas reads: 102, 103, 104, 105, 108, 110, 111, 113, 114, 115 (the old fixed layout), and 117, 118 and 119 (the tagged layout), in either byte order. The options are pandas' `read_stata` options, built with `stata_read_options()` and the `stata_read_with_*` functions: `convert_dates` (`%tc` to a `timestamp` column in milliseconds, `%td`, `%tw`, `%tm`, `%tq`, `%th`, `%ty` to a `timestamp` column in seconds; `%tC` stays numeric, as in pandas), `convert_categoricals` (a variable with value labels becomes a `category` column whose categories are the distinct values present, in ascending order, named by their labels; with `frame_read_stata_chunks` and every row labelled, all the labels in file order, so every chunk has the same categories), `order_categoricals`, `convert_missing`, `preserve_dtypes`, `columns` and `index_col`. `frame_read_stata_chunks` reads a number of rows at a time as `read_stata(chunksize=...)` does. `frame_read_stata_compressed(path, compression, options)`, `frame_read_stata_chunks_compressed` and `frame_write_stata_compressed(frame, path, options, compression)` take pandas' `compression` argument (`infer`, `none`, `gzip`, `bz2`, `xz`, `zstd`, `zip`, `tar`) by name. `stata_reader_open` gives the header (the version, the variables, the value-label sets with `stata_value_labels`, the variable labels with `stata_variable_labels`) without reading the rows. A `byte`, `int` and `long` variable are `i8`, `i16` and `i32` columns, a `float` an `f32` and a `double` an `f64`; a string variable is `text`, and a strL is `text` (or `bytes` if the file marks it binary). Missing values (`.`, `.a` to `.z`, and the older single code) are a missing cell. Integers keep their exact value.

Written: `frame_write_stata(frame, path)` and `frame_write_stata_with(frame, path, options)` (which also returns the warnings pandas would raise, as a list of the same texts) and `stata_write_bytes(frame, options)` write formats 114, 117, 118 and 119 in either byte order, with `stata_write_options()` and `stata_write_with_version`, `_with_dates` (a column to `tc`, `td`, `tw`, `tm`, `tq`, `th` or `ty`; a timestamp column not named is `tc`), `_with_index` (as `write_index`; an unnamed index is the column `index`, or `level_0` when a column has that name), `_with_byteorder`, `_with_time_stamp`, `_with_data_label`, `_with_variable_labels`, `_with_value_labels` and `_with_strl`. The conversions are `DataFrame.to_stata`'s, one by one: a `bool` is a byte, an unsigned or `i64` column is the smallest Stata type that holds its values (an `i64` column outside the 32-bit range becomes a `double`, with the precision warning at 2^53), a byte or int outside Stata's valid range is widened, a `float32` above Stata's largest becomes a `double`, a `float64` above 8.988e307 is `E_FRAME_VALUE`, a missing number is Stata's `.`, a missing string is empty, a category column is written as its codes with a value-label table (non-text categories become text, with the same warning), an invalid, reserved, duplicate or too long column name is renamed the way pandas renames it (with the warning), strings over 244 characters are `E_FRAME_VALUE` in 114 and a strL in 117 and later (as are strings over 2,045 bytes and the columns named in `_with_strl`; equal texts share one entry), the text of 114 and 117, fixed-width and strL alike, is latin-1 (a character it has not is `E_FRAME_VALUE` naming the column and the row) and that of 118 and 119 UTF-8 (pandas writes a 117 strL as UTF-8 and reads it back as latin-1, so an `é` comes back as `Ã©`; here the file reads back the same in pandas and in this reader, and pyreadstat reads a 117 file with `encoding="latin-1"`). A NUL inside a text would end a fixed-width text, so it is `E_FRAME_VALUE` naming the column and the row in 114 and goes to a strL from 117 (pandas cuts the text there without a word). A `%tc` column holding times finer than a millisecond is written in milliseconds, as pandas does, and the returned warnings say so. A file that would pass `max_file_bytes` or 64 MiB is an `Err` naming the limit (a 119 file of 120,000 variables is over it). A column of another kind (`list`, `decimal`, `bytes`, ...) or a timestamp with a time zone is `E_FRAME_KIND` naming the column. The file is written atomically. With no `time_stamp` the header holds `01 Jan 1970 00:00` where pandas holds the time of the write, so that the same frame always gives the same file; pass a time stamp (`dd Mon yyyy hh:mm`) to set it.

Not-a-number and infinity: in a `.dta` file every float or double above the largest ordinary value is one of Stata's missing codes (`.` and `.a` to `.z`), so a NaN and both infinities are missing values, as pandas reads them (the three gave NaN there; `nonfinite_*` cases); this reader makes no error for them.

Differences from pandas: integer variables that have missing values stay `i8`, `i16` or `i32` columns with a missing cell, where pandas gives `float64` (`preserve_dtypes=False` gives `i64` for them, and `f64` for the floats); `convert_missing` gives a `json` column (the numbers, and the codes as text such as `".a"`) where pandas gives an object column of `StataMissingValue`, and, as in pandas, it is for numeric variables without value labels or dates; a NaN or an infinity stored in a float variable reads as missing (a frame holds neither); a binary strL is a `bytes` column where pandas shows the Python `repr` of the bytes; a 118 or 119 file with a text that is not UTF-8 reads that whole column as latin-1 (pandas decides string by string); a value that has no label in a categorical variable shows as the text of the number (`4`) where pandas mixes the number into the categories (`4.0`); dates have the unit of the format (milliseconds for `%tc`, seconds for the rest) and may lie outside the years pandas' datetimes hold; the writer's time stamp is fixed (above); the writer's warnings are returned, not raised; a timestamp column with a time zone is `E_FRAME_KIND` where pandas writes the clock time of the zone. Format versions pandas refuses (112, 116, 120 and later) are `E_FRAME_FORMAT`; a damaged file (cut anywhere, a flipped byte, a count or offset that points outside the file) is `E_FRAME_PARSE`, never a fault, and no count in the file sizes an allocation before it has been checked against the bytes that are there.

Tests: `tests_stata.gu` (generated by `evaluation/development/frames/expected_stata.py`) holds the expected values from pandas 3.1.1 for files pandas writes (114, 117, 118 and 119, both byte orders, with dates of every format, value labels, strL and missing values), for files the script lays out byte by byte for every older format (102 to 115, both byte orders where the format allows) and for the corners Stata itself writes (every missing-value code in every type, strL with binary content, labels with negative codes, files with no rows), for every read option, for chunks, for refused versions and missing files, for damaged files (each of eleven fixtures cut at 150 to 300 lengths and with 100 to 300 flipped bytes from a fixed seed), and for 55 writer cases (45 files and 10 refusals) whose files `evaluation/development/frames/verify_stata.py` compares byte for byte with pandas' `to_stata` (all 45 are the file pandas writes, and the warnings are pandas' texts) and opens with pandas and pyreadstat. No file that Stata itself wrote is among the fixtures (none is bundled with pandas, and a downloaded file is not trusted as a fixture); the older formats are checked against pandas' reading of files laid out from the format description, not against Stata. Speed (`bench_stata.py`, 1,000,000 rows of an integer, a text, two float and a boolean column, release build, median of seven calls in one process, median of three runs, milliseconds; pandas 3.1.1):

| lane | frames | pandas | frames / pandas |
|---|---|---|---|
| `read_dta_114` | 73 | 181 | 0.40 |
| `read_dta_118` | 73 | 181 | 0.40 |
| `write_dta_114` | 225 | 435 | 0.52 |
| `write_dta_118` | 200 | 430 | 0.47 |

Every lane is faster than pandas (the reads 2.5 times, the writes 1.9 to 2.1 times); the checksums of each lane agree.

### SPSS (`spss.gu`)

Reads SPSS's `.sav` (no compression and row compression, "bytecode") and `.zsav` (zlib) files, in either byte order, as `pandas.read_spss` does (it calls pyreadstat's `read_sav`). `frame_read_spss(path)`, `frame_read_spss_with(path, options)`, `frame_read_spss_bytes(data)` and `frame_read_spss_bytes_with(data, options)` give the frame; `spss_reader_open(path)` and `spss_reader_from_bytes(data)` give the header, the variables (name, label, print and write format, missing-value definition, measure, value-label set), the label sets, the file's documents (notes), the file label, the product, the creation time and the encoding, without reading the rows, and `spss_read_rows(reader, options)` reads them. The options are built with `spss_read_options()` and `spss_read_with_categoricals` (pandas' `convert_categoricals`: a variable with value labels becomes a `category` column whose categories are the labels, with the values that have no label among them, numbers first), `spss_read_with_user_missing` (keep user-defined missing values as the values they are, as pyreadstat's `user_missing`; by default they are missing), `spss_read_with_dates`, `spss_read_with_columns` (`usecols`; the columns come in file order), `spss_read_with_rows` (pyreadstat's `row_offset` and `row_limit`), `spss_read_with_encoding` (pyreadstat's `encoding`: a name that replaces the encoding the file gives, for the texts and the labels; an unknown name is `E_FRAME_FORMAT`) `spss_read_with_metadata` (on by default) and pyreadstat's remaining options: `spss_read_with_as_category(options, false)` (`formats_as_category=False`: a labelled column is the label of each value that has one and the number of each that has none, a `json` column when both occur, text when every value has a label), `spss_read_with_ordered` (`formats_as_ordered_category`: an ordered category over the labels and the unlabelled values in value order; a missing value or a labelled date is `E_FRAME_VALUE`, as pyreadstat's error), `spss_read_with_pandas_dates` (`dates_as_pandas_datetime`: a date is a `timestamp` column), `spss_read_with_metadata_only` (`metadataonly`: no rows, every column `f64`) and `spss_read_with_extra_formats(options, dates, datetimes, times)` (`extra_date_formats`, `extra_datetime_formats` and `extra_time_formats`: format names such as `MOYR`, case as written, a width after the name ignored; only date-like formats match).

The frame carries what pyreadstat puts in its `metadata` (and `pandas.read_spss` in `df.attrs`) in `frame_attrs`, one note per name, each a JSON text: `column_names`, `column_labels`, `column_names_to_labels`, `file_encoding`, `file_label`, `file_format`, `number_columns`, `number_rows`, `notes`, `creation_time` and `modification_time` (`2020-01-01T10:11:12`), `table_name`, `variable_value_labels`, `value_labels` (the sets, named `labels0`, `labels1`, ...), `variable_to_label`, `original_variable_types` (`F8.2`, `A12`, `DATETIME22`), `readstat_variable_types`, `variable_storage_width`, `variable_display_width`, `variable_alignment`, `variable_measure`, `missing_ranges` (only with `spss_read_with_user_missing`), `missing_user_values` and `mr_sets` (the multiple-response sets: type, whether dichotomy, counted value, label and variables; a line of the record that cannot be read ends the sets, as in pyreadstat). Only the columns asked for are listed. A number in a label set's key is Python's text of the float (`1.0`).

A number is an `f64` column (an integer variable too, as in pandas), with the system-missing value, the highest and lowest values and (unless asked for) the user-defined missing values (a list, a range, or a range and one value) as missing cells; a string is a `text` column with the trailing spaces cut, an embedded NUL dropped, in the file's encoding (UTF-8, a Windows code page, ISO 8859, Shift JIS, GBK, Big5, EUC-KR and the other encodings of the Encoding Standard, by the name the file gives or its code page); a very long string (over 255 bytes, stored by SPSS as several variables) is one column; a long variable name is the name; a repeated name gets the suffix `_duplicated1` as in pyreadstat. A variable with a `DATE`, `ADATE`, `EDATE`, `SDATE` or `JDATE` format is a `date` column, `DATETIME` and `YMDHMS` a `timestamp` column in microseconds, `TIME` and `DTIME` a `time` column, from SPSS's seconds since 1582-10-14, as pyreadstat does; every other format (`MOYR`, `WKDAY`, `MONTH`, `QYR`, `WKYR`, `MTIME`, `F`, ...) stays a number. A labelled date is not matched with its labels (as in pyreadstat). The weight variable is a plain column. The number of cases is the header's, or the extension record's when the header does not know it.

The compressed data is expanded in Guion, with array kernels (the commands of each block are found at once, then every command turned into its value in a few passes over arrays); there is no Rust function behind it. Damaged files (cut anywhere, a flipped byte, a count, length or offset that points outside the file, a zlib block that does not inflate to the size the trailer gives, a header that says more cases than the file holds) are `E_FRAME_PARSE`, never a fault; the data is limited to the run's allocation limit and the inflated size to the source limit, before anything is allocated. A file with a compression code or layout code that SPSS does not have, or a name of an encoding that is not known, is `E_FRAME_FORMAT`; a column named in `usecols` that the file does not have is `E_FRAME_COLUMN`.

Not-a-number and infinity: pandas gives a NaN and infinities as they are; here a NaN is a missing value and an infinity is `E_FRAME_PARSE` naming the column and the row (the rest of the file reads by naming the other columns in `usecols`; `nonfinite_*` cases).

Differences from pandas: a column named in `usecols` that the file does not have is an `Err` (pyreadstat ignores it); a date outside what a frame can hold (more than 9e12 seconds from 1970) is an `Err` where pyreadstat raises `OverflowError` (and pandas' nanosecond datetimes fail for any year before 1678 or after 2262, which frames holds); a date column with no rows keeps the kind `date`, `timestamp` or `time` (pandas gives an object column); infinite numbers cannot be held and are an `Err` (pyreadstat gives NaN for SPSS's highest and lowest values, as does this reader); the metadata is a set of JSON texts in `frame_attrs` and not Python objects, `creation_time` and `modification_time` are ISO texts, pyreadstat's `metadata_only` has no counterpart (`spss_reader_open` reads the header alone), an unknown IBM or EBCDIC code page is `E_FRAME_FORMAT`, and a file written by SPSS with a two-digit year before 70 is 20yy, after it 19yy (pyreadstat reads 69 as 1932 through a quirk; this reader gives 2069). There is no SPSS writer.

Tests: `tests_spss.gu` (generated by `evaluation/development/frames/expected_spss.py`) holds the expected values from pandas 3.1.1 (pyreadstat 1.3.8) for 162 cases (metadata of every file, the encoding option and the multiple-response sets included): files pyreadstat writes (plain, row-compressed and `.zsav`), and files the script lays out byte by byte (no compression, bytecode and zlib, both byte orders, with every kind of user-missing definition, strings from 1 to 1,000 bytes, a NUL inside a string, long and repeated names, value labels shared by several variables, on text, with unlabelled values, on a date, every date and time format, extreme numbers, 1,000 rows with zlib blocks of 512 to 5,000 bytes, a case count unknown, wrong or in the extension only, a weight variable and six encoding cases), with the options `usecols`, `convert_categoricals`, `user_missing`, dates off and rows, for the refused files, and for damaged files (seven fixtures cut at 200 to 300 lengths and with 150 to 300 flipped bytes from a fixed seed). No file that SPSS itself wrote is among the fixtures (a downloaded file is not trusted as a fixture); the layouts are checked against pyreadstat's reading of files laid out from the format description. Speed (`bench_spss.py`, 1,000,000 rows of an integer, a text, two float and a boolean column written by pyreadstat, release build, median of seven calls in one process, median of three runs, milliseconds, against `pandas.read_spss`; pandas 3.1.1):

| lane | frames | pandas | frames / pandas |
|---|---|---|---|
| `read_sav_plain` | 104 | 930 | 0.11 |
| `read_sav_bytecode` | 761 | 484 | 1.57 |
| `read_zsav` | 827 | 543 | 1.52 |

The uncompressed read is 9 times faster than pandas; the two compressed reads are about 1.5 times slower, inside the 2 times the bytecode expander was allowed before it would move to Rust (nearly all of the time is the expander's passes over arrays of six million commands); the checksums of each lane agree.

## ORC files (`orc.gu`, `orc_writer.gu`)

Reads and writes Apache ORC, as `pandas.read_orc` and `DataFrame.to_orc` do (they call pyarrow, which wraps the C++ library of the format). The reader and writer are Guion, over nine small pure Rust kernels for the run-length, decimal and bloom filter streams (artifact format 116, codes 36 to 44: `native_orc_rle_decode`, `native_orc_byte_rle_decode`, `native_orc_rle_encode`, `native_orc_byte_rle_encode`, `native_orc_bool_encode`, `native_orc_decimals_decode`, `native_orc_decimals_encode`, `native_orc_bloom_build` and `native_orc_decimals_range`); a program that uses ORC needs a runtime of format 116, and the file operations run in the native runtime only (the browser VM answers `R_HOST_UNSUPPORTED`, the kernels themselves run there).

### Reading

- `frame_read_orc(path)`, `frame_read_orc_bytes(data)`, `frame_read_orc_columns(path, names)`, `frame_read_orc_options(path, options)` and `frame_read_orc_bytes_with(data, options)`. `OrcReadOptions` (`orc_read_options()`, `orc_read_with_columns`, `orc_read_with_filters`, `orc_read_with_stripes`): `columns` (the columns named, in the order of the file, as pyarrow gives them; a name the file lacks is `E_FRAME_COLUMN`), `filters` (pyarrow's disjunctive normal form, built with `parquet_filter_int`, `_ints`, `_float`, `_text` and `_bool` exactly as for `frame_read_parquet_filtered`: the rows that satisfy every filter of at least one group; a null satisfies no comparison) and `stripes` (the numbers, from 0, of the stripes to read; one past the end is `E_FRAME_ARGUMENT`). `frame_read_orc_stripe(path, number)` reads one stripe.
- Layout: the protobuf tail, every stripe, the schema of every type (`boolean`, `tinyint`, `smallint`, `int`, `bigint`, `float`, `double`, `string`, `char`, `varchar`, `binary`, `decimal`, `date`, `timestamp`, `timestamp with local time zone`, `array`, `map`, `struct` and `uniontype`), the file versions 0.11 and 0.12, and the three compressions of the format with their block framing (zlib, Snappy, LZ4, Zstandard and LZO).
- Encodings: run-length v1 and v2 with every sub-encoding (short repeat, direct, patched base, delta), byte and boolean run-length, direct and dictionary strings (both versions), and the two decimal encodings: the old one (a variable-length integer and a scale stream, where the old Hive writers' `decimal(0,0)` is read as precision 38 with the scale of each row) and the 64-bit one of precision up to 18.
- Calendars: a file whose footer says the writer used the hybrid Julian and Gregorian calendar (the Java library before ORC 1.7 and Hive, which is a flag of 1, or no flag together with a Java writer) is read so that the date label is kept (`1500-01-01` as written is `1500-01-01` here), converted to the proleptic Gregorian calendar frames use; a file that says proleptic Gregorian, and every C++ file, is read as it is. Timestamps before 1970 are read from both the Java form (the seconds one above the floor, nanoseconds from 0 to 999,999,999) and the C++ form (seconds cut towards zero, a negative count of nanoseconds). A `timestamp` is read as the wall-clock time of the zone the writer names (an old file's zone is looked up in the zone database), a `timestamp with local time zone` as the UTC instant, with `tz` UTC on the column, as pandas has it.
- What is skipped: a `columns` list reads no stream of the columns it does not name. `filters` use the statistics of each stripe (the metadata section) and the statistics of each row group (the row index) to skip stripes and to decide which rows of a stripe to keep (a stripe that cannot match is not decoded); the rows of a stripe that is read are decoded as a whole and then selected, since a run-length stream cannot be entered in the middle without its positions; the exact row mask is computed on the decoded values, so the statistics only ever skip.
- `orc_metadata(path)` (`OrcMetadata`: rows, stripes with their rows, offsets and bytes, columns, type texts, schema, compression, compression block, format version, writer, writer version, calendar, row index stride, the user metadata keys and values, whether it is encrypted, file bytes), `orc_schema(path)`, `orc_stripe_rows(path)` and `orc_statistics(path)` (a frame with the type, the count of values, whether any is missing and the least and greatest value of each column of the schema, nested ones too). `_bytes` forms take the file's bytes.
- A file the format allows and pyarrow refuses is read here: timestamps in the years 1 to 9999 (pyarrow raises for nanoseconds outside 1677 to 2262; the column here keeps microseconds exactly), a root type that is not a struct (one column, `_col0`), LZO blocks, a postscript with no magic and no version (the oldest Hive files), and a union (read as a `json` column of its values, since a frame has no union kind).
- Errors: a column encrypted by the file (ORC column encryption) is `E_FRAME_FORMAT` that names it; a damaged file is `E_FRAME_FORMAT` (a structure that does not hold together: a cycle in the types, a stripe outside the file, a count of rows the streams cannot supply, a stream cut short) or `E_FRAME_PARSE` (a value that cannot be one: a nanosecond count beyond a second, a time outside the years 1 to 9999, a decimal with more digits than its precision); a NaN in a float column reads as a missing value and an infinity is `E_FRAME_PARSE` naming the column, as for Parquet and Arrow. A count a file claims (rows, list lengths, dictionary sizes, a compression block) is checked against what the bytes and the allocation limit can hold before anything is allocated.

### Writing

- `frame_write_orc(frame, path)` writes a file as `to_orc` does (zlib, stripes of 64 MiB, row groups of 10,000 rows) and returns the rows; `frame_write_orc_with(frame, path, options)` and `frame_write_orc_bytes(frame, options)` take an `OrcWriteOptions` (`orc_write_options()` and `orc_write_with_compression` (`none`, `zlib`, `snappy`, `lz4`, `zstd` or `lzo`), `_level` (zlib 0 to 9, Zstandard 1 to 22; the default is 6 for zlib and 1 for Zstandard, the level pyarrow works at), `_block_size`, `_stripe_size`, `_row_index_stride` (0 for no row index), `_dictionary_threshold` (a string column is dictionary-encoded when its distinct values are at most this fraction of the values: 0.8 as the C++ library has it, 0 for never and 1 for always), `_bloom_filters(columns, fpp)`, `_index` and `_metadata` (user key and value pairs kept in the footer)).
- What is written: a row index for every column with the statistics of each row group and the positions that let a reader enter every stream at the start of a group (checked by seeking with pyorc), statistics for the file, each stripe and each row group (the count, whether any value is missing, the minimum and maximum, the sum where it fits, the length of text and bytes, the true count of booleans, decimal and date bounds, timestamp bounds), UTF-8 bloom filters (the 64-bit Murmur3 hash of the C++ and Java libraries, so their readers can use them) for the columns named in `bloom_columns`, nested columns (a list, map or struct whose children are written only for the rows that exist), sorted dictionaries, run-length v2 for integers (short repeat, delta and direct, chosen by the kernel for each run; patched base is read, not written), decimals of precision up to 38 (the encoding every reader opens: a variable-length integer for each value and a stream of scales), timestamps as UTC (writer zone UTC, proleptic Gregorian calendar flag 2, the Java form of seconds and nanoseconds for the second before 1970 and the C++ form of a negative count where the format asks for it), and the footer with the writer id 100 (a writer this project owns; readers treat an unknown writer as a C++ one) and the software name `guion-frames`.
- `index` is `auto` (the columns of the frame are written, its index columns among them), `true` (a frame with no index column also gets its row numbers as `__index_level_0__`, which is what `to_orc(index=True)` writes) or `false` (the columns that are the frame's index are left out). `to_orc` raises `ValueError` for a frame whose index is not the default one; here such an index is written as the columns it is.
- Kinds: signed and unsigned integers (a `u64` value above the signed range is `E_FRAME_VALUE`), floats, booleans, text, bytes, dates, timestamps (a time zone makes the column a `timestamp with local time zone`), decimals up to 38 digits, `category` columns (written as their values), sparse columns (dense), `json` columns (as text), lists, maps and structs (a list or map of a null row that still holds values is `E_FRAME_SHAPE`). A `time`, `duration`, `period` or `interval` column and a decimal of more than 38 digits are `E_FRAME_KIND`: ORC has no type for them.
- LZO: the format has an LZO compression and no LZO compressor is part of Guion, so a file written with `lzo` holds every block as it is (a block the format allows to stay uncompressed), which every reader opens; the reader decompresses real LZO blocks.

### Checks

`tests_orc.gu` (generated by `evaluation/development/frames/expected_orc.py`: 136 tests with the expected values of pandas 3.1.1 over pyarrow 26, seeded files of pyorc 0.12 and pyarrow, and the examples of the Apache ORC project under `fixtures/binary/orc/apache`) covers every type and compression, both string encodings, nested columns, the integer sub-encodings, writer zones, the calendar flags, `columns`, `filters`, stripes, metadata, statistics, and writes each of a set of files with six option sets and reads them back; `tests_orc_damaged.gu` (107 tests) reads every fixture cut at every length at the ends and at 150 places between, with seeded byte flips and runs of bytes (120 each, filtered and metadata reads among them), with every one of the last 48 bytes set to five values, and 30 files built by hand (cycles, 2^62 rows, list lengths of 2^40, a dictionary of 2^31 entries, forged postscripts); each must come back as an `Ok` or an `Err`. `verify_orc.py` opens what the tests wrote with pyarrow and pyorc (equal tables, row counts, seeks into the middle of the file, statistics against the data, bloom filters against an independent hash). A file pyorc's own reader cannot seek in (a direct string column that starts with nulls) is not seeked.

### Differences from pandas

- Dates and timestamps outside 1677 to 2262 are read in microseconds where pyarrow raises; a union is a `json` column; an unsigned integer column is written as the next wider signed type (`u8` as `smallint`, `u16` as `int`, `u32` and `u64` as `bigint`; a `u64` value above the signed range is an `Err`), where ORC has no unsigned types; a `category` column is written as its values; a tz-aware column keeps no zone name in the file, it reads back as UTC instants.
- `columns` returns file order, which is what pandas gives. `filters` and `stripes` are not arguments of `read_orc`; they are the dataset arguments pyarrow's reader has (`filters` as `frame_read_parquet_filtered`).
- `frame_write_orc` accepts a non-range index (pandas raises) and the `index` option has the values of `to_parquet`; `lzo` writes uncompressed blocks (see above); the writer id is `100`.
- The values of a float column that is NaN are missing values (pandas keeps NaN), and an infinity is an error (pandas keeps it).
- A sum statistic that could leave the range of a 64-bit integer or a double is left out of the file (the field is optional); the Java and C++ writers do the same for integers that overflow.

### Speed

1,000,000 rows of `generate.py` (an `i64`, a text with 1,000 values, two `f64` with about 1% missing and a `bool`), release build, median of seven calls after a warm-up, median of three runs (`bench_orc.py`, milliseconds, the same file contents and the same compression on both sides):

| lane | frames | pandas | frames / pandas |
|---|---|---|---|
| `read_orc` (zlib) | 113 | 107 | 1.06 |
| `read_orc_zstd` | 75 | 50 | 1.50 |
| `read_orc_none` | 53 | 32 | 1.66 |
| `write_orc` (zlib) | 503 | 410 | 1.23 |
| `write_orc_zstd` | 157 | 102 | 1.54 |
| `write_orc_none` | 114 | 68 | 1.68 |

No lane is faster than pandas; the slowest is 1.68 times its time. Files written by frames are smaller than the ones pyarrow writes for the same data (zlib 14.3 MB against 15.3 MB, Zstandard 16.1 against 16.8, uncompressed 17.3 against 20.1).
