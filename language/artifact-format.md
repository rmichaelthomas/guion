# Guion artifact format

This document specifies the canonical artifact encoding currently emitted by the Guion compiler and accepted by the native model reader. The current format is **103**. Multi-byte integers are unsigned little-endian unless a value is explicitly described as signed or textual. Strings are UTF-8 prefixed by a `u32` byte length; counts use a `u32` and are bounded to 1,000,000. A complete artifact is at most 64 MiB. Recursive values and types are limited to 64 nested levels. Readers reject truncation, overflow, unknown tags, invalid indexes, trailing bytes, and version-incompatible instructions.

## Top-level layout

Fields occur in this order, without padding:

| Field | Encoding | Meaning |
|---|---|---|
| Magic | 4 bytes `VRTA` | Identifies a Guion artifact. |
| Format version | `u32` | Reader accepts versions 14 through 103. The current writer emits 103. |
| Source name | string | Entry source identity; relative names are portable. |
| Entry function | string | Name of the entry function, normally `main`. |
| Sources | count, then strings | Source graph in stable compiler order. A span's `source_id` indexes this table. |
| Records | count, then record entries | Each entry is name, field count, then each field's name and encoded type. |
| External declarations | count, then external entries | Each entry is, from format 95, a kind byte (0 Python, 1 host), then symbol name, module, callable, parameter count, each parameter name and type, then result type. Formats 94 and earlier have no kind byte and every entry is Python. For a host external `module` holds the namespace and `callable` the function, so the target `namespace:function` is `module` and `callable` joined by `:`. |
| Functions | count, then function entries | Each entry is name, parameter count and types, result type, local count, instruction count, then instructions. |
| Build metadata | versioned optional entry | Present in formats 15 and later. Its byte layout is below. |

Every record, external, function, field, parameter, and instruction index is zero-based. Call operands refer to the function table; external-call operands refer to the external table; record and field operands refer to the record table and that record's field table. Branch destinations refer to executable instruction indexes after labels are resolved. Labels themselves are compile-time IR and are not serialized.

## Spans

Each instruction starts with a 36-byte source span: `source_id:u32`, then `start:u64`, `end:u64`, `line:u64`, and `column:u64`. Offsets are UTF-8 byte offsets into the source selected by `source_id`; line and column are one-based. The encoder supplies the instruction position as a column only when an IR instruction has no explicit span. All integer conversions are checked before emission.

## Types

Types are a one-byte tag followed by the indicated payload. Nested types use the same encoding recursively.

| Tag | Type | Payload |
|---:|---|---|
| 0 | `Int` | — |
| 1 | `Bool` | — |
| 2 | `Text` | — |
| 3 | `Unit` | — |
| 4 | `List[T]` | encoded `T` |
| 5 | `Result[Ok, Err]` | encoded `Ok`, then encoded `Err` |
| 6 | `TaskError` | — |
| 7 | `Json` | — |
| 8 | `JsonError` | — |
| 9 | `FileError` | — |
| 10 | `Option[T]` | encoded `T` |
| 11 | `Map[Text, T]` | encoded value type `T`; map keys are always `Text` |
| 12 | `Float64` | — |
| 13 | record type | string record name |
| 14 | `Bytes` | — |
| 15 | `HttpError` | — |
| 17 | opaque native resource | UTF-8 resource kind string; runtime-only handles cannot appear as constants |
| 18 | `Array` | element code (`u8`; format 62): 0 `i8`, 1 `i16`, 2 `i32`, 3 `i64`, 4 `u8`, 5 `u16`, 6 `u32`, 7 `u64`, 8 `f32`, 9 `f64`, 10 `bool`. Arrays are runtime values only and cannot appear as constants |
| 19 | function type | parameter count (`u32`, at most 255), each parameter type, then the result type (format 66). A function type names a function signature; function values are runtime values only and cannot appear as constants |
| 20 | `Map[Int, T]` | encoded value type `T` (format 75). Stored and run exactly as `Map[Text, T]`: each key is the canonical decimal text of the `Int` (`-3`, `0`, `10`), which the compiler produces with `int_to_text` at every access. The verifier checks the erased form, so tag 20 and tag 11 types are interchangeable at run time; the tag exists so the compiler can tell the two key types apart |
| 21 | `Channel[T]` | encoded element type `T` (format 76). A channel is a handle to a bounded queue shared by the tasks of a `together:` block; it can be a parameter type but never a result type, and never a constant. |

## Constant values

The `Const` instruction (tag 0) embeds one value. Values are recursively encoded with the following tags:

| Tag | Value | Payload |
|---:|---|---|
| 0 | `Int` | canonical base-10 integer in a string; arbitrary precision |
| 1 | `Bool` | one byte, exactly 0 or 1 |
| 2 | `Text` | UTF-8 string |
| 3 | `Unit` | — |
| 4 | list | count, then values |
| 5 | successful `Result` | value |
| 6 | failed `Result` | value |
| 7 | `TaskError` | decimal index string, code string, message string, trace count and spans |
| 8 | `Json` | canonical JSON text |
| 9 | `JsonError` | code string, message string, line count, column count |
| 10 | `FileError` | code string, message string, trace count and spans |
| 11 | `Option.None` | — |
| 12 | `Option.Some` | value |
| 13 | map | count, then each text key and value; duplicate keys are invalid |
| 14 | finite `Float64` | IEEE-754 binary64 bits as `u64`; NaN and infinities are invalid |
| 15 | record value | record name string, field count, then field values in declaration order |
| 16 | `Bytes` | `u32` byte length, then raw bytes |
| 17 | `HttpError` | code string, message string, trace count and spans |

## Instructions

Every instruction is its span followed by a one-byte opcode tag and the listed operands. Counts and indexes are `u32`; strings are length-prefixed UTF-8. An em dash means no operands.

