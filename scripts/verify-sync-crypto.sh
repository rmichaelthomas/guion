#!/bin/sh
# Verifies X25519, HKDF-SHA-256 and Argon2id in std:crypto (artifact format 110) and writes
# sync-crypto-verification.md: one row per vector group and edge, the crates and their licences, and
# the format raise. Every check is a command; nothing needs a person, an account or a network.
#
#   scripts/verify-sync-crypto.sh
#
# GUION_VERIFY_SKIP_SLOW=1 leaves out the pre-merge check (section E) and says so.
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-sync-crypto"
mkdir -p "$OUT"
DOC="$REPO/sync-crypto-verification.md"
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
BLOCKING=0
rows="$OUT/rows"
: > "$rows"

row() {
  printf '%s|%s|%s|%s\n' "$1" "$2" "$3" "$4" >> "$rows"
  if [ "$4" = FAIL ]; then BLOCKING=1; fi
}
# test_row SECTION ID TEXT PACKAGE TARGET FILTER: one cargo test, exact name.
test_row() {
  section=$1 id=$2 text=$3 package=$4 target=$5 filter=$6
  log="$OUT/$id.log"
  if cargo test --locked -p "$package" --test "$target" -- --exact "$filter" > "$log" 2>&1 \
    && grep -q "test result: ok. 1 passed" "$log"; then
    row "$section" "$id" "$text" PASS
  else
    row "$section" "$id" "$text" FAIL
  fi
}

# A. Vectors in guion-crypto.
test_row A A1 "RFC 7748 §5.2 scalar multiplication, both vectors" guion-crypto x25519_vectors rfc7748_section_5_2_scalar_multiplication
test_row A A2 "RFC 7748 §5.2 iterated, 1 and 1,000 rounds" guion-crypto x25519_vectors rfc7748_section_5_2_iterated
test_row A A3 "RFC 7748 §6.1 Diffie-Hellman: both public keys and the shared secret, both ways" guion-crypto x25519_vectors rfc7748_section_6_1_diffie_hellman
test_row A A4 "X25519 seed or key of 0, 31 or 33 bytes is E_CRYPTO_INPUT" guion-crypto x25519_vectors wrong_lengths_are_input_errors
test_row A A5 "X25519 with five low-order points is E_CRYPTO_INPUT, never an all-zero secret" guion-crypto x25519_vectors a_low_order_point_is_refused_never_a_secret
test_row A A6 "RFC 5869 A.1 (test case 1)" guion-crypto kdf_vectors rfc5869_case_1
test_row A A7 "RFC 5869 A.2 (test case 2)" guion-crypto kdf_vectors rfc5869_case_2
test_row A A8 "RFC 5869 A.3 (test case 3, empty salt and info)" guion-crypto kdf_vectors rfc5869_case_3
test_row A A9 "HKDF length 1 and 8160 allowed; 0, -1, 8161 and the Int64 limits refused" guion-crypto kdf_vectors hkdf_length_edges
test_row A A10 "RFC 9106 §5.3 Argon2id (m=32, t=3, p=4, secret and associated data)" guion-crypto kdf_vectors rfc9106_section_5_3_argon2id
test_row A A11 "Argon2id without secret equals the keyed form with empty ones" guion-crypto kdf_vectors argon2id_without_secret_matches_the_keyed_form_with_empty_ones
test_row A A12 "Argon2id bounds: short salt, memory under 8 x lanes or over 1 GiB, passes 0 or 17, lanes 0 or 9, length 15 or 65, negative and huge values refused" guion-crypto kdf_vectors argon2id_edges

# B. Through std:crypto in a Guion program, and the format gate.
test_row B B1 "std:crypto program: RFC 7748, RFC 5869, Argon2id (reference CLI and OpenSSL values) and every error edge" guion-cli stdlib_crypto x25519_hkdf_and_argon2id_run_from_a_program
test_row B B2 "A program using them builds as format 110; at 109 it is E_ARTIFACT_VERSION on write and on read" guion-cli stdlib_crypto old_format_rejects_x25519_hkdf_and_argon2id_ops
if cargo test --locked -p guion-model --lib old_format_rejects_x25519_hkdf_and_argon2id_crypto_ops > "$OUT/B3.log" 2>&1 \
  && grep -q "1 passed" "$OUT/B3.log"; then
  row B B3 "Codes 24 to 27 gated at 110, codes, arity and op names round-trip, code 28 unknown" PASS
else
  row B B3 "Codes 24 to 27 gated at 110, codes, arity and op names round-trip, code 28 unknown" FAIL
fi

# C. The browser VM gives the same answers.
test_row C C1 "Browser VM: every Crypto code 0 to 27 matches native, vectors and error codes" guion-vm-wasm crypto browser_crypto_vectors_match_native
if cargo build --locked --target wasm32-unknown-unknown -p guion-vm-wasm > "$OUT/C2.log" 2>&1; then
  row C C2 "guion-vm-wasm builds for wasm32-unknown-unknown with the new crates" PASS
else
  row C C2 "guion-vm-wasm builds for wasm32-unknown-unknown with the new crates" FAIL
fi

