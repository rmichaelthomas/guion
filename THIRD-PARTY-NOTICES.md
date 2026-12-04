# Third-party notices

Guion's own source is offered under the MIT License in [`LICENSE`](LICENSE). Third-party components keep their own license terms; the Guion license does not replace them.

## Rust dependencies

The exact Rust dependency graph is recorded in [`Cargo.lock`](Cargo.lock). Release packaging copies license and notice files from the locked dependency sources and writes a target-specific `RUST-DEPENDENCIES.md` using [`distribution/collect-rust-licenses.py`](distribution/collect-rust-licenses.py). The collector fails if it cannot find a license notice for a resolved dependency. The bundled Apache-2.0-with-LLVM-exception text is in [`distribution/licenses/`](distribution/licenses/).

### Brotli

Guion's Brotli encoder and decoder (`crates/vm-core/src/brotli/`) are written in Rust in this tree, with no dependency. The encoder follows the algorithms of google/brotli v1.2.1 (MIT License, Copyright (c) 2009, 2010, 2013-2016 by the Brotli Authors) and the decoder and encoder embed its static dictionary (`c/common/dictionary.bin`, RFC 7932 appendix A) and the tables derived from it; the pinned tag and the dictionary checksum are in `crates/vm-core/src/brotli/PINNED.txt`. The MIT License of google/brotli applies to those portions: permission is granted to use, copy, modify, merge, publish, distribute, sublicense and sell copies, provided the copyright notice above and the permission notice (reproduced in full at https://github.com/google/brotli/blob/v1.2.1/LICENSE) are included in copies and substantial portions.

### Compression and archives

Guion's deflate, zlib and gzip (`crates/vm-core/src/deflate/`), zip (`crates/runtime/src/zip/`) and tar (`crates/runtime/src/tar/`) are written in Rust in this tree, with no dependency. The deflate encoder follows the algorithms of zlib 1.3 (Jean-loup Gailly and Mark Adler; the zlib License, https://zlib.net/zlib_license.html): its configuration table, its lazy and fast matchers, and its block-type choice by exact cost. The zlib License permits use, modification and redistribution with the notice kept; the code here is a new implementation in Rust, not a copy of zlib's C source. `std:compress` and `std:tar` no longer link `flate2` (with `miniz_oxide`, `adler2`, `simd-adler32` and `crc32fast`) or `tar` (with `filetime`); they were removed from `Cargo.lock`.

### Cryptography

`guion-crypto` (the `Crypto` instruction behind `std:crypto`'s SHA-512, SHA3-512, RSA and ECDSA P-256 verification and X.509 key reading) uses these pure-Rust RustCrypto crates, pinned exactly in the workspace `Cargo.toml`. They need no C compiler and build for the browser VM as well as the native runtime.

- `sha2` 0.10.9 (MIT OR Apache-2.0), also used elsewhere in the workspace, with `digest` 0.10.7 (MIT OR Apache-2.0).
- `sha3` 0.10.8 (MIT OR Apache-2.0), with `keccak` 0.1.6 (Apache-2.0 OR MIT).
- `sha1` 0.10.6 (MIT OR Apache-2.0), with `cpufeatures` 0.2.17 (MIT OR Apache-2.0) and the `digest` family already listed. Only the SHA-1 hash of a certificate in an RFC 3161 `ESSCertID`, never a signature.
- `rsa` 0.9.10 (MIT OR Apache-2.0), with `num-bigint-dig`, `pkcs1` and `pkcs8` (Apache-2.0 OR MIT). Used only to verify signatures against public keys; the Marvin timing advisory RUSTSEC-2023-0071 concerns private-key decryption and signing, which Guion never does.
- `p256` 0.13.2 and `ecdsa` 0.16.9 (Apache-2.0 OR MIT), with `elliptic-curve`, `crypto-bigint`, `sec1` and `signature`. ECDSA P-256 verification.
- `p384` 0.13.1 (Apache-2.0 OR MIT), the NIST P-384 curve on the same `elliptic-curve` and `ecdsa` versions. ECDSA P-384 verification of certificate signatures (`crypto_x509_verify_issued_by`).
- `x509-cert` 0.2.5 (Apache-2.0 OR MIT), with `der`, `spki` and `const-oid`. Reads the public key of a DER certificate.
- `ed25519-dalek` 2.2.0 (BSD-3-Clause), with `curve25519-dalek` 4.1.3 (BSD-3-Clause), `curve25519-dalek-derive` 0.1.1 (MIT/Apache-2.0), `ed25519` 2.2.3 (Apache-2.0 OR MIT) and `fiat-crypto` 0.2.9 (MIT OR Apache-2.0 OR BSD-1-Clause), plus the build-time `rustc_version` 0.4.1 (MIT OR Apache-2.0) and its dependency `semver` 1.0.28 (MIT OR Apache-2.0); built with only the `zeroize` feature (not `std`, which would pull `rand_core/getrandom` into the browser build), so there is no random-number source. Ed25519 keys, signing and strict verification (`crypto_ed25519_public_key`, `crypto_ed25519_sign`, `crypto_ed25519_verify`).
- `hkdf` 0.12.4 (MIT OR Apache-2.0), with `hmac`. HKDF-SHA-256 for the age header MAC key, payload key and the timelock randomness derivation.
- `chacha20poly1305` 0.10.1 (Apache-2.0 OR MIT), with `chacha20`, `poly1305`, `cipher`, `aead`, `universal-hash`, `inout` and `opaque-debug`; built without the `getrandom` feature. ChaCha20-Poly1305 for the age payload in `crypto_tlock_encrypt` and `crypto_tlock_decrypt`.
- `ark-bls12-381`, `ark-ec`, `ark-ff` and `ark-serialize` 0.5.0 (MIT OR Apache-2.0), with `ark-std`, `ark-poly` and their helper crates (`educe`, `itertools`, `num-bigint`, `arrayvec`, `hashbrown`, `ahash`, `paste`). BLS12-381 pairing, hash to curve and point decoding for `crypto_bls12381_verify_g1`; built without the `std` feature so there is no random-number source.

## Other bundled or evaluated components

- The pinned `uv` tool's Apache-2.0 and MIT license texts are retained in [`distribution/licenses/`](distribution/licenses/).
- The bundled libical component is LGPL-2.1-or-later; its notice is retained at [`native/vendor/libical-COPYING.LESSER.txt`](native/vendor/libical-COPYING.LESSER.txt) and its exact source checksum is listed in `distribution/native-components.lock.json`.
- The optional Python-assisted package notices for Tcl and Tk are retained separately there; their upstream source references and SHA-256 values are in [`distribution/licenses/UPSTREAM-NOTICES.md`](distribution/licenses/UPSTREAM-NOTICES.md).
- The `pyperformance` license file applies to the upstream benchmark material under `evaluation/development/famous_benchmarks/upstream/`; that material is evaluation input, not part of the Guion CLI release by default.
- Native component identities, versions, and source checksums are recorded in [`distribution/native-components.lock.json`](distribution/native-components.lock.json). Target release archives include their generated dependency and notice records.

For a distributed archive, use the notices shipped inside that exact target archive. A source-tree inventory or a lockfile alone is not a substitute for the license files in the archive.