| Tag | Instruction | Operands |
|---:|---|---|
| 0 | `Const` | encoded value |
| 1 | `Load` | local index |
| 2 | `Store` | local index |
| 3 | `Pop` | — |
| 4 | `Add` | — |
| 5 | `Subtract` | — |
| 6 | `Multiply` | — |
| 7 | `Negate` | — |
| 8 | `Not` | — |
| 9 | `Equal` | — |
| 10 | `NotEqual` | — |
| 11 | `Less` | — |
| 12 | `LessEqual` | — |
| 13 | `Greater` | — |
| 14 | `GreaterEqual` | — |
| 15 | `Jump` | executable instruction index |
| 16 | `JumpIfFalse` | executable instruction index |
| 17 | `Call` | function index, argument count |
| 18 | `Print` | — |
| 19 | `Return` | — |
| 20 | `Length` | — |
| 21 | `Index` | — |
| 22 | `MakeList` | item count |
| 23 | `ParallelMap` | worker function index |
| 24 | `ReadText` | — |
| 25 | `WriteText` | — |
| 26 | `Args` | — |
| 27 | `Assert` | — |
| 28 | `IsOk` | — |
| 29 | `Unwrap` | — |
| 30 | `GetError` | — |
| 31 | `TaskIndex` | — |
| 32 | `TaskCode` | — |
| 33 | `TaskMessage` | — |
| 34 | `PythonCall` | external index, argument count |
| 35 | `JsonParse` | — |
| 36 | `JsonStringify` | — |
| 37 | `JsonGet` | — |
| 38 | `JsonIndex` | — |
| 39 | `JsonHas` | — |
| 40 | `JsonLength` | — |
| 41 | `JsonAsText` | — |
| 42 | `JsonAsInt` | — |
| 43 | `JsonAsBool` | — |
| 44 | `JsonIsNull` | — |
| 45 | `JsonErrorMessage` | — |
| 46 | `JsonErrorLine` | — |
| 47 | `JsonErrorColumn` | — |
| 48 | `JsonErrorCode` | — |
| 49 | `FileErrorCode` | — |
| 50 | `FileErrorMessage` | — |
| 51 | `MakeOk` | — |
| 52 | `MakeErr` | — |
| 53 | `TryResult` | — |
| 54 | `FileErrorLine` | — |
| 55 | `FileErrorColumn` | — |
| 56 | `MakeNone` | — |
| 57 | `MakeSome` | — |
| 58 | `IsSome` | — |
| 59 | `MakeMap` | pair count; stack carries each key/value pair |
| 60 | `MapKeys` | — |
| 61 | `MapSet` | — |
| 62 | `MapHas` | — |
| 63 | `Divide` | — |
| 64 | `JsonAsFloat` | — |
| 65 | `IntegerDivide` | — |
| 66 | `FloorDivide` | — |
| 67 | `Remainder` | — |
| 68 | `MakeRecord` | record index, field count |
| 69 | `GetField` | record index, field index |
| 70 | `ReadBytes` | — |
| 71 | `WriteBytes` | — |
| 72 | `PythonCallKw` | external index, positional count, keyword count, keyword-name strings |
| 73 | `HttpGet` | — |
| 74 | `HttpErrorCode` | — |
| 75 | `HttpErrorMessage` | — |
| 76 | `JsonNull` | — |
| 77 | `JsonBool` | — |
| 78 | `JsonInt` | — |
| 79 | `JsonFloat` | — |
| 80 | `JsonText` | — |
| 81 | `JsonArray` | — |
| 82 | `JsonObject` | — |
| 83 | `JsonPush` | — |
| 84 | `JsonSet` | — |
| 85 | `WriteTextAtomic` | — |
| 86 | `ArgsFrom` | — |
| 87 | `HttpRequest` | — |
| 88 | `Environment` | — |
| 89 | `MakeTypedList` | encoded item type |
| 90 | `MakeTypedMap` | encoded map value type |
| 91 | `ListPush` | — |
| 92 | `ListSet` | — |
| 93 | `FloatSqrt` | — |
| 94 | `ListSetLocal` | local index |
| 95 | `HttpRequestWithTimeout` | — |
| 96 | `PrintErr` | — |
| 97 | `JsonIntColumn` | — |
| 98 | `JsonTextCategories` | — |
| 99 | `JsonAsIntList` | — |
| 100 | `JsonProjectColumns` | — |
| 101 | `JsonTextCategoriesValues` | — |
| 102 | `TextChars` | — |
| 103 | `ListPushLocal` | local index |
| 104 | `JsonPushLocal` | local index |
| 105 | `BytesFromInts` | — |
| 106 | `BytesFromText` | — |
| 107 | `BytesJoin` | — |
| 108 | `Float64Bits` | — |
| 109 | `FileOpenLines` | — |
| 110 | `FileNextLine` | — |
| 111 | `FileClose` | — |
| 112 | `CsvOpen` | — |
| 113 | `CsvNext` | — |
| 114 | `CsvEncode` | — |
| 115 | `JsonTryGet` | — |
| 116 | `JsonTryIndex` | — |
| 117 | `JsonTryText` | — |
| 118 | `JsonTryInt` | — |
| 119 | `JsonTryBool` | — |
| 120 | `JsonTryFloat` | — |
| 121 | `TimeParseDate` | — |
| 122 | `TimeParseTimestamp` | — |
| 123 | `TimeFormatUtc` | — |
| 124 | `SemVerParse` | — |
| 125 | `SemVerCompare` | — |
| 126 | `CliParse` | — |
| 127 | `FsWalk` | — |
| 128 | `ListGetOption` | — |
| 129 | `MapGetOption` | — |
| 130 | `TextParseInt` | — |
| 131 | `TextParseFloat` | — |
| 132 | `SortBy` | comparator function index |
| 133 | `TextCaseFold` | — |
| 134 | `TextCollapseWhitespace` | — |
| 135 | `TextNormalize` | — |
| 136 | `CryptoHmacSha256` | — |
| 137 | `CryptoVerifyHmacSha256` | — |
| 138 | `SqliteOpen` | — |
| 139 | `SqliteBegin` | — |
| 140 | `SqliteExecute` | — |
| 141 | `SqliteQuery` | — |
| 142 | `SqliteCommit` | — |
| 143 | `SqliteRollback` | — |
| 144 | `SqliteClose` | — |
| 145 | `TomlParse` | — |
| 146 | `TomlHas` | — |
| 147 | `TomlGetText` | — |
| 148 | `TomlGetInt` | — |
| 149 | `TomlGetBool` | — |
| 150 | `TomlPutText` | — |
| 151 | `TomlPutInt` | — |
| 152 | `TomlPutBool` | — |
| 153 | `TomlRender` | — |
| 154 | `CalendarParse` | — |
| 155 | `HttpRequestBytes` | — |
| 156 | `UnixTimeMs` | — |
| 157 | `TimeTodayLocal` | — |
| 158 | `TimeResolveLocal` (format 40); `SortByIntKey` (format 41 and later) | none; key function index |
| 159 | `TimeZoneDataVersion` (format 40); `MergeSortedByIntKey` (format 41 and later) | none; key function index |
| 160 | `JsonSetLocal` | local index |
| 161 | `TimeResolveLocal` in format 42 | — |
| 162 | `TimeZoneDataVersion` in format 42 | — |
| 163 | `TextJoin` | — |
| 164 | `JsonStringifyPairs` | — |
| 165 | `HttpResponseText` | — |
| 166 | `TextSlice` | — |
| 167 | `HttpResponseJson` | — |
| 168 | `TimeFormatUtcDate` | — |
| 169 | `MapRecordGet` | record index, field index, nested flag (`u8`: 0 for a direct map, 1 for a map of maps) |
| 170 | `MapRecordSet` | record index, field index, nested flag (`u8`: 0 for a direct map, 1 for a map of maps) |
| 171 | `JsonTryGetText` | — (format 50: pops key and Json, pushes `Result[Text, JsonError]`; same errors as `JsonTryGet` followed by `JsonTryText`) |
| 172 | `JsonTryGetInt` | — (format 50: pops key and Json, pushes `Result[Int, JsonError]`; same errors as `JsonTryGet` followed by `JsonTryInt`) |
| 173 | `TextFind` | — (format 51: pops start, needle and text, pushes the scalar index of the first match at or after start, or -1) |
| 174 | `TextSplit` | — (format 51: pops delimiter and text, pushes `List[Text]`) |
| 175 | `TextReplace` | — (format 51: pops replacement, needle and text, pushes `Text`) |
| 176 | `TextTrim` | — (format 51: pops text, pushes `Text`) |
| 177 | `Math` | function code (`u8`; format 52): 0 `sin`, 1 `cos`, 2 `tan`, 3 `asin`, 4 `acos`, 5 `atan`, 6 `sinh`, 7 `cosh`, 8 `tanh`, 9 `exp`, 10 `ln`, 11 `log10`, 12 `log2`, 13 `floor`, 14 `ceil`, 15 `round`, 16 `abs`, 17 `pow`, 18 `atan2`, 19 `hypot`. Pops one `Float64` (two for codes 17 to 19; the first operand pushed is the first argument) and pushes `Float64`. Domain errors raise `R_MATH_DOMAIN`, a zero base with a negative exponent raises `R_DIV_ZERO`, and a non-finite result raises `R_FLOAT_NONFINITE` |
| 178 | `IntToFloat` | — (format 52: pops `Int`, pushes the nearest `Float64`; a value too large raises `R_FLOAT_NONFINITE`) |
| 179 | `FloatToInt` | — (format 52: pops `Float64`, pushes the `Int` truncated toward zero) |
| 180 | `NumberToText` | — (format 52: pops `Int` or `Float64`, pushes the same text `print` shows) |
| 181 | `RandomMix` | — (format 52: pops an `Int`, pushes the SplitMix64 output function applied to its low 64 bits as a non-negative `Int`) |
| 182 | `Codec` | function code (`u8`; format 53): 0 `native_base64_encode`, 1 `native_base64url_encode`, 2 `native_base64_decode`, 3 `native_base64url_decode`, 4 `native_hex_encode`, 5 `native_hex_decode`, 6 `bytes_to_ints`, 7 `bytes_slice`, 8 `text_from_bytes`, 9 `text_from_bytes_lossy`, 10 `native_percent_encode`, 11 `native_percent_decode`. Operand and result types: encoders take `Bytes` and push `Text`; decoders take `Text` and push `Option[Bytes]`; `bytes_to_ints` pops `Bytes`, pushes `List[Int]`; `bytes_slice` pops end, start and `Bytes`, pushes `Bytes` and raises `R_INDEX_BOUNDS` outside `0 <= start <= end <= len`; `text_from_bytes` pushes `Option[Text]` (`None` unless the bytes are valid UTF-8); `text_from_bytes_lossy` pushes `Text` with U+FFFD for invalid sequences; percent encoding pushes `Text` and percent decoding `Option[Text]` | Format 59 adds codes 12 `sha1` (`Bytes` to `Bytes`, 20 bytes; for the WebSocket handshake and legacy interchange) and 13 `bytes_xor` (`Bytes` data, `Bytes` non-empty repeating key, in that push order; `R_INDEX_BOUNDS` on an empty key; format 67 adds code 14 `sha256`, `Bytes` to `Bytes`, 32 bytes; format 83 adds codes 15 `int_and`, 16 `int_or`, 17 `int_xor`, 18 `int_shift_left` and 19 `int_shift_right`, each popping the right then the left `Int` and pushing an `Int`; format 89 adds code 20 `bytes_at`, popping an `Int` index then `Bytes` and pushing the byte as an `Int` 0 to 255, `R_INDEX_BOUNDS` past the end and `R_INDEX_INVALID` below 0)
| 183 | `Fs` | function code (`u8`; format 54): 0 `exists`, 1 `kind`, 2 `size`, 3 `modified_ms`, 4 `list_dir`, 5 `make_dir`, 6 `remove`, 7 `remove_all`, 8 `rename`, 9 `copy`, 10 `temp_dir`, 11 `temp_file`. Pops one `Text` path (two for `rename` and `copy`: source then destination) and pushes `Result[T, FileError]`: `Bool`, `Text`, `Int`, `Int`, `List[Text]`, `Unit`, `Unit`, `Unit`, `Unit`, `Int` (bytes copied), `Text`, `Text`. Codes 0 to 4 need the file-read grant and 5 to 11 the file-write grant; format 67 adds code 12 `sha256` (`Result[Bytes, FileError]`, the 32-byte SHA-256 digest of the file streamed in fixed-size blocks, file-read grant); format 71 adds codes 13 `gzip_compress_file` and 14 `gzip_decompress_file` (two `Text` paths, source then destination; `Result[Int, FileError]`: the compressed size, or the decompressed size, in bytes; both stream through fixed 64 KiB buffers, need the file-read and file-write grants, and write the destination through a sibling temporary file renamed on success), 15 `tar_write` (directory then archive path, `Result[Int, FileError]`: entries written) and 16 `tar_read` (archive path then destination directory, `Result[Int, FileError]`: entries extracted) with the file-read and file-write grants, and 17 `tar_list` (one `Text` path, `Result[List[Text], FileError]`, file-read grant). Format 73 adds codes 18 `read_range` (three `Text` operands pushed in order, path then start then length, both decimal non-negative integers; `Result[Bytes, FileError]`: at most `length` bytes of the file from byte `start`, shorter at the end of the file, never more than 16 MiB per call, memory held only for the bytes returned; file-read grant; the file must be a regular file) and 19 `confined_path` (root then relative path, both `Text`; `Result[Text, FileError]`: `root/relative` when both resolve, through symbolic links, to a place under the granted roots and the target stays inside the root, otherwise `R_HOST_DENIED`; file-read grant) and, from format 90, 20 `set_mode` (path then mode, both `Text`, the mode being the decimal text of an `Int`; `Result[Unit, FileError]`: sets the permission bits of the file or directory the path resolves to, following symbolic links as `chmod` does; the mode is 0 to 4095 (`0o7777`), anything else is `R_FILE_MODE_INVALID`; file-write grant) and 21 `mode` (one `Text` path; `Result[Int, FileError]`: the permission bits as an `Int`, setuid, setgid and sticky included; file-read grant); both are `R_FILE_UNSUPPORTED` where the host has no permission bits; and, from format 91, 22 `disk_usage` (one `Text` path; `Result[Int, FileError]`: the bytes the named entry occupies on disk, `st_blocks * 512`, a directory adding every entry beneath it; never follows symbolic links, skips entries on a different device from the path, counts each `(st_dev, st_ino)` once per call; a missing path is `R_FILE_NOT_FOUND`, an unreadable directory beneath is `R_FILE_PERMISSION` naming the relative path, a child that disappears during the walk is skipped; resolved as the named entry, searching every read root, and a symbolic link in a leading component is `R_HOST_DENIED`; file-read grant), 23 `free_space` (one `Text` path; `Result[Int, FileError]`: `statvfs` `f_bavail * f_frsize` of the volume holding the path, following links, confined to the file root, `.` being the root; file-read grant) and 24 `is_link` (one `Text` path; `Result[Bool, FileError]`: `Ok(true)` for a symbolic link, dangling or not, never followed, `Ok(false)` for anything else and for a missing path; same resolution as code 22; file-read grant); `disk_usage` and `free_space` are `R_FILE_UNSUPPORTED` on a non-unix host, while `is_link` works on every native host; format 91 also adds 25 `make_link` (two `Text` operands, the target pushed first and then the link; `Result[Unit, FileError]`: creates a symbolic link at the link path holding the target text exactly as given, never resolving or checking it; the link path is resolved as a new entry whose parent is confined to the write root, and an existing entry there is `R_FILE_EXISTS`; `R_FILE_UNSUPPORTED` on a non-unix host; file-write grant). Codes 13 to 16 count as write functions; the `FileError` code of a refused archive is `E_TAR_UNSAFE_PATH`, `E_TAR_CORRUPT`, `E_TAR_UNSUPPORTED_ENTRY`, `E_TAR_LIMIT`, or one of `E_COMPRESS_LIMIT`, `E_COMPRESS_TRUNCATED`, `E_COMPRESS_CORRUPT`, `E_COMPRESS_TRAILING_DATA`; paths are confined to the granted roots exactly as for `read_text` |
| 184 | `Regex` | function code (`u8`; format 55): 0 `is_match`, 1 `find`, 2 `find_all`, 3 `replace`, 4 `replace_first`, 5 `split`, 6 `escape`. Pops `Text` operands (pattern then subject, plus a replacement for codes 3 and 4; one operand for `escape`) and pushes `Result[T, Text]` where the error is the pattern's compile message: `Bool`, `Option[List[Text]]` (group 0 is the whole match, unmatched groups are empty), `List[Text]`, `Text`, `Text`, `List[Text]`. `escape` pushes `Text` directly. Pure: no host grant |
| 185 | `Process` | function code (`u8`; format 56): 0 `run`, 1 `pid`, 2 `signal_poll`, 3 `core_count` (format 76; pushes the `Int` number of processor cores the program may use, no grant), 4 `start` (format 76: pops a `List[Text]` of arguments and a `Text` command, starts the granted command in its own process group without waiting and pushes `Result[Int, List[Text]]`: a handle, or `[code, message]` with the codes `run` has), 5 `line` (pops a handle and pushes the next line of its output as `Option[Text]`, `None` once the output ends), 6 `write` (pops `Text` and a handle and writes to its input; `Result[Unit, List[Text]]`), 7 `close_input` (pops a handle; `Result[Unit, List[Text]]`), 8 `wait` (pops a handle and waits for exit; the `Result[List[Text], List[Text]]` `run` gives, with the output not yet read), 9 `stop_requested` (format 90; pushes a `Bool`: whether `INT`, `TERM` or `HUP` has arrived in a program that polls for signals, sticky, without reading the pending signal; no grant). Every command started this way is stopped, with its whole process group, when the `together:` block that started it ends, when the program ends, or when `guion` is sent `INT`, `TERM` or `HUP` `run` pops `Text` command, `List[Text]` arguments and `Text` standard input (pushed in that order) and pushes `Result[List[Text], List[Text]]`: on success `[exit_code, stdout, stderr]` as text, on failure `[code, message]`; it needs the command grant, and the error codes are `E_PROCESS_DENIED`, `E_PROCESS_ARGUMENT`, `E_PROCESS_SPAWN`, `E_PROCESS_TIMEOUT`, `E_PROCESS_OUTPUT_LIMIT` and `E_PROCESS_WAIT`. `pid` pushes the `Int` process id. `signal_poll` pushes `Text`: `"INT"`, `"TERM"`, `"HUP"` or `""`, and clears the pending signal |
| 186 | `Net` | function code (`u8`; format 57): 0 `tcp_connect(host, port, timeout_ms)`, 1 `tcp_listen(host, port)`, 2 `tcp_accept(handle, timeout_ms)`, 3 `local_port(handle)`, 4 `send(handle, bytes)`, 5 `recv(handle, max, timeout_ms)`, 6 `close(handle)`, 7 `udp_bind(host, port)`, 8 `udp_send_to(handle, host, port, bytes)`, 9 `udp_recv_from(handle, max, timeout_ms)`, and, from format 90, 10 `peer_address(handle)`. Operands are pushed in that order. Pushes `Result[T, List[Text]]` where a failure is `[code, message]` and `T` is `Int` (a handle, port or byte count), `Bytes`, `Unit`, `Text` (format 90: a peer address) or `List[Bytes]` (`[datagram, sender "host:port"]`). Connecting and datagram sends need a matching `connect` grant, binding a matching `bind` grant |
| 187 | `Tls` | function code (`u8`; format 58): 0 `connect(host, port, timeout_ms, extra_ca_pem)`, 1 `accept(listener, timeout_ms, certificate_chain_pem, private_key_pem)`; format 61 adds 2 `connect_identity(host, port, timeout_ms, extra_ca_pem, certificate_chain_pem, private_key_pem)` (the client presents a certificate) and 3 `accept_verified(listener, timeout_ms, certificate_chain_pem, private_key_pem, client_ca_pem)` (the server requires a client certificate issued by `client_ca_pem`), and a reader rejects codes 2 and 3 in older formats. Pops four (codes 0 and 1), six (code 2) or five (code 3) operands and pushes `Result[Int, List[Text]]`: a socket handle usable with the `Net` send, receive, port and close functions, or `[code, message]`. Connecting needs the same `connect` grant as TCP |
| 188 | `RandomSeed` | — (format 61: pops an `Int`, pushes its low 64 bits read as a signed 64-bit `Int`; this is the generator state for the seed) |
| 189 | `RandomAdvance` | — (format 61: pops a state `Int`, pushes its low 64 bits plus the SplitMix64 increment `0x9E3779B97F4A7C15`, wrapping, read as signed) |
| 190 | `RandomBits` | — (format 61: pops a state `Int`, pushes the SplitMix64 output function of its low 64 bits read as signed) |
| 191 | `RandomUnitFloat` | — (format 61: pops a state `Int`, pushes the top 53 bits of the SplitMix64 output divided by 2^53, a `Float64` in `[0, 1)`) |
| 192 | `RandomBelow` | — (format 61: pops a state `Int` and a range size `Int`, pushes the SplitMix64 output reduced modulo the size, or `-1` when the output falls in the rejected tail at or above `2^64 - (2^64 mod size)`; a size outside `1..=2^64` raises `R_RANDOM_RANGE`) |
| 193 | `Array` | function code (`u8`) then element code (`u8`; format 62). Function codes are positions in `ArrayFunction::ALL` in `crates/model/src/array.rs`, and the operand and result types for each function and element type are `ArrayFunction::signature`. For constructors and `Convert` the element code is the result's element type; otherwise it is the element type of the first array operand. A reader rejects tag 193 below format 62 |
| 195 | `CsvReadColumns` | — (format 64: pops a `Map[Text, Text]` of fixed column kinds and a `Text` path, pushes `Result[List[Record[CsvColumn]], FileError]`; a reader rejects tag 195 below format 64) |
| 196 | `SortNatural` | — (format 65: pops a `List[T]` for `T` in `Text`, `Int` or `Float64` and pushes it stably sorted in natural order: `Text` by Unicode scalar value, `Int` numerically, `Float64` with `-0.0` before `0.0`; a reader rejects tag 196 below format 65) |
| 197 | `SortByKey` | key function index (format 65: pops a `List[T]` and pushes it stably sorted by the key `K` of each item, `K` in `Text`, `Int` or `Float64`, compared as `SortNatural` compares; the key function takes one `T` and returns `K`, is pure, and runs once per item in input order; a reader rejects tag 197 below format 65) |
| 198 | `MakeFn` | function index (format 66: pushes the function value for the function at that index; the value is that index and names a function of this artifact only; a reader rejects tag 198 below format 66) |
| 199 | `CallFn` | argument count (format 66: pops a function value and then that many arguments, pushing the call's result; the call uses the ordinary call frame, so the call-depth and instruction limits apply as for `Call`; an index that names no function, or a function with a different parameter count, is the runtime error `R_FN_INVALID`; a reader rejects tag 199 below format 66) |
| 200 | `HigherOrder` | kind (`u8`; format 66). Kinds are positions in `HigherOrderKind::ALL` in `crates/model/src/lib.rs`: 0 `SortBy`, 1 `SortByKey`, 2 `SortByIntKey`, 3 `MergeSortedByIntKey`, 4 `ParallelMap`, 5 `MapList`, 6 `FilterList`, 7 `FoldList`, 8 `AnyList`, 9 `AllList`, 10 `TryMapList` (format 74: pops the function and a `List[T]`, calls the function once per item and pushes a `List[Result[U, TaskError]]`; a fault in one call is that item's `Err`, `R_CANCELLED` still stops the whole call), 11 `TryParallelMap` (format 76: pops a `Workers` record (`at_once`, `each_ms`, `all_ms`, all `Int`), the function and a `List[T]`, runs the function on each item with at most `at_once` workers and pushes a `List[Result[U, TaskError]]`; a fault in one item is that item's `Err` and siblings carry on; an item that runs past `each_ms`, or is running or unstarted when `all_ms` passes, is `Err` with `task_code` `R_DEADLINE`; 0 means no limit), 12 `StartTask` (format 76: pops the function and one argument, starts the function on that argument in the innermost `together:` block and pushes a task handle; the task's type `Task[T]` exists only while checking and is never written into an artifact). The function value is popped first, from the top of the stack, then the other operands in the order of the source arguments: the sorts take a list and the function; `ParallelMap` takes a list, the function and the worker limit; `FoldList` takes a list, the initial value and the function. The first four kinds and `ParallelMap` behave as the operations that carry a function index (`SortBy`, `SortByKey`, `SortByIntKey`, `MergeSortedByIntKey`, `ParallelMap`); `MapList`, `FilterList`, `AnyList` and `AllList` call the function once per item in order (`AnyList` and `AllList` stop at the first deciding answer), and `FoldList` threads an accumulator. A reader rejects tag 200 below format 66 |
| 201 | `RandomBytes` | — (format 68: pops an `Int` byte count and pushes `Result[Bytes, StdError]` drawn from the host's entropy source, the operating system's cryptographic generator unless an embedding pinned another; a count of 0 gives empty `Bytes`, a negative count or one above 1,048,576 is `Err` with code `E_RANDOM_COUNT`, and a failing source is `Err` with code `E_ENTROPY_UNAVAILABLE`; needs no grant; a reader rejects tag 201 below format 68) |
| 202 | `SqliteBeginRead` | — (format 69: pops a `Db` and pushes `Result[Transaction, StdError]` for a transaction opened with `BEGIN DEFERRED`; a statement that writes inside it is `Err` with code `E_SQLITE_READ_ONLY`; a reader rejects tag 202 below format 69) |
| 203 | `LogAppend` | — (format 70: pops a `Text` line and then a `Text` path and pushes `Result[Unit, FileError]`; it appends the line, verbatim, to the file at the path, creating it if missing, and needs the file-write grant and root confinement of `WriteText`, whose errors it returns; an empty line only creates the file) |
| 204 | `LogDefaultLevel` | — (format 70: pushes the `Text` default log level, the `[log] level` of the manifest, or `info` when it sets none) |
| 205 | `GzipCompress` | — (format 71: pops a `Bytes` and pushes the `Bytes` of a gzip stream (RFC 1952, one member, default level); needs no grant; a reader rejects tag 205 below format 71) |
| 206 | `GzipDecompress` | — (format 71: pops an `Int` output ceiling and then a `Bytes` and pushes `Result[Bytes, StdError]`: all gzip members of the input, concatenated; the ceiling is the smaller of the operand and the host's `decompress_limit_bytes`, and output past it is `Err` with code `E_COMPRESS_LIMIT` having produced no more than the ceiling; a negative operand is `E_COMPRESS_ARGUMENT`; empty or short input is `E_COMPRESS_TRUNCATED`; a bad header, checksum or deflate data is `E_COMPRESS_CORRUPT`; bytes after the last member that do not begin another are `E_COMPRESS_TRAILING_DATA`; needs no grant; a reader rejects tag 206 below format 71) |
| 207 | `ZlibCompress` | — (format 71: as 205 for a zlib stream, RFC 1950) |
| 208 | `ZlibDecompress` | — (format 71: as 206 for one zlib stream; any bytes after the end of the stream are `E_COMPRESS_TRAILING_DATA`) |
| 209 | `YamlParse` | — (format 72: pops a `Text` and pushes `Result[Json, StdError]`: the one YAML document in the text, read as the documented read-only subset (block and flow collections, plain, quoted, literal and folded scalars; plain scalars are text except lowercase `true` and `false`, `null` and `~`, and an integer or decimal that reads back unchanged); anchors, aliases, tags, the merge key, complex keys, directives and multi-document streams are `Err` with code `YAML_UNSUPPORTED`; other failures are `YAML_SYNTAX`, `YAML_DUPLICATE_KEY` and `YAML_LIMIT`, each with the 1-based `line` and `column`; needs no grant; a reader rejects tag 209 below format 72) |
| 210 | `MakeClosure` | function index, then captured-value count (format 74: pops that many values and pushes a function value that calls the function with them before its own arguments) |
| 211 | `TogetherEnter` | — (format 76: begins a `together:` block; tasks started after it belong to it) |
| 212 | `TogetherExit` | — (format 76: ends the innermost block; every task not waited for is stopped and its background work ends) |
| 213 | `TaskWait` | — (format 76: pops a task handle and pushes `Result[T, TaskError]`) |
| 214 | `TaskWaitWithin` | — (format 76: pops milliseconds and a task handle and pushes `Result[T, TaskError]`; a task not done in time is stopped and is `Err` with `R_DEADLINE`) |
| 215 | `ChannelNew` | type (format 76: pops a capacity from 1 to 65,536 and pushes a `Channel[T]` for the operand's `T`; the block that makes it closes it when it ends) |
| 216 | `ChannelSend` | — (format 76: pops a value and a channel and pushes `Result[Unit, TaskError]`; waits while the channel is full; `R_CHANNEL_CLOSED` on a closed channel) |
| 217 | `ChannelReceive` | — (format 76: pops a channel and pushes `Option[T]`; waits for a value; `None` once the channel is closed and empty) |
| 218 | `ChannelClose` | — (format 76: pops a channel, closes it and pushes `Unit`) |
| 219 | `FirstReady` | record (format 76: pops a time limit in milliseconds (negative for none) and a `List[Task[T]]` and pushes `Option[R]`, where the operand is a record `R` with fields `Int` and `Result[T, TaskError]`: the position of the first task that is finished, earliest in the list when several are, and what `TaskWait` gives for it, or `None` when time runs out) |
| 220 | `FirstValue` | record (format 76: as `FirstReady` for a `List[Channel[T]]` with a record of `Int` and `Option[T]`; a channel is ready when it holds a value or is closed, and the value is taken in the same step, as `ChannelReceive` would) |
| 221 | `StdinReadLine` | — (format 77: pushes `Result[Option[Text], StdError]`: the next line of the program's own standard input without its `\n` or `\r\n` as `Some`, `None` at end of input, and a final unterminated line is returned; a line over the host's `stdin_line_limit_bytes` is `Err` with code `E_STDIN_LINE_LIMIT`, one that is not UTF-8 is `E_STDIN_UTF8`, both having consumed the whole line, and a failing read is `E_STDIN_READ`; needs no grant, reported as the effect `process.stdin`; a reader rejects tag 221 below format 77) |
| 222 | `StdinReadAll` | — (format 77: pushes `Result[Bytes, StdError]`: everything left on the program's own standard input as raw bytes, at most the host's `max_file_bytes`, more is `Err` with code `E_STDIN_LIMIT`, a failing read is `E_STDIN_READ`; needs no grant, reported as the effect `process.stdin`; a reader rejects tag 222 below format 77) |
| 223 | `Crypto` | function code (`u8`; format 78): 0 `sha512` (pops `Bytes`, pushes the 64-byte SHA-512 digest as `Bytes`), 1 `sha3_512` (pops `Bytes`, pushes the 64-byte SHA3-512 digest as `Bytes`), and from format 79 2 `rsa_verify` (pops `Bytes` modulus, `Bytes` exponent, `Bytes` message, `Bytes` signature, `Text` scheme; pushes `Result[Bool, StdError]`), 3 `ecdsa_p256_verify` (pops `Bytes` SEC1 key, `Bytes` message, `Bytes` r‖s signature; pushes `Result[Bool, StdError]`) 4 `x509_rsa_public_key` (pops `Bytes` DER certificate; pushes `Result[List[Bytes], StdError]` holding modulus and exponent) and, from format 80, 5 `bls12381_verify_g1` (pops `Bytes` 96-byte compressed G2 public key, `Bytes` message, `Bytes` 48-byte compressed G1 signature, `Bytes` domain separation tag; pushes `Result[Bool, StdError]`) and, from format 81, 6 `tlock_encrypt` (pops `Int` round, `Bytes` 32-byte chain hash, `Bytes` 96-byte compressed G2 network key, `Bytes` plaintext, `Bytes` 48 randomness bytes; pushes `Result[Text, StdError]` holding armored age), 7 `tlock_decrypt` (pops `Text` armored age, `Bytes` 48-byte compressed G1 round signature; pushes `Result[Bytes, StdError]`) and 8 `tlock_round` (pops `Text` armored age; pushes `Result[Int, StdError]`) and, from format 82, 9 `dagcbor_encode` (pops a `Json` value; pushes `Result[Bytes, StdError]` holding its canonical DAG-CBOR encoding) and, from format 84, 10 `tlock_chain_hash` (pops `Text` armored age; pushes `Result[Bytes, StdError]` holding the 32-byte chain hash of the stanza) and 11 `x509_verify_issued_by` (pops `Bytes` issuer certificate DER, then `Bytes` certificate DER; pushes `Result[Bool, StdError]`) and, from format 85, 12 `x509_dns_names` (pops `Bytes` certificate DER; pushes `Result[List[Text], StdError]` holding the SubjectAltName dNSName entries, or the subject common names when the certificate has no SubjectAltName extension) and 13 `x509_validity` (pops `Bytes` certificate DER; pushes `Result[List[Int], StdError]` holding `[notBefore, notAfter]` as Unix seconds) and, from format 86, 14 `ed25519_public_key` (pops `Bytes` 32-byte seed; pushes `Result[Bytes, StdError]` holding the 32-byte public key), 15 `ed25519_sign` (pops `Bytes` message, then `Bytes` 32-byte seed; pushes `Result[Bytes, StdError]` holding the 64-byte signature) and 16 `ed25519_verify` (pops `Bytes` 64-byte signature, `Bytes` message, then `Bytes` 32-byte public key; pushes `Result[Bool, StdError]`) and, from format 87, 17 `tsa_request` (pops `Bytes` nonce, then `Bytes` 64-byte SHA-512 digest; pushes `Result[Bytes, StdError]` holding the DER request), 18 `tsa_response_token` (pops `Bytes` response; pushes `Result[Bytes, StdError]` holding the token), 19 `tsa_verify` (pops `Bytes` issuer certificate, `Bytes` TSA certificate, `Bytes` digest, then `Bytes` token; pushes `Result[Json, StdError]`, JSON `null` or the verified fields) and 20 `tsa_certificates` (pops `Bytes` token; pushes `Result[List[Bytes], StdError]`); pure, needs no grant and reports no effect; a reader rejects tag 223 below format 78, a code below its first format with `E_ARTIFACT_VERSION`, and an unknown code with `E_ARTIFACT_ENCODING` |
| 224 | `Sleep` | — (format 88: pops an `Int` count of milliseconds and pushes `Unit` after blocking the calling thread for at least that long; a count outside 0 to 86400000 is the runtime fault `R_SLEEP_RANGE`; the wait runs in slices of at most 10 ms and ends early, with no result left behind, when the task or run is stopped or a deadline passes, and ends early with `Unit` when a signal the program polls for arrives (each arrival ends one sleep on each thread; the signal stays pending for the next poll); not recorded on a tape, and a replay returns at once; reported as the effect `clock.sleep`, needs no grant; a reader rejects tag 224 below format 88 with `E_ARTIFACT_VERSION`) |
| 225 | `TextLower` | — (format 90: pops `Text` and pushes it lowercased with the Unicode default case mapping, so a capital sigma at the end of a word becomes the final form `ς`; result over the text limit is `R_TEXT_LIMIT`) |
| 226 | `TextUpper` | — (format 90: pops `Text` and pushes it uppercased with the Unicode default case mapping, so `ß` becomes `SS`; result over the text limit is `R_TEXT_LIMIT`) |
| 227 | `JsonKeys` | — (format 90: pops `Json` and pushes `Result[List[Text], JsonError]`: `Ok` with the object's keys in the order `json_stringify` writes them, which is ascending byte order of the UTF-8 key text; any value that is not an object is `Err` with code `R_JSON_TYPE` whose message names the type found) |
| 228 | `JsonStringifyPretty` | — (format 90: pops an `Int` indent, then `Json`, and pushes `Text`; an indent outside 0 to 16 is the runtime fault `R_JSON_INDENT`; every array element and object member is on its own line, indented by the indent in spaces per nesting level, with `": "` between a key and its value, a `,` at the end of every line but the last of a container, `{}` and `[]` on one line when empty and no trailing newline; strings and numbers are written as `json_stringify` writes them and non-ASCII text is written as is) |
| 229 | `IntToTextRadix` | — (format 90: pops an `Int` radix, then an `Int` value, and pushes `Text`: the value's digits in that radix, lowercase, with a leading `-` for a negative value and no prefix; a radix outside 2 to 36 is the runtime fault `R_RADIX_RANGE`; result over the text limit is `R_TEXT_LIMIT`) |
| 230 | `TextParseIntRadix` | — (format 90: pops an `Int` radix, then `Text`, and pushes `Result[Int, FileError]`: `Ok` with the value of the text read in that radix, digits in either case with one optional leading `-` and nothing else; anything else is `Err` with code `E_INT_PARSE`; a radix outside 2 to 36 is the runtime fault `R_RADIX_RANGE` and a value over the integer digit limit `R_INTEGER_LIMIT`) |
| 231 | `TomlGetTextList` | — (format 91: pops a `List[Text]` path, then a `TomlDocument`, and pushes `Result[List[Text], StdError]`: `Ok` with the strings of the array at the path in order (an empty array is an empty list); a missing path, a value that is not an array, or an element that is not a string is `Err` with code `E_TOML_TYPE`, the message naming the path and, for a bad element, its index; needs no grant and reports no effect; a reader rejects tag 231 below format 91 with `E_ARTIFACT_VERSION`) |
| 232 | `TomlKeys` | — (format 91: pops a `List[Text]` path, then a `TomlDocument`, and pushes `Result[List[Text], StdError]`: `Ok` with the keys of the table at the path (the root table for an empty path, an inline table counts) in document order, as written in the file; a missing path or a value that is not a table is `Err` with code `E_TOML_TYPE`; needs no grant and reports no effect; a reader rejects tag 232 below format 91 with `E_ARTIFACT_VERSION`) |
| 233 | `List` | function code (`u8`; format 92): 0 `list_slice` (pops end `Int`, start `Int`, then a list; pushes the half-open range as a new list; a start above the end or an end past the length is `R_INDEX_BOUNDS`, a bound that is negative or not a machine integer `R_INDEX_INVALID`), 1 `list_concat` (pops two lists of one type, pushes them joined; also what `+` on two lists compiles to), 2 `list_reverse`, 3 `list_contains` (pops a value, then a list; pushes `Bool`, comparing as `==` does), 4 `list_index_of` (`Option[Int]`, the first index), 5 `list_count` (`Int`), 6 `list_range` (pops end then start, `List[Int]`), 7 `list_range_step` (pops step, end, start; `List[Int]` as `for i in range(start, end, step)` walks it, a step of 0 is `R_RANGE_STEP`; the item count is checked against `R_COLLECTION_LIMIT` before allocating), 8 `list_sum` (`List[Int]` to the exact `Int`), 9 `list_min` and 10 `list_max` (`List[Int]` or `List[Float64]` to an `Option` of the item, `None` when empty; `Float64` compares as `<` and `>`, the first of equal items winning), 11 `list_argsort` (`List[Int]` of the indices that stably order a list of `Int`, `Float64` or `Text` as `SortNatural` does), 12 `list_take` (pops a `List[Int]` of indices, then a list; pushes the gathered list; an index that is negative or not below the length is `R_LIST_INDEX`), 13 `list_sum` of a `List[Float64]` (`Float64`, added left to right from `0.0`, `R_FLOAT_NONFINITE` if the sum is not finite). Every result is a new list charged to the allocation budget; pure, needs no grant, reports no effect, and runs in the browser VM; a reader rejects tag 233 below format 92 with `E_ARTIFACT_VERSION` |
| 234 | `JsonKeysInOrder` | — (format 93: pops a `Text` and pushes `Result[List[Text], JsonError]`; the text is decoded as `JsonParse` decodes it, with its errors and limits, then the top-level object's keys are listed in the order the text writes them; a value that is not an object is `Err` with code `R_JSON_TYPE`; pure, needs no grant, reports no effect, and runs in the browser VM; a reader rejects tag 234 below format 93 with `E_ARTIFACT_VERSION`) |
| 235 | `FileOpenWriter` | — (format 94: pops a `Text` path and pushes `Result[FileWriter, FileError]`; the path resolves inside the file root as `WriteText`'s does and the file is created or emptied; needs the file-write grant, reports `filesystem.write`, charges a 64 KiB buffer to the allocation budget; a reader rejects tags 235 to 237 below format 94 with `E_ARTIFACT_VERSION`) |
| 236 | `FileWrite` | — (format 94: pops a `Text`, then a `FileWriter`, and pushes `Result[Unit, FileError]`; appends the text through the writer's buffer; text over `max_file_bytes` is the runtime fault `R_FILE_LIMIT`, a closed writer `R_RESOURCE_CLOSED`) |
| 237 | `FileCloseWriter` | — (format 94: pops a `FileWriter` and pushes `Result[Unit, FileError]`; writes out the buffer and closes the file, a failure to write being `Err` with code `R_FILE_WRITE`; the writer is closed either way) |
| 238 | `HostCall` | external index, argument count (format 95: calls the host external at that index with that many positional arguments, which are on the stack in order; pushes the declared result. The external must have kind host and the count must equal its parameter count; the verifier refuses `HostCall` on a Python external and `PythonCall` or `PythonCallKw` on a host external. A reader rejects tag 238 below format 95 with `E_ARTIFACT_VERSION`) |
| 239 | `ZstdCompress` | — (format 96: pops a `Bytes` and pushes the `Bytes` of one zstd frame at level 3; needs no grant; a reader rejects tags 239 to 249 below format 96 with `E_ARTIFACT_VERSION`) |
| 240 | `ZstdDecompress` | — (format 96: pops an `Int` output ceiling, then a `Bytes`, and pushes `Result[Bytes, StdError]`: every zstd frame of the input concatenated, skippable frames skipped; the ceiling is the smaller of the argument and `decompress_limit_bytes`, a negative argument is `E_COMPRESS_ARGUMENT`, output past it `E_COMPRESS_LIMIT`, input that ends early `E_COMPRESS_TRUNCATED`, a bad frame or checksum `E_COMPRESS_CORRUPT`, bytes after the last frame that begin no frame `E_COMPRESS_TRAILING_DATA`) |
| 241 | `SnappyCompress` | — (format 96: pops a `Bytes` and pushes the `Bytes` of one Snappy raw block, the format Parquet's `SNAPPY` codec uses; needs no grant) |
| 242 | `SnappyDecompress` | — (format 96: as 240 for one Snappy raw block; the declared length is checked against the ceiling before anything is allocated; a copy with offset 0 or before the start of the output, or output past the declared length, is `E_COMPRESS_CORRUPT`, output that ends short of it `E_COMPRESS_TRUNCATED`) |
| 243 | `Lz4Compress` | — (format 96: pops a `Bytes` and pushes the `Bytes` of one LZ4 raw block, the format Parquet's `LZ4_RAW` codec uses; needs no grant) |
| 244 | `Lz4Decompress` | — (format 96: as 240 for one LZ4 raw block, which carries no size, so the decoder stops at the ceiling; an offset of 0 or before the start of the output is `E_COMPRESS_CORRUPT`) |
| 245 | `ParquetSchema` | — (format 96: pops a `Text` path and pushes `Result[List[Record[ParquetField]], FileError]`: the columns of a Parquet file's footer; needs the file-read grant and reports `filesystem.read`) |
| 246 | `ParquetRows` | — (format 96: pops a `Text` path and pushes `Result[Int, FileError]`: the row count in the footer; file-read grant) |
| 247 | `ParquetReadColumns` | — (format 96: pops a `List[Text]` of column names, then a `Text` path, and pushes `Result[List[Record[ParquetColumn]], FileError]`: the named columns in the order given, or every column for an empty list; file-read grant; failures are `Err` values with `E_PARQUET_*` codes) |
| 248 | `ParquetReadColumnsBytes` | — (format 96: as 247 for a `Bytes` value in place of the path; needs no grant, since it reads no file, but runs only in the native runtime) |
| 249 | `ParquetWriteColumns` | — (format 96: pops a `Text` path, a `List[Record[ParquetColumn]]` and a `Text` codec name, in that order from the top, and pushes `Result[Int, FileError]`: the file is written through a sibling temporary file and renamed into place, the result is the number of rows; file-write grant, reports `filesystem.write`) |
| 250 | `Zstd` | function code `u8` (format 97: the zstd functions that take a level, a dictionary, workers or a window. Code 0 `CompressLevel` pops an `Int` level, then a `Bytes`; 1 `TrainDictionary` pops an `Int` size, then a `List[Bytes]` of samples; 2 `CompressWithDictionary` pops an `Int` level, a `Bytes` dictionary and a `Bytes`; 3 `DecompressWithDictionary` pops an `Int` ceiling, a `Bytes` dictionary and a `Bytes`; 4 `CompressParallel` pops an `Int` worker count, an `Int` level and a `Bytes`; 5 `CompressLong` pops an `Int` window log, an `Int` level and a `Bytes`; 6 `DecompressWindow` pops an `Int` window log limit, an `Int` ceiling and a `Bytes`. Each pushes `Result[Bytes, StdError]`. A level outside 1 to 19 or a window log outside 10 to 31 is `E_COMPRESS_ARGUMENT`; a worker count above `max_parallelism` is the runtime fault `R_PARALLEL_LIMIT`; the output of code 4 does not depend on the worker count. Pure; the browser VM runs code 4 on one thread to the same bytes. A reader rejects tag 250 below format 97 with `E_ARTIFACT_VERSION`) |
| 251 | `Brotli` | function code `u8` (format 98: Brotli, RFC 7932. Code 0 `Compress` pops a `Bytes` and pushes the `Bytes` of one stream at quality 11 with a 4 MiB window; 1 `Decompress` pops an `Int` ceiling, then a `Bytes`; 2 `CompressLevel` pops an `Int` window log, an `Int` quality and a `Bytes`; 3 `DecompressWindow` pops an `Int` window log limit, an `Int` ceiling and a `Bytes`. Codes 1 to 3 push `Result[Bytes, StdError]`. A quality outside 0 to 11 or a window log outside 10 to 30 is `E_COMPRESS_ARGUMENT`; a stream whose window is above 2^24 bytes is refused by code 1, and code 3 raises the limit up to 30. Pure, so the browser VM runs it to the same bytes. A reader rejects tag 251 below format 98 with `E_ARTIFACT_VERSION`) |
| 252 | `Deflate` | function code `u8` (format 99: deflate levels, raw deflate and the checksums. Code 0 `GzipCompressLevel`, 1 `ZlibCompressLevel` and 2 `Compress` pop an `Int` level (0 to 9 or -1, otherwise `E_COMPRESS_ARGUMENT`), then a `Bytes`, and push `Result[Bytes, StdError]` of a gzip member, a zlib stream or a raw deflate stream; 3 `Decompress` pops an `Int` ceiling, then a `Bytes`, and pushes the `Result[Bytes, StdError]` of one raw deflate stream; 4 `Crc32` and 5 `Adler32` pop a `Bytes` and push the checksum as an `Int` from 0 to 4294967295; 6 `Crc32Update` and 7 `Adler32Update` pop a `Bytes`, then an `Int` checksum so far, and push the continued checksum; 8 `ZlibCompressDict` and 10 `CompressDict` pop an `Int` level, a `Bytes` dictionary, then a `Bytes`, and push the `Result[Bytes, StdError]` of a zlib stream that names the dictionary (the FDICT flag and its Adler-32) or a raw deflate stream made with it; 9 `ZlibDecompressDict` and 11 `DecompressDict` pop an `Int` ceiling, a `Bytes` dictionary, then a `Bytes`, and push the `Result[Bytes, StdError]` of the stream (a dictionary other than the one named is `E_COMPRESS_CORRUPT`). The instruction is pure and the browser VM runs it to the same bytes) |
| 253 | `Archive` | function code `u8` (format 99: in-memory zip archives; the instruction is pure and the browser VM runs it to the same bytes. Code 0 `ZipListBytes` pops a `Text` password, then a `Bytes`, and pushes `Result[List[Text], StdError]` of nine fields per entry; 1 `ZipReadEntryBytes` pops a `Text` password, an `Int` ceiling, a `Text` name and a `Bytes`; 2 `ZipPack` pops an `Int` level, then `List[Int]` modification times, `List[Int]` modes, `List[Bytes]` data and `List[Text]` names, and pushes the archive as `Result[Bytes, StdError]`; 3 `ZipSafePath` pops a `Text` name and pushes the name made relative, or `E_ZIP_PATH`) |
| 254 | `Compress2` | group `u8` (0 bzip2, 1 xz, 2 JSON writer options, 3 complete TOML, 4 complete Unicode), then function code `u8` (format 100: bzip2, xz and LZMA; both are pure and the browser VM runs them to the same bytes). Group 0: code 0 `Bzip2Compress` pops a `Bytes` and pushes `Bytes` (block size 9); 1 `Bzip2Decompress` pops an `Int` ceiling and a `Bytes`; 2 `Bzip2CompressLevel` pops an `Int` level and a `Bytes`; the last two push `Result[Bytes, StdError]`. Group 1: code 0 `XzCompress` pops a `Bytes` and pushes `Bytes` (preset 6, CRC-64); 1 `XzCompressPreset` pops a `Text` check, a `Bool` extreme, an `Int` preset and a `Bytes`; 2 `XzCompressFilters` pops a `Text` check, a `Text` filter chain and a `Bytes`; 3 `XzDecompress` pops an `Int` ceiling and a `Bytes`; 4 `XzDecompressMemlimit` pops an `Int` memory limit, an `Int` ceiling and a `Bytes`; 5 `XzAloneCompress` pops a `Bool` extreme, an `Int` preset and a `Bytes`; 6 `XzAloneCompressFilters` pops a `Text` chain and a `Bytes`; 7 `XzAloneDecompress` pops a memory limit, a ceiling and a `Bytes`; 8 `XzRawCompress` pops a `Text` chain and a `Bytes`; 9 `XzRawDecompress` pops a memory limit, a ceiling, a `Text` chain and a `Bytes`; all but code 0 push `Result[Bytes, StdError]`. Group 2 (format 101, JSON writer options; pure, no grant, no effect, and the browser VM runs them to the same text): code 0 `JsonStringifyWith` pops a `Text` key separator, a `Text` item separator, a `Bool` sort-keys flag (false writes each object's members in the order they were inserted in), a `Bool` ascii-only flag, an `Int` indent, a `Bool` indented flag and a `Json`, and pushes the `Text` (an indent outside 0 to 16 when indented is `R_JSON_INDENT`); 1 `JsonReformat` pops a `Text` key separator, a `Text` item separator, a `Bool` sort-keys flag, a `Bool` ascii-only flag, an `Int` indent, a `Bool` indented flag and a `Text`, and pushes `Result[Text, JsonError]` (the text is decoded as `JsonParse` decodes it, with its errors and limits; sort-keys false keeps each object's members in the order the text writes them); 2 `JsonKeysOrdered` pops a `Json` and pushes `Result[List[Text], JsonError]` (an object's keys in insertion order; `R_JSON_TYPE` for any other kind). A reader rejects group 2 below format 101 with `E_ARTIFACT_VERSION`. Group 3 (format 102, the complete `std:toml`; pure, no grant, and the browser VM runs them to the same results; every operand list below is the document `TomlDocument` first, then the path `List[Text]`): code 0 `TomlParseWith` pops a `Text` version (`1.0` or `1.1`) and a `Text` source and pushes `Result[TomlDocument, StdError]`; 1 `TomlGetJson` pops a `Bool` tagged flag, the path and the document and pushes `Result[Json, StdError]` (an empty path is the whole document); 2 `TomlPutJson` pops a `Bool` inline flag, a `Bool` tagged flag, a `Json`, the path and the document and pushes `Result[Unit, StdError]`; 3 `TomlRemove` pushes `Result[Bool, StdError]`; 4 `TomlFromJson` pops a `Bool` tagged flag and a `Json` and pushes `Result[TomlDocument, StdError]`; 5 `TomlKind` pushes `Result[Text, StdError]`; 6 `TomlGetFloat` pushes `Result[Float64, StdError]`; 7 `TomlGetDatetime` pushes `Result[Text, StdError]`; 8 `TomlPutFloat` pops a `Float64`; 9 `TomlPutDatetime` pops a `Text`, and both push `Result[Unit, StdError]`; 10 `TomlVersion` pops the document and pushes `Text`; 11 `TomlLen` pushes `Result[Int, StdError]`; 12 `TomlGetInstant` pushes `Result[Int, StdError]` (microseconds since the Unix epoch of an offset date-time). A reader rejects group 3 below format 102 with `E_ARTIFACT_VERSION`. Group 4 (format 103, the complete `std:unicode`; pure, no grant, and the browser VM runs them to the same results): code 0 `UnicodeCase` pops a `Text` language, a `Text` mode (`lower`, `upper`, `title`, `fold`, `fold_simple`, `fold_turkic`) and a `Text` and pushes `Text`; 1 `UnicodeIsNormalized` pops a `Text` form and a `Text` and pushes `Result[Bool, StdError]`; 2 `UnicodeSegments` pops a `Text` kind (`grapheme`, `word`, `sentence`, `line`) and a `Text` and pushes `Result[List[Text], StdError]`; 3 `UnicodeWidth` pops a `Text` and pushes `Int`; 4 `UnicodeProperty` pops a `Text` name and an `Int` code point and pushes `Result[Text, StdError]`; 5 `UnicodeFlag` pops a `Text` name and an `Int` code point and pushes `Result[Bool, StdError]`; 6 `UnicodeLookup` pops a `Text` name and pushes `Result[Text, StdError]` (the character with that name or alias); 7 `UnicodeCompare` pops a `Text` locale and two `Text` and pushes `Result[Int, StdError]`; 8 `UnicodeSortKey` pops a `Text` locale and a `Text` and pushes `Result[Bytes, StdError]`; 9 `UnicodeCaselessEq` pops a `Bool` compatibility flag and two `Text` and pushes `Bool`; 10 `UnicodeVersion` pushes `Text`; 11 `UnicodeLocales` pushes `List[Text]`. A reader rejects group 4 below format 103 with `E_ARTIFACT_VERSION`. Tag 255 stays unused. |

Opcode tags are append-only within a format version. Tags 73–132 were added by successive format versions; format-version checks reject artifacts that use an instruction newer than their declared version. Format 36 adds stable generic sorting; the named comparator has signature `(T, T) -> Int` and must have a pure transitive call graph. Format 37 adds Unicode normalization/case mapping, exact-byte HMAC, instance-owned SQLite/TOML resources, and iCalendar parsing. Native resource type tag 17 is valid in format 37; resource handles remain non-serializable values. Format 38 adds byte-preserving HTTP request and response bodies through `http_request_bytes`. Format 39 adds explicit-grant wall-clock access through `unix_time_ms()` and `time_today_local()`.

Format 40 adds pure local-time resolution against Guion's packaged timezone database and reports its pinned data version using tags 158 and 159. Format 41 adds stable `sort_by_int_key` and `merge_sorted_by_int_key`; both compute each named `(T) -> Int` key once and charge native comparisons against the guest instruction budget. The merge operation checks that each input feed is already sorted and preserves source order for equal keys. Format 41 also adds `JsonSetLocal`, an alias-safe copy-on-write optimization for assigning `json_set(local, key, value)` back to the same mutable local. Format 42 combines those operations and assigns local-time resolution tags 161 and 162, preserving the established meanings of tags 158 and 159 in format 41.

Format 43 adds `TextJoin` (tag 163), which joins `List[Text]` using a text delimiter in one native pass. It checks the collection and text-size ceilings, accounts for the output against the guest allocation budget, and preserves older format-42 artifacts.

Format 44 adds `JsonStringifyPairs` (tag 164), which streams a `Map[Text, List[Text]]` into a sorted JSON array of two-field text objects. It preserves map-key and per-list order, escapes field names and values, checks row and output limits before allocating the output, and avoids materializing an intermediate JSON tree.

Format 45 adds `HttpResponseText` (tag 165), which converts the byte-preserving `HttpResponse.body` to checked UTF-8 text and returns `Result[Text, HttpError]`. It observes the configured text-size ceiling, charges the output against the guest allocation budget, reports invalid UTF-8 as `R_HTTP_ENCODING`, and preserves the response status as data, including non-2xx statuses. Format-44 artifacts remain readable and cannot contain this instruction.

Format 46 adds `TextSlice` (tag 166), which returns a half-open range of Unicode scalar values from `Text`. Bounds are non-negative scalar indices, the end is exclusive, and `0 <= start <= end <= len(text)` is required. It checks and charges the copied output against the configured text and allocation ceilings; the complete-range case reuses the input value. Format-45 artifacts remain readable and cannot contain this instruction.

Format 47 adds `HttpResponseJson` (tag 167), which validates the response body's configured text-size ceiling and UTF-8 encoding, then parses JSON directly from the existing response bytes. It preserves the `StdError` codes and messages returned by `std:http.http_response_json`, including duplicate-key diagnostics. The operation retains the existing guest allocation charge for the response-text conversion while avoiding the intermediate `Text` allocation. Format-46 artifacts remain readable and cannot contain this instruction.

Format 51 adds native text search and rewriting. `TextFind` (tag 173) returns the Unicode scalar index of the first occurrence of a needle at or after a scalar start index, or -1 when there is none; an empty needle matches at the start, and a start past the end of the text is `R_INDEX_BOUNDS`. `TextSplit` (tag 174) splits on every non-overlapping occurrence of a delimiter from left to right and returns the whole text as one field for an empty delimiter. `TextReplace` (tag 175) replaces every non-overlapping occurrence from left to right and returns the text unchanged for an empty needle. `TextTrim` (tag 176) removes leading and trailing Unicode `White_Space` scalars. Each operation runs in one pass over the text, checks the collection and text-size ceilings before allocating, and charges its output against the guest allocation budget. Format-50 artifacts remain readable and cannot contain these instructions.

Format 62 adds native arrays: type tag 18 and instruction tag 193. An artifact below format 62 that mentions either is rejected; formats 14 through 61 remain readable.

Format 63 appends array function codes for gathering, grouping and joining (`Take`, `Factorize`, `FirstIndex`, `CountBy`, `SumBy`, `MinBy`, `MaxBy`, `MeanBy`, `JoinIndex`) to instruction tag 193. A reader rejects any of these function codes below format 63; formats 14 through 62 remain readable.

Format 64 adds `CsvReadColumns` (tag 195), which reads a whole CSV file into typed columns in one native operation. An artifact below format 64 that uses it is rejected; formats 14 through 63 remain readable.

Format 65 adds `SortNatural` (tag 196) and `SortByKey` (tag 197): `sort(values)` and `sort_by(values, key)` with a one-parameter key function. Both are stable merge sorts (insertion sort up to 32 items) and charge one instruction of the guest budget per comparison, as `SortByIntKey` does. `Float64` keys use a total order: every NaN after every number and equal to each other, `-0.0` before `0.0`. `Text` keys compare by Unicode scalar value, which is the order of sorted map keys. A named function with two parameters keeps compiling to `SortBy` (format 36), and `sort_by_int_key` and `merge_sorted_by_int_key` keep their format-41 operations. An artifact below format 65 that uses tag 196 or 197 is rejected; formats 14 through 64 remain readable.

Format 66 adds first-class function values: type tag 19 and instruction tags 198 (`MakeFn`), 199 (`CallFn`) and 200 (`HigherOrder`). A function value is an index into the function table of the artifact that made it, captures nothing, and is never written into an artifact as data (a `Const` of a function value is `E_ARTIFACT_VALUE`). An artifact below format 66 that uses a function type or any of the three instructions is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 65 remain readable. The effects of a function value belong to the function that forms it (`MakeFn`), so a tool that follows `Call` edges follows `MakeFn` edges the same way.

Format 67 adds SHA-256: `Codec` function code 14 (`sha256`) and `Fs` function code 12 (`sha256`, the streamed file digest). No new instruction tag is used. An artifact below format 67 that uses either is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 66 remain readable.

Format 68 adds `RandomBytes` (tag 201) for `crypto_random_bytes`, `crypto_random_hex` and `crypto_random_base64url`. An artifact below format 68 that uses it is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 67 remain readable. A program that uses it is not reproducible: its output differs between runs by design.

Format 69 adds `SqliteBeginRead` (tag 202) for `sqlite_begin_read`. An artifact below format 69 that uses it is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 68 remain readable.

Format 70 adds `LogAppend` (tag 203) and `LogDefaultLevel` (tag 204) for `std:log`. An artifact below format 70 that uses either is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 69 remain readable.

Format 71 adds `GzipCompress`, `GzipDecompress`, `ZlibCompress` and `ZlibDecompress` (tags 205 to 208) and `Fs` function codes 13 to 17 (`gzip_compress_file`, `gzip_decompress_file`, `tar_write`, `tar_read`, `tar_list`) for `std:compress` and `std:tar`. An artifact below format 71 that uses any of them is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 70 remain readable.

Format 72 adds `YamlParse` (tag 209) for `std:yaml`. An artifact below format 72 that uses it is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 71 remain readable.

Format 74 adds `MakeClosure(target, count)` (tag 210): it pops `count` values and pushes a function value that calls `target` with them before its own arguments; the target's first `count` parameters are the captured values. `CallFn` and the higher-order list builtins call such a value. An artifact below format 74 that uses it is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 73 remain readable.

Format 75 adds type tag 20, `Map[Int, T]`. It needs no new instruction: `MakeMap`, `MakeTypedMap`, `MapGetOption`, `MapSet`, `MapHas`, `MapKeys` and `Length` act on it as they do on `Map[Text, T]`, with the key already converted to decimal text. An artifact below format 75 that writes tag 20 in a record field, a function signature or a typed collection constructor is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 74 remain readable.

Format 73 adds `Fs` function codes 18 (`read_range`) and 19 (`confined_path`) for `std:http_static`. An artifact below format 73 that uses either is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 72 remain readable.

Format 76 adds `Process` function codes 3 (`core_count`) and 4 to 8 (background commands), `HigherOrder` kinds 11 (`TryParallelMap`) and 12 (`StartTask`) and instruction tags 211 to 220 for `together:` blocks and channels, and type tag 21 (`Channel[T]`). No new instruction tag is used. An artifact below format 76 that uses either is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 75 remain readable.

Format 77 adds `StdinReadLine` (tag 221) and `StdinReadAll` (tag 222) for `stdin_read_line` and `stdin_read_all` in `std:io`. An artifact below format 77 that uses either is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 76 remain readable. A program that uses them is not reproducible from its source alone; a recorded tape replays what was read.

Format 78 adds the `Crypto` instruction (tag 223), with one function code byte, for the pure cryptographic functions of `guion-crypto`. Function code 0 is `sha512` and 1 is `sha3_512`; later releases append codes and never renumber. An artifact below format 78 that uses `Crypto` is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 77 remain readable. An unknown function code is `E_ARTIFACT_ENCODING`.

Format 79 adds `Crypto` function codes 2 (`rsa_verify`), 3 (`ecdsa_p256_verify`) and 4 (`x509_rsa_public_key`) for signature verification and X.509 RSA keys. Codes are gated per format like instructions are: an artifact below format 79 that uses any of them is rejected with `E_ARTIFACT_VERSION`, on read and on write, while codes 0 and 1 remain valid from format 78. Fallible functions return `Result[T, StdError]` whose `code` is `E_CRYPTO_INPUT`, `E_CRYPTO_SCHEME` or `E_X509`.

Format 80 adds `Crypto` function code 5 (`bls12381_verify_g1`), a BLS12-381 min-signature check: a compressed G1 signature (48 bytes) against a compressed G2 public key (96 bytes) over a message, with hash-to-curve under the caller's domain separation tag (RFC 9380, expand_message_xmd with SHA-256 and the simplified SWU map). The code is gated like the others: an artifact below format 80 that uses it is rejected with `E_ARTIFACT_VERSION`, on read and on write, while codes 0 to 4 stay valid from their own formats. A point that is the wrong length, not on the curve, not in the prime-order subgroup, has bad flag bits, or a public key at infinity is `E_CRYPTO_INPUT`; a well-formed signature that does not verify is `Ok(false)`.

Format 81 adds `Crypto` function codes 6 (`tlock_encrypt`), 7 (`tlock_decrypt`) and 8 (`tlock_round`): drand timelock encryption in the age v1 format, byte-compatible with drand's Go `tle` (tlock v1.2.0) and tlock-js on a G1-signature network such as quicknet (`bls-unchained-g1-rfc9380`). The identity of a round is SHA-256 of the round as 8 big-endian bytes; the IBE is Boneh-Franklin as drand's `EncryptCCAonG2` defines it; the file is a single `tlock <round> <chain-hash>` stanza, an HKDF-SHA256 header MAC, and a ChaCha20-Poly1305 STREAM payload in 64 KiB chunks, armored as PEM `AGE ENCRYPTED FILE`. `tlock_encrypt` takes its randomness as an operand (48 bytes) and derives the file key, the IBE sigma and the payload nonce from it with labelled HKDF expansions, so the instruction itself is deterministic and pure; `std:crypto`'s wrapper draws the bytes with `crypto_random_bytes`. A wrong round signature or a changed file is `E_TLOCK_DECRYPT`, malformed armor, header or stanza is `E_TLOCK_FORMAT`, and a key, signature or chain hash of the wrong length or not a valid point is `E_CRYPTO_INPUT`. The codes are gated: an artifact below format 81 that uses them is rejected with `E_ARTIFACT_VERSION`, on read and on write, while codes 0 to 5 stay valid from their own formats. The construction is written out in `crates/crypto/src/tlock.md`.

Format 82 adds `Crypto` function code 9 (`dagcbor_encode`): a `Json` value to canonical DAG-CBOR bytes, the encoding behind IPLD and Twine record CIDs. Integers (a number written as `-?digits`) use the shortest form of CBOR major type 0 or 1 and must lie in -2^64 to 2^64 - 1; every other number is a 64-bit float (`0xfb`), and NaN or an infinity is refused; strings are UTF-8 text strings; lists and maps use definite lengths, and map keys are sorted by their encoded length and then bytewise. `{"/": "<cid>"}` (multibase `b`, base32 lower, a CIDv1) becomes tag 42 around `0x00` followed by the binary CID, and `{"/": {"bytes": "<base64>"}}` a byte string. An integer out of range, a non-finite float or nesting deeper than 128 levels is `E_DAGCBOR_VALUE`; an object with a `"/"` key in any other shape, a malformed CID or bad base64 is `E_DAGCBOR_LINK`. The code is gated: an artifact below format 82 that uses it is rejected with `E_ARTIFACT_VERSION`, on read and on write, while codes 0 to 8 stay valid from their own formats.

Format 83 adds `Codec` function codes 15 `int_and`, 16 `int_or`, 17 `int_xor`, 18 `int_shift_left` and 19 `int_shift_right`: pure operations on 64-bit two's-complement integers that pop the right then the left `Int` operand and push an `Int`. An operand outside the signed 64-bit range raises `R_INTEGER_RANGE`. A shift count below 0 or above 63 raises `R_SHIFT_RANGE`; `int_shift_right` is arithmetic (it copies the sign bit) and `int_shift_left` does not wrap, so the result is the exact product with a power of two. An artifact with a format below 83 that carries one is rejected on read and write with `E_ARTIFACT_VERSION`; a codec code above 19 was `E_ARTIFACT_ENCODING` until format 89 added code 20.

Format 84 adds `Crypto` function codes 10 (`tlock_chain_hash`) and 11 (`x509_verify_issued_by`). Code 10 reads the 32-byte chain hash from the `tlock` stanza of an armored age file, the same unauthenticated header read as code 8 (`E_TLOCK_FORMAT` for a malformed file). Code 11 checks one link of an X.509 chain: it is `Ok(true)` when the certificate's issuer name equals the issuer certificate's subject name (compared as DER) and the certificate's signature, taken over the exact `tbsCertificate` bytes of the input, verifies under the issuer's public key. The signature algorithm is the one the certificate names: RSASSA-PKCS1-v1_5 or RSASSA-PSS (MGF1 with the message hash) with SHA-256, SHA-384 or SHA-512 under an RSA issuer key, and ECDSA with SHA-256, SHA-384 or SHA-512 under a P-256 or P-384 issuer key (DER `Ecdsa-Sig-Value`). Input that is not a DER X.509 certificate is `E_X509`; an algorithm, curve or key type outside that set (SHA-1, P-521, Ed25519) is `E_X509_ALG`; a name mismatch, an RSA algorithm under an EC key or the reverse, or a signature that does not verify is `Ok(false)`. Code 11 also returns `Ok(false)` when the certificate's outer `signatureAlgorithm` differs from the `signature` algorithm inside its `tbsCertificate` (RFC 5280 section 4.1.1.2), honours the `saltLength` of RSASSA-PSS parameters (the default 20 when absent) and treats a `trailerField` other than 1 as `E_X509`. Validity dates, extensions and revocation are not examined by code 11. Both codes are gated: an artifact below format 84 that uses either is rejected with `E_ARTIFACT_VERSION`, on read and on write, while codes 0 to 9 keep their earlier first formats.

Format 85 adds `Crypto` function codes 12 (`x509_dns_names`) and 13 (`x509_validity`), the reads a caller needs to tie a certificate that code 11 accepted to the party it means. Code 12 returns every `dNSName` of the SubjectAltName extension in order (IP, e-mail and URI entries are skipped); only when the certificate has no SubjectAltName extension at all does it return the subject's common names instead, and a SubjectAltName with no `dNSName` gives the empty list. Names are returned as encoded; wildcards are not expanded. Code 13 returns the two validity instants as Unix seconds; a date before 1970 does not parse and is `E_X509`. Input that is not a DER X.509 certificate, or a malformed SubjectAltName, is `E_X509` for both. Both codes are gated: an artifact below format 85 that uses either is rejected with `E_ARTIFACT_VERSION`, on read and on write, while codes 0 to 11 keep their earlier first formats.

Format 86 adds `Crypto` function codes 14 (`ed25519_public_key`), 15 (`ed25519_sign`) and 16 (`ed25519_verify`): pure Ed25519 as in RFC 8032 (not Ed25519ph, no context). Signing is deterministic, so the 32-byte seed is an argument; a program draws one with `crypto_random_bytes(32)`. Code 16 is strict verification (`ed25519-dalek`'s `verify_strict`): a small-order public key, a non-canonical `R` or `S` (`S` at or above the group order) and the mixed-order cases of "Taming the Many EdDSAs" are `Ok(false)`. A seed that is not 32 bytes, a public key that is not 32 bytes or does not decompress to a curve point, or a signature that is not 64 bytes is `E_CRYPTO_INPUT`. The three codes are gated: an artifact below format 86 that uses any is rejected with `E_ARTIFACT_VERSION`, on read and on write, while codes 0 to 13 keep their earlier first formats.

Format 87 adds `Crypto` function codes 17 (`tsa_request`), 18 (`tsa_response_token`), 19 (`tsa_verify`) and 20 (`tsa_certificates`): RFC 3161 time-stamp requests and token verification. Code 17 pops `Bytes` nonce, then `Bytes` digest, and pushes `Result[Bytes, StdError]` holding the DER `TimeStampReq` (a digest that is not 64 bytes is `E_TSA_DIGEST`, a nonce over 32 bytes or whose first byte is 0 or at least 0x80 is `E_TSA_NONCE`). Code 18 pops `Bytes` (a `TimeStampResp`) and pushes `Result[Bytes, StdError]` holding the token: status 0 and 1 give it, 2 to 5 are `E_TSA_STATUS`, anything unreadable `E_TSA_FORMAT`. Code 19 pops `Bytes` issuer certificate, `Bytes` TSA certificate, `Bytes` digest, then `Bytes` token, and pushes `Result[Json, StdError]`: JSON `null` when a check fails, or the object `{"gen_time_ms", "accuracy_ms", "serial_hex", "policy", "nonce_hex"}` when the token verifies (the `std:crypto` wrapper turns it into `Option[TsaToken]`). Code 20 pops a `Bytes` token and pushes `Result[List[Bytes], StdError]` holding the embedded certificates. Error codes: `E_TSA_FORMAT`, `E_TSA_STATUS`, `E_TSA_ALG`, `E_TSA_DIGEST`, `E_TSA_NONCE`, and `E_X509` for an unreadable certificate. The four codes are gated: an artifact below format 87 that uses any is rejected with `E_ARTIFACT_VERSION`, on read and on write, while codes 0 to 16 keep their earlier first formats.

Format 88 adds `Sleep` (tag 224), the instruction behind `sleep_ms(ms: Int) -> Unit`. It takes no operand and needs no grant. An artifact below format 88 that uses it is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 87 remain readable. A function that contains it stays in the bytecode VM, and so does every function that calls it, because the machine-code path does not compile it. The browser VM refuses it with `R_HOST_UNSUPPORTED`.

Format 89 adds `Codec` function code 20 `bytes_at`, the instruction behind `Bytes` indexing (`data[i]`). It pops an `Int` index, then `Bytes`, and pushes the byte at that zero-based index as an `Int` from 0 to 255. An index at or past the length raises `R_INDEX_BOUNDS`, and a negative one `R_INDEX_INVALID`. It is pure, needs no grant and runs in the browser VM. An artifact below format 89 that uses it is rejected with `E_ARTIFACT_VERSION`, on read and on write; codes 15 to 19 keep format 83 and formats 14 through 88 remain readable; a codec code above 20 is `E_ARTIFACT_ENCODING`. Format 89 adds nothing else: nested `match` patterns are lowered by the compiler to single-level matches.

Format 90 adds `Fs` function codes 20 (`set_mode`) and 21 (`mode`) for `fs_set_mode` and `fs_mode`; they are the only format 90 instructions with a grant (file-write and file-read) and an effect (`filesystem.write`, `filesystem.read`), and the browser VM refuses them with `R_HOST_UNSUPPORTED`. An artifact below format 90 that uses either is rejected with `E_ARTIFACT_VERSION`, on read and on write.

Format 90 also adds `Net` function code 10 (`peer_address`) for `tcp_peer`. It pops one `Int` handle and pushes `Result[Text, List[Text]]`: the peer of a connected TCP or TLS socket as `host:port`, an IPv6 host in brackets and an IPv4-mapped IPv6 address written as IPv4 (`E_NET_HANDLE` for a listener, a datagram socket or a closed handle). Like the other `Net` functions it reports the `network.socket` effect, but it needs no grant, being a question about a connection the program already holds. The browser VM refuses it with `R_HOST_UNSUPPORTED`, and an artifact below format 90 that uses it is rejected with `E_ARTIFACT_VERSION`, on read and on write. The `Request` record of `std:http_response` gains a seventh field `peer: Text`; that is a change to a library record, not to the artifact encoding.

Format 90 also adds `Process` function code 9 (`stop_requested`) for `process_stop_requested`. It pops nothing and pushes a `Bool`: true once a signal handled for the program (`INT`, `TERM` or `HUP`, which are the program's only once it has called `signal_poll`) has arrived. It stays true, is shared by every thread and does not clear the pending signal. An artifact below format 90 that uses it is `E_ARTIFACT_VERSION`; the browser VM answers false.

Format 90 also adds `TextLower` (tag 225), `TextUpper` (226), `JsonKeys` (227), `JsonStringifyPretty` (228), `IntToTextRadix` (229) and `TextParseIntRadix` (230), the instructions behind `text_lower`, `text_upper`, `json_keys`, `json_stringify_pretty`, `int_to_text_radix` and `text_parse_int_radix`. None takes an operand or a grant, and none has an effect to report. An artifact below format 90 that uses any of them is rejected with `E_ARTIFACT_VERSION`, on read and on write; formats 14 through 89 remain readable. They run in the browser VM as well. A function that contains one runs in the VM, not as machine code.

Format 91 adds `Fs` function code 25 (`make_link`) for `fs_make_link`: it uses the file-write grant and the `filesystem.write` effect, adds no instruction tag, and the browser VM refuses it with `R_HOST_UNSUPPORTED`. An artifact below format 91 that uses it is rejected with `E_ARTIFACT_VERSION` (`fs_make_link requires artifact format 91`), on read and on write.

Format 91 adds `Fs` function codes 22 (`disk_usage`), 23 (`free_space`) and 24 (`is_link`) for `fs_disk_usage`, `fs_free_space` and `fs_is_link`; they use the file-read grant and the `filesystem.read` effect, add no instruction tag, and the browser VM refuses them with `R_HOST_UNSUPPORTED`; on a non-unix native host only `disk_usage` and `free_space` are `R_FILE_UNSUPPORTED`, `is_link` works. An artifact below format 91 that uses any of them is rejected with `E_ARTIFACT_VERSION` (`fs_disk_usage, fs_free_space and fs_is_link require artifact format 91`), on read and on write; formats 14 through 90 remain readable.

Format 91 also adds `TomlGetTextList` (tag 231) and `TomlKeys` (232), the instructions behind `toml_get_text_list` and `toml_keys`; both are pure and run in the browser VM. An artifact below format 91 that uses either is rejected with `E_ARTIFACT_VERSION` (`toml_get_text_list and toml_keys require artifact format 91`), on read and on write.

Format 92 adds `List` (tag 233), the instruction family behind `list_slice`, `list_concat` and `+` on two lists, `list_reverse`, `list_contains`, `list_index_of`, `list_count`, `list_range`, `list_range_step`, `list_sum`, `list_min`, `list_max`, `list_argsort` and `list_take`; its one operand byte is the function code listed with tag 233. All are pure and run in the browser VM. An artifact below format 92 that uses any of them is rejected with `E_ARTIFACT_VERSION` (`list_slice, list_concat, list_reverse, list_contains, list_index_of, list_count, list_range, list_range_step, list_sum, list_min, list_max, list_argsort, list_take and `+` on lists require artifact format 92`), on read and on write; formats 14 through 91 remain readable.

Format 93 adds `JsonKeysInOrder` (tag 234), the instruction behind `json_keys_in_order`. It is pure and runs in the browser VM. An artifact below format 93 that uses it is rejected with `E_ARTIFACT_VERSION` (`json_keys_in_order requires artifact format 93`), on read and on write; formats 14 through 92 remain readable.

Format 94 adds `FileOpenWriter` (tag 235), `FileWrite` (236) and `FileCloseWriter` (237), the instructions behind `fs_open_writer`, `fs_write` and `fs_close_writer`, and the native resource type `FileWriter`. An artifact below format 94 that uses any of them is rejected with `E_ARTIFACT_VERSION` (`file writers require artifact format 94`), on read and on write; formats 14 through 93 remain readable. The browser VM refuses them with `R_HOST_UNSUPPORTED`.

Format 95 adds `HostCall` (tag 238) and the external kind. A source declaration `extern host "namespace:function" fn alias(parameters) -> Type` compiles to an external of kind host, and a call to it compiles to `HostCall(index, argc)`; positional arguments only. The target is two parts that each match `[a-z][a-z0-9_]*`, with `.` allowed inside the namespace. Host signatures may use `Int`, `Float64`, `Bool`, `Text`, `Bytes`, `Unit`, `List`, `Map`, records, `Option`, `Result` and `Json` and nothing else; the compiler (`E_EXTERN_HOST_TYPE`) and the verifier refuse any other type. An artifact below format 95 that has a host external or a `HostCall` is rejected with `E_ARTIFACT_VERSION` (`host functions require artifact format 95`), on read and on write; formats 14 through 94 remain readable and every external in them is Python. From format 95 every external entry carries the kind byte, so an artifact with Python externals is one byte per external longer than at format 94; an artifact with no externals differs only in its version.

Format 96 adds `ZstdCompress`, `ZstdDecompress`, `SnappyCompress`, `SnappyDecompress`, `Lz4Compress` and `Lz4Decompress` (tags 239 to 244), the instructions behind the `std:compress` functions of those names, and `ParquetSchema`, `ParquetRows`, `ParquetReadColumns`, `ParquetReadColumnsBytes` and `ParquetWriteColumns` (tags 245 to 249), the instructions behind `std:parquet`. The compression instructions are pure and run in the browser VM; the Parquet instructions, `ParquetReadColumnsBytes` included, are native-only and answer `R_HOST_UNSUPPORTED` in the browser VM. An artifact below format 96 that uses any of them is rejected with `E_ARTIFACT_VERSION`.

Format 97 adds the `Zstd` instruction (tag 250, with a one-byte function code) behind `zstd_compress_level`, `zstd_train_dictionary`, `zstd_compress_with_dictionary`, `zstd_decompress_with_dictionary`, `zstd_compress_parallel`, `zstd_compress_long` and `zstd_decompress_window`, and filesystem function codes 26 and 27 (`FsOpZstdCompressFile` with three `Text` operands, the third the level as decimal text, and `FsOpZstdDecompressFile` with two) behind `zstd_compress_file` and `zstd_decompress_file`. The file functions need the file-read and file-write grants and are native only. An artifact below format 97 that uses any of them is rejected with `E_ARTIFACT_VERSION`, on read and on write. `ZstdCompress` (tag 239) now writes level 3 instead of the fast level; the instruction and its tag are unchanged.

Format 98 adds the `Brotli` instruction (tag 251, with a one-byte function code) behind `brotli_compress`, `brotli_decompress`, `brotli_compress_level` and `brotli_decompress_window`, and filesystem function codes 28 (`FsOpBrotliCompressFile` with three `Text` operands, the third the quality as decimal text) and 29 (`FsOpBrotliDecompressFile` with two) behind `brotli_compress_file` and `brotli_decompress_file`. The file functions need the file-read and file-write grants and are native only. An artifact below format 98 that uses any of them is rejected with `E_ARTIFACT_VERSION`, on read and on write.

Format 99 adds the `Deflate` instruction (tag 252, with a one-byte function code) behind the deflate levels, raw deflate and the checksums of `std:compress`, the `Archive` instruction (tag 253, with a one-byte function code) behind the in-memory forms of `std:zip`, and filesystem function codes 30 (`FsOpGzipCompressFileLevel`, three `Text` operands, the third the level as decimal text), 31 (`FsOpTarWriteCompressed`: directory, archive, compression name, level), 32 (`FsOpTarReadCompressed`: archive, destination, compression name), 33 (`FsOpTarListCompressed`: archive, compression name), 34 (`FsOpZipList`: archive, password, returning nine `Text` fields per entry), 35 (`FsOpZipReadEntry`: archive, name, ceiling as decimal text, password, returning `Bytes`), 36 (`FsOpZipExtract`: archive, destination, password) and 37 (`FsOpZipWrite`: directory, archive, level). The filesystem functions need the file-read grant, and the ones that write the file-write grant, and are native only. An artifact that uses any of them at a format below 99 is refused with `E_ARTIFACT_VERSION`.

Format 100 adds the `Compress2` instruction (tag 254, a group byte and a one-byte function code) behind the bzip2 and xz functions of `std:compress`, the `ArchiveZipPackMethod` function code 4 of the `Archive` instruction (`zip_pack_method`: names, datas, modes, modification times, comments, method name, level, archive comment), and filesystem function codes 38 (`FsOpBzip2CompressFile`: source, destination, level as decimal text), 39 (`FsOpBzip2DecompressFile`), 40 (`FsOpXzCompressFile`: source, destination, preset text such as `6` or `6e`), 41 (`FsOpXzDecompressFile`), 42 (`FsOpLzmaAloneCompressFile`), 43 (`FsOpLzmaAloneDecompressFile`), 44 (`FsOpLzmaRawCompressFile`: source, destination, filter chain), 45 (`FsOpLzmaRawDecompressFile`) and 46 (`FsOpZipWriteMethod`: directory, archive, method name, level, comment). The filesystem functions need the file-read grant, and the ones that write the file-write grant, and are native only. An artifact that uses any of them at a format below 100 is refused with `E_ARTIFACT_VERSION`; the writer refuses it too.

Format 101 adds the `JsonStringifyWith`, `JsonReformat` and `JsonKeysOrdered` instructions (tag 254, group 2) behind `json_stringify_ascii`, `json_stringify_with`, `json_reformat` and `json_keys_ordered` of `std:json`: the options of Python's `json.dumps` (`ensure_ascii`, `indent`, `separators`, `sort_keys`) and the insertion order a `Json` object remembers. All are pure and run in the browser VM. An artifact below format 101 that uses any of them is rejected with `E_ARTIFACT_VERSION` (`json_stringify_ascii, json_stringify_with, json_reformat and json_keys_ordered require artifact format 101`), on read and on write; formats 14 through 100 remain readable.

Format 102 adds the `TomlParseWith`, `TomlGetJson`, `TomlPutJson`, `TomlRemove`, `TomlFromJson`, `TomlKind`, `TomlGetFloat`, `TomlGetDatetime`, `TomlPutFloat`, `TomlPutDatetime`, `TomlVersion`, `TomlLen` and `TomlGetInstant` instructions (tag 254, group 3) behind the complete `std:toml`: TOML 1.1 and strict 1.0 reading, typed getters, exact JSON in both directions, and every kind of value put or removed with the rest of the document left byte for byte. All are pure and run in the browser VM. An artifact below format 102 that uses any of them is rejected with `E_ARTIFACT_VERSION` (`toml_parse_version`, `toml_get_json`, `toml_put_json`, `toml_remove`, `toml_from_json`, `toml_kind`, `toml_get_float`, `toml_get_datetime`, `toml_put_float`, `toml_put_datetime`, `toml_version`, `toml_len` and `toml_get_instant` and the functions written over them need format 102). A program that uses none of them is the same bytes as before apart from the format number in its header.

Format 103 adds the `UnicodeCase`, `UnicodeIsNormalized`, `UnicodeSegments`, `UnicodeWidth`, `UnicodeProperty`, `UnicodeFlag`, `UnicodeLookup`, `UnicodeCompare`, `UnicodeSortKey`, `UnicodeCaselessEq`, `UnicodeVersion` and `UnicodeLocales` instructions (tag 254, group 4) behind the complete `std:unicode` (`unicode_casefold_simple`, `unicode_casefold_turkic`, `unicode_lower`, `unicode_upper`, `unicode_title`, `unicode_lower_in`, `unicode_upper_in`, `unicode_title_in`, `unicode_caseless_equal`, `unicode_compat_caseless_equal`, `unicode_segments`, `unicode_graphemes`, `unicode_words`, `unicode_sentences`, `unicode_line_pieces`, `unicode_grapheme_breaks`, `unicode_word_breaks`, `unicode_sentence_breaks`, `unicode_line_breaks`, `unicode_mandatory_breaks`, `unicode_wrap`, `unicode_width`, `unicode_property`, `unicode_property_value`, `unicode_category`, `unicode_script`, `unicode_numeric`, `unicode_east_asian_width`, `unicode_name`, `unicode_lookup`, `unicode_compare`, `unicode_sort_key`, `unicode_version`, `unicode_locales`, and the functions written over them, need format 103). A program that uses none of them is the same bytes as before apart from the format number in its header.

## Build metadata and reproducibility

Formats 15 and later end with one metadata tag: 0 means absent; 1 means present. A present entry contains compiler-version string, target string, and—starting in format 16—metadata schema `u32` (currently 1), optional source SHA-256 string, and optional dependency-lock SHA-256 string. Each optional string is encoded as tag 0 for absent or tag 1 followed by a string. A present provenance record requires a valid 64-character lowercase hexadecimal source digest. The dependency-lock digest identifies the exact lockfile; package-level dependency identities and native component hashes are recorded by the corresponding lock/manifest and are validated by packaging.

The metadata continues with nine `u64` resource ceilings in order: instruction count, allocation bytes, call depth, output bytes, integer digits, text bytes, collection items, parallelism, and file bytes. The reader checks conversions against the host address size.

Starting in format 60 the metadata ends with the packages the build links: a `u32` count, then for each package its name string, exact `major.minor.patch` version string, and 64-character hexadecimal content-hash string, in name order. The hash is the one recorded in `guion.lock`. A format 59 or older writer rejects a non-empty list, and older readers do not read the section. No bytes may follow metadata.

For byte-identical reproducibility, source names and the source table use stable relative paths, declarations and dependencies use deterministic order, and build metadata is omitted unless a build explicitly supplies it. A future format change that adds artifact identity or dependency fields must increment the format version, preserve the documented old readers, and update this contract before changing the writer.
