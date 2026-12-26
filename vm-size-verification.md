# Browser VM size: verification

Run 2026-12-03 on branch `feat/text-search-and-vm-size` (base `main` at `8a495fef`), Apple M1 Pro, macOS 27.0.1, rustc 1.97.1, Binaryen `wasm-opt version 134`, Node 22, twiggy 0.8.0. Every step was run by the agent with `scripts/verify-vm-size.sh measure`; no person was involved.

## Baseline

`guion_vm.wasm` built as `site/tools/build-wasm.sh` built it before this change (the workspace `release` profile: `lto = "fat"`, `codegen-units = 1`, no size pass) is **6,239,894 bytes**, SHA-256 `75ea1275961e240a9f3a5beb11ecc00bfd9b22e10dd5824a397dc6e92047e839` (candidate C0). The file committed at the base commit was 5,780,066 bytes; it was built before the zstd work merged, so C0 is the fair baseline for the same source.

## Where the bytes are (twiggy, C0)

`twiggy top` on C0, shallow bytes. The 40 largest items (crate hashes removed):

```text
 Shallow Bytes │ Shallow % │ Item
───────────────┼───────────┼──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
        710554 ┊    11.39% ┊ data segment ".rodata"
        535098 ┊     8.58% ┊ "function names" subsection
        158344 ┊     2.54% ┊ guion_vm_core::execute_vm_frame_with_forwarders::<false, guion_vm_core::PortableHost>
        157978 ┊     2.53% ┊ guion_vm_core::execute_vm_frame_with_forwarders::<true, guion_vm_core::PortableHost>
        112726 ┊     1.81% ┊ guion_vm_core::verify::verify_stack
        106682 ┊     1.71% ┊ guion_vm_core::zstd::encode::lazy::compress_block
         89328 ┊     1.43% ┊ guion_vm_core::register::run_registers::<guion_vm_core::PortableHost>
         67046 ┊     1.07% ┊ data segment ".data"
         61445 ┊     0.98% ┊ guion_vm_core::pure_host::run_pure_instruction
         49445 ┊     0.79% ┊ regex_automata::meta::strategy::new
         49403 ┊     0.79% ┊ guion_vm_core::zstd::encode::opt::parse_block
         40226 ┊     0.64% ┊ guion_vm_core::json_host::run_json_instruction
         36706 ┊     0.59% ┊ guion_vm_core::array_compute::arithmetic::<f64>
         35620 ┊     0.57% ┊ guion_vm_core::array_compute::arithmetic::<f32>
         35128 ┊     0.56% ┊ guion_vm_core::array_compute::arithmetic::<i16>
         34385 ┊     0.55% ┊ guion_vm_core::array_compute::arithmetic::<i64>
         34277 ┊     0.55% ┊ guion_vm_core::array_compute::arithmetic::<u16>
         34142 ┊     0.55% ┊ guion_vm_core::array_compute::arithmetic::<i8>
         34105 ┊     0.55% ┊ guion_vm_core::array_compute::arithmetic::<i32>
         33395 ┊     0.54% ┊ guion_vm_core::array_compute::arithmetic::<u8>
         33017 ┊     0.53% ┊ guion_vm_core::array_compute::arithmetic::<u64>
         32879 ┊     0.53% ┊ guion_vm_core::array_compute::arithmetic::<u32>
         32507 ┊     0.52% ┊ <guion_model::Artifact>::from_bytes
         24247 ┊     0.39% ┊ guion_vm_core::zstd::encode::dfast::compress_block
         24071 ┊     0.39% ┊ guion_vm_core::array_compute::apply_kernel
         21261 ┊     0.34% ┊ <regex_automata::nfa::thompson::compiler::Compiler>::c
         17515 ┊     0.28% ┊ <ark_ec::hashing::curve_maps::wb::WBMap<ark_bls12_381::curves::g1::Config> as ark_ec::hashing::map_to_curve_hasher::MapToCurve<ark_ec::models::short_weierstrass:
         15073 ┊     0.24% ┊ guion_vm_core::list_host::apply_list_function
         14977 ┊     0.24% ┊ <p384::arithmetic::scalar::Scalar>::from_uint_unchecked
         14639 ┊     0.23% ┊ guion_vm_core::zstd::encode::fast::compress_block
         14545 ┊     0.23% ┊ <p384::arithmetic::scalar::Scalar as core::ops::arith::Mul>::mul
         14545 ┊     0.23% ┊ p384::arithmetic::scalar::scalar_impl::fiat_p384_scalar_mul
         14080 ┊     0.23% ┊ ark_bls12_381::curves::g2::p_power_endomorphism
         12962 ┊     0.21% ┊ guion_vm_core::apply_crypto
         12653 ┊     0.20% ┊ guion_crypto::bls::decode_g1
         12605 ┊     0.20% ┊ regex_automata::hybrid::search::find_fwd
         12557 ┊     0.20% ┊ <pkcs1::params::RsaPssParams as der::decode::Decode>::from_der
         12507 ┊     0.20% ┊ p384::arithmetic::field::field_impl::fiat_p384_mul
         12507 ┊     0.20% ┊ p384::arithmetic::field::field_impl::fiat_p384_mul
         12475 ┊     0.20% ┊ <x509_cert::certificate::CertificateInner as der::decode::Decode>::from_der
       3462239 ┊    55.49% ┊ ... and 4834 more.
       6239894 ┊   100.00% ┊ Σ [4874 Total Rows]

```

