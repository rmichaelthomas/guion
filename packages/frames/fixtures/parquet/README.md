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
| `encrypted.parquet` | 2580 | `e00dab10140cdb80c3c7cb12f6fbcb5cd6423081d4a0c687b1a763a0ea8649e5` |
| `encrypted_plain_footer.parquet` | 2614 | `56040448c5a800d6492a572c985f69c19cca8a4faf9728aad6a71cc98b0ae725` |
| `footer_too_long.parquet` | 31077 | `8c4fc068f45be0dc9b02eae7d03a6e5c17b82cbf0d2c2ece7f7e7901b0ff3359` |
| `int96.parquet` | 409 | `f80b25acc3a4932fb7fafb4471c47dc2e5f99957914820ec78db9cfbae7453c1` |
| `nested.parquet` | 1267 | `9fe335801590e5dd11163251b1b30aedbc428cef9713576c03534d536ed289b5` |
| `not_parquet.parquet` | 135 | `0ef9e9ffc1d1db792adcf532b19cc150757aeda53b0128cdc7cd68787815c674` |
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

Total: 1392757 bytes.

What each group of files is for:

- `types.none`, `types.snappy`, `types.gzip`, `types.zstd`, `types.lz4`: one codec each (`lz4` is written as `LZ4_RAW`; pyarrow cannot write the older Hadoop-framed `LZ4`).
- `types.snappy` has version 1 data pages (pyarrow's default); `types.v2` has version 2 pages. `types.v2.none` and `types.nodict` hold eight of the columns (`id`, `i64_missing`, `f64_missing`, `bool_missing`, `text_missing`, `ts_us`, `dec_10_2`, `date32`) to keep the files small.
- `types.nodict`: no dictionary encoding. `types.encodings` (eleven columns): DELTA_BINARY_PACKED, DELTA_LENGTH_BYTE_ARRAY and BYTE_STREAM_SPLIT columns. `bytearray.delta`: DELTA_BYTE_ARRAY and DELTA_LENGTH_BYTE_ARRAY text in version 2 pages.
- `types.pages`: small pages and a dictionary that overflows, so one chunk holds pages of two encodings.
- `types.duckdb.default`, `types.duckdb.zstd`: the same table without `float16`, `uuid`, `time_ms` and `uint64` (DuckDB writes none of them from Arrow), written by DuckDB.
- `int96`: legacy INT96 timestamps. `empty`: two columns, no rows.
- Refusals: `nested` (a list column), `brotli`, `uint64_big` and `uint64_big_late` (a value above the largest i64, the second after a null and a row-group boundary), `binary` (bytes that are not UTF-8, no annotation), `cut` (70 percent of `types.pages`), `corrupt_footer`, `footer_too_long`, `not_parquet`, `encrypted` and `encrypted_plain_footer`. `binary_utf8` is the same shape with bytes that are UTF-8, and reads as text.
- encrypted: written with an in-memory KMS client (footer encrypted)
- encrypted_plain_footer: written with a plaintext footer; the id column is encrypted
