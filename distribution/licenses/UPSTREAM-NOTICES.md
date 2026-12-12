# Upstream notice sources

These unmodified license notices are bundled with Python-assisted application packages:

- Tcl 9.0: `https://raw.githubusercontent.com/tcltk/tcl/core-9-0-branch/license.terms`
  - SHA-256: `c0a69a2bfd757361ec7e6143973b103c90409316b49e9c88db26ad6388e79f16`
- Tk 9.0: `https://raw.githubusercontent.com/tcltk/tk/core-9-0-branch/license.terms`
  - SHA-256: `2cde822b93ca16ae535c954b7dfe658b4ad10df2a193628d1b358f1765e8b198`

The Tcl and Tk license files are separate because the copyright notices differ. The files are preserved verbatim. Their inclusion does not determine license compatibility or legal compliance.

The core runtime carries one set of upstream data that is not Rust code:

- The IANA time zone database, tzdata 2026c (`https://data.iana.org/time-zones/releases/tzdata2026c.tar.gz`), is in the public domain. Guion's zone tables in `crates/tz/` are generated from it by `cargo xtask tz-data`; no license text applies, and none is shipped.