Totals from `twiggy top -n 100000 --format json` (6,239,894 bytes in 4,874 items). A function is counted under the crate its symbol names; code inlined into a caller counts as the caller's, so a dependency that inlines well is under-counted. The `.rodata` segment (the data tables of every crate, including Unicode and the guion-crypto constants) is not split by crate.

| Part | Bytes | Share |
|---|---:|---:|
| Data sections (`.rodata` 710,554, `.data` 67,046) | 777,600 | 12.5% |
| "function names" subsection (removed by `strip`) | 535,098 | 8.6% |
| `guion_vm_core` (all of its modules) | 2,339,163 | 37.5% |
| of which `guion_vm_core::zstd` | 388,017 | 6.2% |
| `core` | 336,405 | 5.4% |
| `regex_automata` | 296,974 | 4.8% |
| `regex_syntax` | 176,874 | 2.8% |
| `guion_model` | 161,151 | 2.6% |
| `guion_crypto` | 152,276 | 2.4% |
| `p384` | 132,956 | 2.1% |
| `alloc` | 107,199 | 1.7% |
| `serde_json` | 73,903 | 1.2% |
| `aho_corasick` | 72,572 | 1.2% |
| `ark_ec` | 71,925 | 1.2% |
| `guion_vm_wasm` | 68,548 | 1.1% |
| `ark_ff` | 66,907 | 1.1% |
| `toml_edit` | 62,127 | 1.0% |
| `ark_bls12_381` | 56,919 | 0.9% |
| `der` | 49,510 | 0.8% |
| `num_bigint_dig` | 44,573 | 0.7% |
| `num_bigint` | 43,860 | 0.7% |
| `toml_parser` | 43,152 | 0.7% |
| `miniz_oxide` (flate2) | 37,159 | 0.6% |
| `x509_cert` | 35,542 | 0.6% |
| `curve25519_dalek` | 32,339 | 0.5% |
| `icu_*` (code only) | 30,273 | 0.5% |
| `flate2` | 16,813 | 0.3% |
| Code with no crate prefix (shims, tables, types) | 155,013 | 2.5% |

The regular-expression crates together are about 555,000 bytes, the cryptography crates (`guion_crypto`, `p256`, `p384`, `ark_*`, `der`, `x509_cert`, `curve25519_dalek`, the big-integer crates) about 754,000, and the names subsection alone is 8.6% of the module. Nothing here was removed: leaving cryptography, compression or Unicode out would change what the browser VM does, which is a design decision, not a size setting.

## Candidates

Each was built with `--profile wasm-release` (C0 with `--release`), changing only what the row names. `panic = "abort"` is in none of them. "Same answers" is the §4.4 comparison: 66 requests (every ABI fixture, the 22 pure-operation programs and the cryptography, beacon-receipt and text-search programs the browser tests send, the find-and-replace report, the text-ranking loop, and the host-function example through pause and resume on ABI 1.1) replayed against each module under Node with an empty import object, and every response compared byte for byte with C0's, `steps` included.

| Id | Rust setting | Post-pass | Bytes | vs C0 | SHA-256 | Same answers |
|---|---|---|---:|---:|---|---|
| C0 | release as today | none | 6,239,894 | +0.0% | `75ea1275961e240a9f3a5beb11ecc00bfd9b22e10dd5824a397dc6e92047e839` | yes, 66 of 66 |
| C1 | `strip = true` | none | 5,704,887 | -8.6% | `baa41d3046805b3879850fca66031d6d8e91916b69d44be239da0b89aff9aadd` | yes, 66 of 66 |
| C2 | `strip = true`, `opt-level = "s"` | none | 5,026,856 | -19.4% | `577debbcd123898a8eae07f23a4c77254a7b100382792a719eedbc3d5a55d17a` | yes, 66 of 66 |
| C3 | `strip = true`, `opt-level = "z"` | none | 4,663,907 | -25.3% | `03924d8c6c7cbb4ea7097fe450ba289bc775c3e333475ee83622c29e65ae5c06` | yes, 66 of 66 |
| C4 | as C1 | `wasm-opt -O3` | 4,972,740 | -20.3% | `7bf16df7c49205e10e9e517b6841b45d8cec1f08041b7a097e23bb21254399ff` | yes, 66 of 66 |
| C5 | as C1 | `wasm-opt -Oz` | 4,922,763 | -21.1% | `41359140064507f72bdd34669ba9c62fe56eb76b2ddc2d7199636245253cd2df` | yes, 66 of 66 |
| C6 | as C2 | `wasm-opt -Oz` | 4,206,203 | -32.6% | `882e607eda6cad1b0f85bb78049c96515fe4f174c36744db5b257dd7fee7493b` | yes, 66 of 66 |
| C7 | as C3 | `wasm-opt -Oz` | 3,874,836 | -37.9% | `2db111759f262b1a3c006567b895b757a3d7dd7f8c122b530c55e880ed6fe025` | yes, 66 of 66 |

