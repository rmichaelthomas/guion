# Verification: X25519, HKDF and Argon2id in std:crypto (artifact format 110)

Written by `scripts/verify-sync-crypto.sh` at 47914bed on 2026-12-18 02:00 UTC. Every row is a command; nothing needs a person.

**Result: PASS.**

| Section | Row | Check | Result |
|---|---|---|---|
| A | A1 | RFC 7748 §5.2 scalar multiplication, both vectors | PASS |
| A | A2 | RFC 7748 §5.2 iterated, 1 and 1,000 rounds | PASS |
| A | A3 | RFC 7748 §6.1 Diffie-Hellman: both public keys and the shared secret, both ways | PASS |
| A | A4 | X25519 seed or key of 0, 31 or 33 bytes is E_CRYPTO_INPUT | PASS |
| A | A5 | X25519 with five low-order points is E_CRYPTO_INPUT, never an all-zero secret | PASS |
| A | A6 | RFC 5869 A.1 (test case 1) | PASS |
| A | A7 | RFC 5869 A.2 (test case 2) | PASS |
| A | A8 | RFC 5869 A.3 (test case 3, empty salt and info) | PASS |
| A | A9 | HKDF length 1 and 8160 allowed; 0, -1, 8161 and the Int64 limits refused | PASS |
| A | A10 | RFC 9106 §5.3 Argon2id (m=32, t=3, p=4, secret and associated data) | PASS |
| A | A11 | Argon2id without secret equals the keyed form with empty ones | PASS |
| A | A12 | Argon2id bounds: short salt, memory under 8 x lanes or over 1 GiB, passes 0 or 17, lanes 0 or 9, length 15 or 65, negative and huge values refused | PASS |
| B | B1 | std:crypto program: RFC 7748, RFC 5869, Argon2id (reference CLI and OpenSSL values) and every error edge | PASS |
| B | B2 | A program using them builds as format 110; at 109 it is E_ARTIFACT_VERSION on write and on read | PASS |
| B | B3 | Codes 24 to 27 gated at 110, codes, arity and op names round-trip, code 28 unknown | PASS |
| C | C1 | Browser VM: every Crypto code 0 to 27 matches native, vectors and error codes | PASS |
| C | C2 | guion-vm-wasm builds for wasm32-unknown-unknown with the new crates | PASS |
| D | D1 | The reference argon2 CLI gives the Argon2id values B1 and C1 assert | PASS |
| E | E1 | scripts/pre-merge-check.sh: fmt, clippy -D warnings, workspace tests, wasm build, audits | PASS |

## Crates

| Crate | Version | Licence | Features |
|---|---|---|---|
| `x25519-dalek` | 2.0.1 | BSD-3-Clause | `static_secrets`, `zeroize` (no default features, no `getrandom`) |
| `curve25519-dalek` | 4.1.3 | BSD-3-Clause | already in the workspace for Ed25519 |
| `argon2` | 0.5.3 | MIT OR Apache-2.0 | `alloc` only (no default features: no `rand`, `std` or `parallel`) |
| `blake2` | 0.10.6 | MIT OR Apache-2.0 | through `argon2` |
| `password-hash` | 0.5.0 | MIT OR Apache-2.0 | through `argon2` |
| `base64ct` | 1.8.3 | Apache-2.0 OR MIT | through `argon2` |
| `rand_core` | 0.6.4 | MIT OR Apache-2.0 | traits only, no `getrandom` |
| `hkdf` | 0.12.4 | MIT OR Apache-2.0 | already pinned (age, tlock) |

Every licence is permissive (v5.1 §581). They are listed in `THIRD-PARTY-NOTICES.md`. `cargo tree -p guion-crypto -e normal` has no `getrandom`, so the crate still draws no randomness.

## Format

`Artifact::CURRENT_VERSION` is 110. Codes 24 `x25519_public_key`, 25 `x25519`, 26 `hkdf_sha256` and 27 `argon2id` have first format 110 (`CryptoFunction::SYNC_FIRST_FORMAT`, "The first artifact format with X25519, HKDF and Argon2id"). Codes 0 to 23 keep their formats. `language/artifact-format.md`, `docs/reference.md` and `docs/compatibility-and-migrations.md` say 110. The frozen self-hosted compiler's builtin catalog is not changed, as at format 107; the natives are in `language/builtin-signatures.json`.

## Notes

- RFC 7748 §5.2's second vector: every value was checked against the RFC text (rfc-editor.org), not recalled.
- RFC 9106 §5.3 uses a secret and associated data, which `crypto_argon2id` does not take; the Rust function `argon2id_keyed` checks the RFC vector, and `argon2id` is that function with both empty (A11). At the Guion level the Argon2id values come from the reference `argon2` CLI, and the small one also from OpenSSL 4.1.1's `ARGON2ID` KDF.
- Argon2id runs on one thread whatever `lanes` is.
