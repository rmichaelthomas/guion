# Files from Apache Arrow's test data

The `.arrow` and `.arrows` files here (every file except `LICENSE-arrow-testing.txt` and this README) are copies of files in
<https://github.com/apache/arrow-testing> (`data/arrow-ipc-stream/integration/`, commit 5a26d35785ff8761e56d79eebff971f6f737e18c),
which the Apache Arrow project uses to check that its implementations read each other's files. They are licensed under the
Apache License 2.0 (`LICENSE-arrow-testing.txt`, the repository's own copy). They are not changed.

| fixture | origin (under `data/arrow-ipc-stream/integration/`) | what it holds |
|---|---|---|
| `decimal_0_14_1.arrow` | `0.14.1/generated_decimal.arrow_file` | decimals written by Arrow 0.14.1 |
| `shared_dict.arrow`, `shared_dict.arrows` | `4.0.0-shareddict/generated_shared_dict.{arrow_file,stream}` | one dictionary used by several columns |
| `lz4.arrow`, `zstd.arrow` | `2.0.0-compression/generated_{lz4,zstd}.arrow_file` | LZ4-frame and Zstandard compressed bodies |
| `bigendian_dictionary.arrow`, `bigendian_nested.arrows` | `1.0.0-bigendian/generated_{dictionary.arrow_file,nested.stream}` | files laid out big-endian: dictionaries (with null entries) and nested types |
| `union_v4.arrow` | `0.17.1/generated_union.arrow_file` | sparse and dense unions of metadata version 4 (a union has a validity bitmap there) |
| `primitive_no_batches.arrow` | `1.0.0-littleendian/generated_primitive_no_batches.arrow_file` | every primitive type, no record batch |
| `run_end_encoded.arrow` | `cpp-21.0.0/generated_run_end_encoded.arrow_file` | run-end-encoded columns |
| `duplicate_fieldnames.arrow` | `cpp-21.0.0/generated_duplicate_fieldnames.arrow_file` | two columns called `ints`, and a struct with two fields called `` |

`tests_arrow.gu` reads each and compares with what pyarrow reads from the same file (`expected_arrow.py`, `real_cases`).