## Speed

Workloads: the cryptography transcript (`transcript` of `browser_ed25519_and_tsa_match_native`, 11,470 steps; `docs/browser.md` and the prompt say 11,495 and this build measures 11,470), the find-and-replace program over the 1,500-paragraph report (54,517 steps, raised sizes and steps) and the text-ranking loop of `crates/vm-wasm/tests/fixtures/text_ranking.gu` (96,424 steps: 635 labels scored with `text_lower`, `text_starts_with`, `text_split`, `text_contains` and `sort_by`, best eight returned; the 5xFive palette rule ran about 325,000 steps, so this loop is a smaller stand-in, not a copy). Each cell is median / 95th percentile in milliseconds over 200 timed runs after 20 warm-up runs, in one warm instance; instantiation is `WebAssembly.instantiate` on the bytes over 20 runs. Each cell shows pass 1; pass 2. Pass 2 ran the candidates in reverse order.

- Pass 1 load average (1, 5, 15 minutes) at its start: 5.97, 5.51, 7.39; at its end: 4.49, 5.17, 7.14. The machine was shared, so every number carries that load.
- Pass 2 load average (1, 5, 15 minutes) at its start: 4.49, 5.17, 7.14; at its end: 3.89, 4.84, 6.86. The machine was shared, so every number carries that load.

| Id | Crypto transcript | Find-replace report | Text ranking | Instantiate |
|---|---|---|---|---|
| C0 | 21.45 / 22.10; 21.35 / 21.90 | 5.29 / 5.53; 5.28 / 5.55 | 3.31 / 3.45; 3.32 / 3.47 | 5.81 / 7.44; 5.74 / 7.48 |
| C1 | 21.42 / 21.91; 21.34 / 21.81 | 5.28 / 5.55; 5.37 / 5.70 | 3.30 / 3.47; 3.30 / 3.47 | 5.69 / 7.06; 5.66 / 7.08 |
| C2 | 26.42 / 27.03; 26.32 / 26.98 | 6.79 / 7.06; 6.79 / 7.13 | 4.04 / 4.22; 4.04 / 4.25 | 5.29 / 6.55; 5.28 / 6.46 |
| C3 | 31.91 / 32.56; 31.88 / 32.51 | 8.45 / 8.73; 8.45 / 8.76 | 5.70 / 5.92; 5.75 / 5.93 | 5.02 / 6.33; 5.08 / 5.94 |
| C4 | 20.99 / 21.50; 21.07 / 21.56 | 4.97 / 5.23; 4.99 / 5.24 | 3.11 / 3.32; 3.06 / 3.21 | 5.23 / 6.50; 5.27 / 6.59 |
| C5 | 21.06 / 21.58; 21.10 / 21.58 | 5.03 / 5.30; 5.02 / 5.30 | 3.08 / 3.24; 3.08 / 3.23 | 5.09 / 6.59; 5.19 / 6.53 |
| C6 | 25.90 / 26.56; 25.82 / 26.44 | 6.34 / 6.65; 6.35 / 6.68 | 3.79 / 3.94; 3.78 / 3.93 | 4.58 / 6.09; 4.54 / 5.61 |
| C7 | 30.80 / 31.41; 30.74 / 31.38 | 8.20 / 8.49; 8.22 / 8.52 | 5.54 / 5.76; 5.54 / 5.75 | 4.26 / 5.56; 4.21 / 5.28 |

95th percentile against C0, the larger of the two passes, per workload:

| Id | Crypto transcript | Find-replace report | Text ranking | Qualifies (within 110% on every workload, both passes) |
|---|---:|---:|---:|---|
| C0 | 100% | 100% | 100% | yes |
| C1 | 100% | 103% | 101% | yes |
| C2 | 123% | 129% | 122% | no |
| C3 | 148% | 158% | 172% | no |
| C4 | 98% | 95% | 96% | yes |
| C5 | 99% | 96% | 94% | yes |
| C6 | 121% | 120% | 114% | no |
| C7 | 143% | 154% | 167% | no |

