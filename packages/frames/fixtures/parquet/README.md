# Parquet fixtures

Written by `evaluation/development/frames/generate_parquet.py` with pyarrow 26.0.1, DuckDB 2.0.1 and NumPy 2.5.4. The table of `types.*` has 3,000 rows in row groups of 1,000 (`id`, plus every kind the reader converts); the other files are described below.

| File | Bytes | sha256 |
|---|---:|---|
| `binary.parquet` | 731 | `d97670f0a7607e341b490b973a8c444e0e81671be8251759a3963aac7eb53bd8` |
| `binary_utf8.parquet` | 737 | `ec0f1ab842ba5a621c3a4242d57532a4dad8a44cc7fcd7f2e01ccf7d6d044e92` |
| `brotli.parquet` | 14139 | `f4762b1aad3d47e16d89c1c98aad602ed9a6fac52d260d0b1aa6319b6f9c405c` |
| `bytearray.delta.parquet` | 13734 | `290fe837654c73161baa70fc28931e1f9637a7a0ddae2489b06fd4ee8a5f1a0a` |
| `corrupt_footer.parquet` | 31077 | `ec4aaa4b77ad79eaaef80d85dcfbbb390ac49ed475bbac7c7b0395d93893c5fc` |
| `cut.parquet` | 21753 | `a70060854ca6b05e4933b9530950235cfa3efe58ad2c3db484a1ce72cafd5387` |
| `empty.parquet` | 467 | `b9e9dd20f9647e538e39491e7c9f5c2aa7fcca922d3ede95b6c83a29c2884ad9` |
| `empty_group_first.parquet` | 129 | `048cce3be2a1cd283a189d9b087ae8bf66dae6d794b4192a72b6e32beaba290f` |
| `empty_group_last.parquet` | 129 | `2506daf07db57348c20a247e7895bd0c46e7a370299c7b0a71e861e240295c44` |
| `empty_group_middle.parquet` | 204 | `b32d04febd9d5fc7e957094e48d3a2c4b063211bcd07bfb6a5eccb60135cb1bf` |
| `empty_group_top.parquet` | 123 | `e6d3b3f6401209fb3478a23189db92ba1908eef8d34b2dcfbb5107c3ea6de5f1` |
| `encrypted.parquet` | 7277 | `5bdc4fc45e69a54e1778eefde0f81ab1e4fdea672bcb4e25fb24a1d355712ce5` |
| `encrypted_ctr.parquet` | 8117 | `e8b3aa4846afb96d515a1bbb88d81e6c7b92ab0f3db0b450ee2f64df7203a31a` |
| `encrypted_nested.parquet` | 8318 | `ae6260839ecb6b11e18ab06a15739c60860e4b076694771f96001a2643f28d6b` |
| `encrypted_plain_footer.parquet` | 7385 | `bdaac32808cd96be42d0205e59b297bc71f08c87c4caf6296b18fe28fd121f6d` |
| `encrypted_uniform.parquet` | 8276 | `f796e44b5c5f2daee5d5f0a4dee1d0413f2070b6a19ccb5674bc57d395080f6e` |
| `footer_too_long.parquet` | 31077 | `8c4fc068f45be0dc9b02eae7d03a6e5c17b82cbf0d2c2ece7f7e7901b0ff3359` |
| `int96.parquet` | 409 | `f80b25acc3a4932fb7fafb4471c47dc2e5f99957914820ec78db9cfbae7453c1` |
| `lzo_hadoop.parquet` | 16075 | `2f5317d5bad752ee8e99ce10f4429b6af846af7db11e3e91c4fc6eab434741d0` |
| `lzo_raw.parquet` | 16059 | `f7e907e2078718bdcbf7511cdda4f3ad727257e9d14ac8aa16c7b69d07ca1ea5` |
| `nested.parquet` | 1267 | `9fe335801590e5dd11163251b1b30aedbc428cef9713576c03534d536ed289b5` |
| `nested_deep.empty.parquet` | 2261 | `7ab344d9cefc6b3cb75de11b3d0a14b75172beefa386183c7cc431683563dbd2` |
| `nested_deep.gzip.parquet` | 7810 | `e5d041a171190b83905ede82adaeb32e09c4204b4f72a2502366303900590ede` |
| `nested_deep.v2.parquet` | 28603 | `25b6a5320425152d44e87fffa9a9a75b104d59a6476c97912c0dd5d357ce61f2` |
| `nested_deep.zstd.parquet` | 57619 | `dd11db74fc6e5e50b700e5c36f5bf48f141d188b41573aab15945a4b08aedde8` |
| `not_parquet.parquet` | 135 | `0ef9e9ffc1d1db792adcf532b19cc150757aeda53b0128cdc7cd68787815c674` |
| `plain_ids.parquet` | 115 | `fd532d9102286c7bf9728e0ae2ae0db5865cbc098df37ad328a6a052eeb53307` |
| `types.duckdb.default.parquet` | 109454 | `37c2bc544c7046de315607a17f24c75c9c90799a9de9a59d10493fcd70a6d80d` |
| `types.duckdb.zstd.parquet` | 82722 | `a3ab3ae0be0ee29a92ca9efbf1f818e8442fc6d4d8102e5ce688be31415f4bfc` |
| `types.encodings.parquet` | 99497 | `2a2b9748d8b0091f7e8891e645bc8065b389c36e155df91eedccf89e74591a70` |
| `types.gzip.parquet` | 113251 | `6c916972ffee8999742d5873de6919520a65035318d6183261eb906d3c3f887c` |
| `types.lz4.parquet` | 133777 | `3d42e7f0d3f6eb8920fa4c84ea1f0d74b3305d62fec0ece8039a8f45224d389b` |
| `types.nodict.parquet` | 60592 | `c1dda467ae1b6a0632c33ab5b842fd0df2ef528c0398fc8cb550232466c4dbdd` |
| `types.none.parquet` | 179706 | `7cc3a8bc2a3566c7e1d3e290c2f8097d7da1fccb1f1a9c997fb6f17f73bb1605` |
| `types.pages.parquet` | 31077 | `946544e42729cadaef8f76c938ee2665ec0c381a4761240450c96c487915f357` |
| `types.snappy.parquet` | 135846 | `f5ead47484a7dd8cf63512f1fe97af9419457a54d650e6923b76de855693aac9` |
| `types.v2.none.parquet` | 73029 | `c4786117b51e8986c9822d25e2a848d7cc2f6cf235ff25cfe929ab89fedd43b4` |
| `types.v2.parquet` | 140408 | `2f8945f27e0ddb3801907017fb544b4d7833dd8f0ea4a9d964f95650de8ce42d` |
| `types.zstd.parquet` | 111564 | `d9887d47e98bfca834188eeb718f0e89e4695a322ae779c9bb9953800363754f` |
| `uint64_big.parquet` | 465 | `789e0899e4856c50e93fa03080ef8e2e2f5575a42951e215f022676535257059` |
| `uint64_big_late.parquet` | 649 | `b928b6d60ff3926c1e1722e266c6f6a2519c1f9a6e3545477b603ce5df73c38a` |

