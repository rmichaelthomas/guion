# The basics list

**Version 2, as of Guion 0.18.0.**

This is the list of tasks a small program usually needs, with the function that covers each. The claim it supports is exactly this one: **Guion covers the basics as of this list.** It is not a claim that Guion covers everything a program might need, and the list is versioned so the claim can be checked: a test (`crates/cli/tests/basics_list.rs`) fails if any function named in the "Covered by" column is missing from the shipped standard library or the built-in functions.

Each release that changes the list raises its version and says so in the changelog. Adding a row is an addition; removing a row or changing what covers it is a change to this list and is stated the way any other break is.

Functions in the `std:` modules need `import "std:MODULE"`; the built-in functions (`print`, `read_text`, `len` and so on) need no import. `guion doc --all` lists every function and its module.

## Covered

| Basic | Covered by | Notes |
|---|---|---|
| Print and write to standard error | `print`, `eprint` | An enum value shows as it is written, `Circle(3)`. |
| Format values into text | `to_text`, `format_float` | f-text holds any printable value and takes a format, `f"{price:>10,.2f}"`. |
| Read and write a whole file | `read_text`, `read_bytes`, `write_text`, `write_text_atomic`, `write_bytes` | Needs a file grant; `write_text_atomic` replaces a file in one step. |
| Read a file line by line | `file_open_lines`, `file_next_line`, `file_close` | Streams, so memory stays bounded. |
| Files and directories | `fs_exists`, `fs_size`, `fs_list_dir`, `fs_walk`, `fs_disk_usage`, `fs_free_space`, `fs_is_link`, `fs_make_link`, `fs_open_writer`, `fs_write`, `fs_close_writer`, `fs_make_dir`, `fs_copy`, `fs_rename`, `fs_remove`, `fs_remove_all`, `fs_temp_dir` | `fs_walk` is a built-in, not part of `std:fs`; `fs_disk_usage`, `fs_free_space` and `fs_is_link` need `import "std:fs"` and the file-read grant; `fs_make_link` needs the file-write grant. |
| File paths | `path_join`, `path_basename`, `path_dirname`, `path_extension`, `path_normalize` | |
| Text | `len`, `text_slice`, `text_find`, `text_starts_with`, `text_ends_with`, `text_split`, `text_join`, `text_trim`, `text_replace`, `text_chars`, `text_casefold`, `text_normalize`, `text_repeat`, `text_pad_left`, `text_pad_right` | |
| Parse and format numbers | `text_parse_integer`, `text_parse_float`, `text_parse_decimal`, `int_to_text`, `float_to_text`, `int_to_float`, `float_to_int` | |
| Maths | `math_abs`, `math_pow`, `math_floor`, `math_round`, `math_log`, `math_sin`, `sqrt` | |
| Part of a list, text or bytes; test membership | `list_slice`, `text_slice`, `bytes_slice`, `list_contains`, `map_has` | `xs[1:3]`, `x in xs`, `x not in xs`. |
| Sets | `set_of`, `set_new`, `set_add`, `set_remove`, `set_has`, `set_union`, `set_intersection`, `set_difference`, `set_to_list` | `Set[Int]` and `Set[Text]`, with `len`, `in` and `for`. |
| Change an item of a list or map | `list_set`, `map_set` | `set xs[i] = v`, `set m[k] += 1`, also through fields. |
| Lists and maps | `list_push`, `list_get`, `list_set`, `list_insert`, `list_remove`, `map_get`, `map_set`, `map_has`, `map_remove`, `map_keys`, `map_values` |`for k, v in m` walks keys with values and `for i, x in enumerate(xs)` numbers items. A tuple `(a, b)` returns or holds several values; `let a, b = f()` takes it apart. |
| Slice, join, search and gather lists | `list_slice`, `list_concat`, `list_reverse`, `list_contains`, `list_index_of`, `list_count`, `list_take` | Each returns a new list; two lists also join with the `+` operator. |
| Number lists and their totals | `list_range`, `list_range_step`, `list_sum`, `list_min`, `list_max` | `list_range(0, 5)` is `[0, 1, 2, 3, 4]`; `list_min` and `list_max` give an `Option`. |
| Sorting | `sort`, `sort_by`, `sort_by_int_key`, `list_argsort` | `list_argsort` gives the indices that sort a list; `list_take(xs, list_argsort(keys))` orders `xs` by `keys`. |
| Pass a function to a function | `map_list`, `filter_list`, `fold_list`, `any_list`, `all_list` | Pass a named function or write one in place, `fn(x: Int) -> Int: x + offset`, which keeps the values it uses. The sorts, `parallel_map`, `try_parallel_map` and `start` take the same, closures included; a worker or task cannot capture a native resource, task or channel (`E_FN_CLOSURE`). |
| Handle a value that may be missing or fail | `Ok`, `Err`, `Some`, `is_ok`, `is_some`, `unwrap` | |
| Regular expressions | `regex_is_match`, `regex_find`, `regex_find_all`, `regex_replace`, `regex_split`, `regex_escape` | Linear time, except a pattern with a backreference or lookaround, which runs under a step budget. |
| JSON | `json_parse`, `json_stringify`, `json_get`, `json_index`, `json_object`, `json_array` | |
| CSV and JSON Lines | `csv_open`, `csv_next`, `csv_encode`, `jsonl_open`, `jsonl_next`, `jsonl_close` | |
| TOML and YAML | `toml_parse`, `toml_get_text`, `toml_render`, `yaml_parse` | YAML is read only. |
| Time and dates | `unix_time_ms`, `format_utc`, `parse_date`, `parse_timestamp`, `today_local`, `resolve_local` | Needs a clock grant. |
| Command-line arguments and environment | `args`, `env`, `parse_cli` | |
| Run another program | `process_run` | Needs a process grant naming the command. |
| Call a web service | `http_get`, `http_request`, `http_response_json` | |
| Serve HTTP | `http_server_listen`, `http_server_accept`, `http_server_respond` | The `web` package adds routing, sessions and templates on top. |
| URLs | `url_parse`, `url_encode_component`, `url_query_build`, `url_query_parse` | |
| Sockets and TLS | `tcp_connect`, `tcp_listen`, `udp_bind`, `tls_connect` | |
| Hashing and encoding | `crypto_sha256`, `crypto_hmac_sha256`, `hex_encode`, `base64_encode`, `base64url_encode` | |
| Random numbers | `random_new`, `random_next_range`, `crypto_random_bytes`, `crypto_random_hex` | The first two are seeded and repeatable; the last two come from the operating system. |
| Compress and archive | `gzip_compress`, `gzip_decompress`, `zlib_compress`, `zlib_decompress`, `deflate_compress`, `deflate_decompress`, `crc32`, `adler32`, `tar_write`, `tar_read`, `tar_list`, `tar_write_compressed`, `zip_list`, `zip_extract`, `zip_write`, `zstd_compress`, `zstd_decompress`, `bzip2_compress`, `bzip2_decompress`, `xz_compress`, `xz_decompress`, `brotli_compress`, `brotli_decompress` | |
| A database | `sqlite_open`, `sqlite_begin`, `sqlite_execute`, `sqlite_query`, `sqlite_commit`, `postgres_connect`, `postgres_query`, `postgres_execute`, `postgres_close` | SQLite, and a PostgreSQL server with a network grant. |
| Logging | `log_info`, `log_warn`, `log_error`, `log_open` | |
| XML and HTML | `xml_parse`, `xml_reader_file`, `xml_render`, `html_parse`, `html_select`, `html_sanitize`, `page_read` | No script in a page runs. |
| Email | `mime_parse`, `mime_build`, `smtp_new`, `smtp_send`, `imap_new`, `imap_select` | Needs a network grant to reach a server. |
| Images | `image_decode`, `image_resize`, `image_crop`, `image_encode_png`, `image_encode_jpeg` | Still images. |
| Version numbers | `parse_version`, `compare_versions` | |
| Run work on several threads | `parallel_map` | |
| Test a program | `assert` | Run with `guion test`. A failed comparison shows both sides; `assert(ok, "message")` shows the message. |

## Deliberately not covered

These are not in the standard library as of this list. A program that needs one uses a package or the host program.

| Not covered | Why it is on this list |
|---|---|
| Databases other than SQLite and PostgreSQL | Not in the standard library. |
| Graphical user interfaces | Not in the standard library. |