## The candidate that ships

**C5** (`strip = true`, then `wasm-opt -Oz`) ships: it is the smallest candidate that gave the same answers as C0 on every comparison and whose 95th percentile was within 110% of C0's on all three workloads in both passes (C6 and C7 are smaller but 14% to 67% slower at the 95th percentile on one workload or another; C2 and C3 are 22% to 72% slower), at 4,922,763 bytes, 21.1% below C0.

The shipped `guion_vm.wasm` is byte for byte the C5 build. `guion_compiler.wasm` gets the same two steps: all 11 playground samples give the same artifact bytes or the same error text from the release build and the shrunk build (`scripts/verify-vm-size.sh compiler`), so it ships at 825,562 bytes (1,042,835 as a plain release build).

## Repeating this

`scripts/verify-vm-size.sh measure` rebuilds C0 to C7 and redoes every table above under `target/vm-size/`; `scripts/verify-vm-size.sh compiler` redoes the compiler comparison; `scripts/verify-vm-size.sh check` prints the pass/fail table of the change (invariants, text-search tests, the shipped module against C0, two builds of the committed modules, and the size before and after). Timings vary with load; the sizes, hashes and the same-answers result do not.

## The document readers (2026-12-24)

`std:pdf`'s reader, `std:document` and `std:image` added 962 KB to `guion_vm.wasm` as first built (8,590,679 to 9,552,692 bytes on the same tree). Their crates (`guion-pdf`, `guion-office`, `guion-image`, and `guion-xml` and `guion-html` under them) are now built with their own optimisation level in `wasm-release`. Measured on an Apple M-series machine under Node, best of three: ten decodes each of a 1600 x 1200 JPEG and PNG, and forty reads of a 4,000-paragraph RTF file.

| Level of those crates | Module bytes | Images | RTF |
|---|---:|---:|---:|
| 3 (as released) | 9,552,692 | 1,546 ms | 222 ms |
| `s` | 9,349,664 | 1,744 ms | 265 ms |
| `z` | 9,177,378 | 2,935 ms | 368 ms |

`s` is used where a program's time is in these crates' own loops.

The three readers share the VM's ZIP reader, `guion-deflate` and `guion-xml`; there is no second copy of any of them. With `s`, and with the later additions of the same work (the bidirectional tables, CID maps, arithmetic and 12-bit JPEG, fax TIFF, the WebP writer, `.doc` formatting and the longer `std:pst` and `std:calendar` sources), the module is 9,508,598 bytes: about 918 KB more than without the three readers on the earlier tree. No function of the new crates is over 38 KB (`jpeg::decode`).

## Making the module smaller (2026-12-24)

Measured with `site/tools/build-wasm.sh`. The released 0.16.0 module is 8,135,219 bytes.

| Tree | `guion_vm.wasm` bytes |
|---|---:|
| Before (`e541850d`) | 9,590,132 |
| Cold sorts share one sort (`guion-sort`) | 9,270,597 |
| Large reader tables stored compressed (`cargo xtask packed-tables`) | 8,939,894 |
| One kernel per element type and operator for array arithmetic and comparisons | 8,656,400 |
| Array conversion through one run buffer; the small-array sort through the shared sort | 8,515,991 |
| One zstd decoder (`guion-zstd`); short cargo and checkout paths | 8,443,619 |
| Short standard library paths | 8,441,155 |

Under Node, the time for one decode of a 1600 x 1200 image is the same before and after: baseline JPEG 44 ms, progressive JPEG 59 ms, PNG 11.3 ms.

Lower optimisation levels for the reader crates were measured and not used. `z` for `guion-pdf` and `guion-office` saves 78,968 bytes, for `guion-image` 31,693 bytes, and for `guion-pdf`, `guion-office`, `guion-xml` and `guion-html` together 131,421 bytes. `s` or `z` for `guion-toml`, `guion-ical`, `guion-tz`, `guion-model`, `x509-cert` and `der` makes the module larger.

`std:workbook` added 291,927 bytes as first built (8,603,699 to 8,895,626). Its reader, writer and records are now the crate `guion-workbook`, built at `opt-level = "z"`:

| Step | `guion_vm.wasm` | Added by the module |
|---|---:|---:|
| As first built | 8,895,626 | 291,927 |
| One hash table and the shared sort; no ordered maps | 8,818,891 | 215,192 |
| A crate of its own at `z` | 8,785,215 | 181,516 |
| One writer of XML and one table of distinct pieces | 8,784,796 | 181,097 |
| The records made in that crate | 8,772,033 | 168,334 |

What the workbooks read and written are is unchanged byte for byte. The speed of the module in the browser was not measured.