Total: 1556063 bytes.

What each group of files is for:

- `types.none`, `types.snappy`, `types.gzip`, `types.zstd`, `types.lz4`: one codec each (`lz4` is written as `LZ4_RAW`; pyarrow cannot write the older Hadoop-framed `LZ4`).
- `types.snappy` has version 1 data pages (pyarrow's default); `types.v2` has version 2 pages. `types.v2.none` and `types.nodict` hold eight of the columns (`id`, `i64_missing`, `f64_missing`, `bool_missing`, `text_missing`, `ts_us`, `dec_10_2`, `date32`) to keep the files small.
- `types.nodict`: no dictionary encoding. `types.encodings` (eleven columns): DELTA_BINARY_PACKED, DELTA_LENGTH_BYTE_ARRAY and BYTE_STREAM_SPLIT columns. `bytearray.delta`: DELTA_BYTE_ARRAY and DELTA_LENGTH_BYTE_ARRAY text in version 2 pages.
- `types.pages`: small pages and a dictionary that overflows, so one chunk holds pages of two encodings.
- `types.duckdb.default`, `types.duckdb.zstd`: the same table without `float16`, `uuid`, `time_ms` and `uint64` (DuckDB writes none of them from Arrow), written by DuckDB.
- `int96`: legacy INT96 timestamps. `empty`: two columns, no rows.
- Refusals: `uint64_big` and `uint64_big_late` (a value above the largest i64, the second after a null and a row-group boundary), `cut` (70 percent of `types.pages`), `corrupt_footer`, `footer_too_long` and `not_parquet`. `nested` (a list column) and `binary` (bytes that are not UTF-8, no annotation) read as a `list` and a `bytes` column; `binary_utf8` is the same shape with bytes that are UTF-8, and reads as text. `brotli` reads like any other codec.
- Written by `evaluation/development/frames/generate_parquet_nested.py` (pyarrow, and python-lzo for the LZO pages; a hand-written Parquet writer makes `lzo_raw` and `lzo_hadoop`, since pyarrow cannot write LZO): `nested_deep.zstd`, `nested_deep.v2`, `nested_deep.gzip` and `nested_deep.empty` (a struct of a list of text and a struct, a list of integers, a map of text to a list, a list of lists of text and a bytes column, each with missing values at every level, in small pages and several row groups, with version 2 pages in `.v2`); `lzo_raw` and `lzo_hadoop` (5,000 rows of an `i64` and a text column, LZO1X pages raw and in Hadoop's block framing); `encrypted`, `encrypted_plain_footer`, `encrypted_ctr`, `encrypted_nested` and `encrypted_uniform` (100 rows of an `i64`, a `f64`, a list of text and a struct, written with pyarrow's key tools, an in-memory KMS client and no double wrapping; `encrypted.keys.json` holds each file's data keys in hex, the footer key first and then one for each column key: `id` for `encrypted`, `encrypted_plain_footer` and `encrypted_ctr` (then `tags`), `tags` and `pt.x` for `encrypted_nested`). `expected/*.txt` is what pyarrow reads from each of them (see `parquet_reference.py`). The encrypted files change each time the generator runs, because their keys are random; the keys file changes with them.
- `../parquet-testing` holds files of the Apache parquet-testing repository (Apache-2.0, `LICENSE.txt` beside them): the nested lists, maps and structs, the old list structure and the encrypted files (every layout, AES-128 and AES-256, with the keys and the AAD prefix its README publishes), read in `crates/runtime/tests/parquet_nested.rs`. `expected/` holds what pyarrow reads from the unencrypted ones; the encrypted files all hold the same table, and `expected/encrypted.txt` is that table as Guion reads it, with the values checked against the generating formulas.
- Written by `evaluation/development/frames/craft_parquet_edges.py` (a small hand-written Parquet writer): `empty_group_top`, `empty_group_first`, `empty_group_middle` and `empty_group_last` hold a group with no field, as a top-level column and first, in the middle and last in a struct; the reader refuses them with `E_PARQUET_UNSUPPORTED` and never indexes past the leaves. `plain_ids` is the same writer's file with no empty group (three `i64` values).
