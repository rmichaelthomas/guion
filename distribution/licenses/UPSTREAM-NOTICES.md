# Upstream notice sources

These unmodified license notices are bundled with Python-assisted application packages:

- Tcl 9.0: `https://raw.githubusercontent.com/tcltk/tcl/core-9-0-branch/license.terms`
  - SHA-256: `c0a69a2bfd757361ec7e6143973b103c90409316b49e9c88db26ad6388e79f16`
- Tk 9.0: `https://raw.githubusercontent.com/tcltk/tk/core-9-0-branch/license.terms`
  - SHA-256: `2cde822b93ca16ae535c954b7dfe658b4ad10df2a193628d1b358f1765e8b198`

The Tcl and Tk license files are separate because the copyright notices differ. The files are preserved verbatim. Their inclusion does not determine license compatibility or legal compliance.

- libical 4.0.5: `native/vendor/libical-4.0.5.tar.gz`, `libical-4.0.5/LICENSES/LGPL-2.1-only.txt`
  - SHA-256: `fa6f36630bb1e0c571d34b2bbdf188d08495c9dbf58f28cac112f303fc1f58fb`
  - The full upstream license text is preserved verbatim at `distribution/licenses/libical-LGPL-2.1.txt` and included with core release packages.

- alloc-stdlib 0.3.0 (Rust crate, BSD-3-Clause): the crate package ships no license file. Its repository, `https://github.com/dropbox/rust-alloc-no-stdlib`, holds it next to `alloc-no-stdlib`, whose package `alloc-no-stdlib` 3.0.0 carries the repository's `LICENSE` (Copyright (c) 2016 Dropbox, Inc.). That file is preserved verbatim at `distribution/licenses/alloc-stdlib-LICENSE.txt` and copied for `alloc-stdlib` by `distribution/collect-rust-licenses.py` and by the release license collection in `xtask/src/release.rs`.
  - SHA-256: `c0c56f26d9c051cac4d200c34c84e7ae9aaa853e01a982a1df08b09931e518ae`