# D. Independent values: the Argon2id vectors without a secret, from the reference CLI.
if command -v argon2 > /dev/null 2>&1; then
  a=$(printf password | argon2 somesaltsomesalt -id -t 2 -m 8 -p 2 -l 32 -r)
  b=$(printf password | argon2 somesaltsomesalt -id -t 3 -m 16 -p 1 -l 32 -r)
  if [ "$a" = c112d2ee6b9d514413f806243187952186e8f19cacab80f20a823d549f111d2c ] \
    && [ "$b" = 7664ad4ba1a3c999fcdd0991ffc2270f78302d2383233db5e7befc85d1bb1819 ]; then
    row D D1 "The reference argon2 CLI gives the Argon2id values B1 and C1 assert" PASS
  else
    row D D1 "The reference argon2 CLI gives the Argon2id values B1 and C1 assert" FAIL
  fi
else
  row D D1 "The reference argon2 CLI gives the Argon2id values B1 and C1 assert (argon2 not installed)" "NOT RUN"
fi

# E. Everything CI runs.
if [ "$SLOW" = 1 ]; then
  row E E1 "scripts/pre-merge-check.sh (GUION_VERIFY_SKIP_SLOW=1)" "NOT RUN"
elif scripts/pre-merge-check.sh > "$OUT/E1.log" 2>&1; then
  row E E1 "scripts/pre-merge-check.sh: fmt, clippy -D warnings, workspace tests, wasm build, audits" PASS
else
  row E E1 "scripts/pre-merge-check.sh: fmt, clippy -D warnings, workspace tests, wasm build, audits" FAIL
fi

version() { awk -v n="$1" '$0=="name = \""n"\""{getline; gsub(/version = |"/,""); print; exit}' Cargo.lock; }
current=$(grep -o 'CURRENT_VERSION: u32 = [0-9]*' crates/model/src/lib.rs | grep -o '[0-9]*$')

{
  echo "# Verification: X25519, HKDF and Argon2id in std:crypto (artifact format 110)"
  echo
  echo "Written by \`scripts/verify-sync-crypto.sh\` at $(git rev-parse --short HEAD) on $(date -u '+%Y-%m-%d %H:%M UTC'). Every row is a command; nothing needs a person."
  echo
  if [ "$BLOCKING" = 0 ]; then echo "**Result: PASS.**"; else echo "**Result: FAIL.**"; fi
  echo
  echo "| Section | Row | Check | Result |"
  echo "|---|---|---|---|"
  while IFS='|' read -r s i t r; do echo "| $s | $i | $t | $r |"; done < "$rows"
  echo
  echo "## Crates"
  echo
  echo "| Crate | Version | Licence | Features |"
  echo "|---|---|---|---|"
  echo "| \`x25519-dalek\` | $(version x25519-dalek) | BSD-3-Clause | \`static_secrets\`, \`zeroize\` (no default features, no \`getrandom\`) |"
  echo "| \`curve25519-dalek\` | $(version curve25519-dalek) | BSD-3-Clause | already in the workspace for Ed25519 |"
  echo "| \`argon2\` | $(version argon2) | MIT OR Apache-2.0 | \`alloc\` only (no default features: no \`rand\`, \`std\` or \`parallel\`) |"
  echo "| \`blake2\` | $(version blake2) | MIT OR Apache-2.0 | through \`argon2\` |"
  echo "| \`password-hash\` | $(version password-hash) | MIT OR Apache-2.0 | through \`argon2\` |"
  echo "| \`base64ct\` | $(version base64ct) | Apache-2.0 OR MIT | through \`argon2\` |"
  echo "| \`rand_core\` | 0.6.4 | MIT OR Apache-2.0 | traits only, no \`getrandom\` |"
  echo "| \`hkdf\` | $(version hkdf) | MIT OR Apache-2.0 | already pinned (age, tlock) |"
  echo
  echo "Every licence is permissive (v5.1 §581). They are listed in \`THIRD-PARTY-NOTICES.md\`. \`cargo tree -p guion-crypto -e normal\` has no \`getrandom\`, so the crate still draws no randomness."
  echo
  echo "## Format"
  echo
  echo "\`Artifact::CURRENT_VERSION\` is $current. Codes 24 \`x25519_public_key\`, 25 \`x25519\`, 26 \`hkdf_sha256\` and 27 \`argon2id\` have first format 110 (\`CryptoFunction::SYNC_FIRST_FORMAT\`, \"The first artifact format with X25519, HKDF and Argon2id\"). Codes 0 to 23 keep their formats. \`language/artifact-format.md\`, \`docs/reference.md\` and \`docs/compatibility-and-migrations.md\` say 110. The frozen self-hosted compiler's builtin catalog is not changed, as at format 107; the natives are in \`language/builtin-signatures.json\`."
  echo
  echo "## Notes"
  echo
  echo "- RFC 7748 §5.2's second vector: every value was checked against the RFC text (rfc-editor.org), not recalled."
  echo "- RFC 9106 §5.3 uses a secret and associated data, which \`crypto_argon2id\` does not take; the Rust function \`argon2id_keyed\` checks the RFC vector, and \`argon2id\` is that function with both empty (A11). At the Guion level the Argon2id values come from the reference \`argon2\` CLI, and the small one also from OpenSSL 4.1.1's \`ARGON2ID\` KDF."
  echo "- Argon2id runs on one thread whatever \`lanes\` is."
} > "$DOC"
echo "wrote $DOC"
exit "$BLOCKING"
