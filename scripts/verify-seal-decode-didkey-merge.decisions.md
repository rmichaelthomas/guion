# Verification: sealing, strict DAG-CBOR decoding, base58btc/multibase/did:key, and std:merge (artifact format 107)

Every check below is a command; nothing needs a person, an account or a network service other than a
package registry for the independent DAG-CBOR decoder (B2).

## Decisions

The prompt marked its design choices **[Claude's choice]**. Every one was kept except where this table
says otherwise. None has been reviewed by the owner.

| Decision | Kept or changed | Why |
|---|---|---|
| Sealed layout `0x01 ‖ nonce ‖ ciphertext ‖ tag`, version byte, error codes, nonce as an operand | Kept | — |
| Operand order of codes 21 and 22 | Kept | The `vm-core` convention (pop in reverse push order) gives the order the prompt wrote. |
| `dagcbor_decode` refuses any map with a `"/"` key (rule 10) | Kept | Documented as a limitation in the reference and the artifact format. |
| base58btc, multibase and did:key written in Guion in `std:encoding`; base32 lower and varints moved there from `beacons` | Kept | `beacons`' multiformats module `pub import`s `std:encoding`, so its users are unchanged. |
| `std:merge` written in Guion, no natives | Kept | The speed gate (E1) passes in both modes after the runtime fixes below; nothing moved to Rust. |
| `E_HLC_COUNTER` at 2^32; content length in scalars must equal `length` (`E_MERGE_RUN`) | Kept | — |
| Speed thresholds (E) | Kept | p99 under 2 ms for a keystroke insert and for `fugue_index_of`. |
| Error codes | Added `E_MERGE_INDEX` | The prompt's list has no code for an index or range outside the visible sequence (`fugue_insert_at`, `fugue_remove_at`, `fugue_id_at`); reusing `E_MERGE_RUN` would mix a caller's bad index with a malformed op. |
| `ElementId` under the root | Root takes only `"R"` children | Algorithm 1 places a local insert at index 0 as the root's right child; an `"L"` child of the root never arises from it, so a remote op that names one is `E_MERGE_RUN`. |
| `language/self_host/builtin_catalog.gu` lists the three natives (§7) | Not changed | The self-hosted compiler is frozen (history only, outside the build and tests); the Rust compiler reads `language/builtin-signatures.json`, which lists them. |
| One commit per phase | Phases 1 and 2 share a commit | Both add `Crypto` codes in the same format, and invariant 1 wants `CURRENT_VERSION` 107 in the commit that first emits any of them. |
| `did:key` vectors | Identifier vectors only | The W3C did:key v0.9 Ed25519 test vectors give the identifier and the public key; both directions are tested, and a sign/verify round trip goes through `did_key_ed25519_public_key`. |

## Changes outside the prompt's file list, and why

Gate E failed at first: an insert took 11 ms (p99 14 ms) through `Instance::invoke`, and machine code
was slower than the interpreter. None of the time was in `std:merge`:

1. `invoke` checked its argument in full on every call (type, limits and an allocation charge, each a
   walk over the 100,000-element state), so an empty call cost 11 ms. An instance now keeps its last
   four results and does not walk an argument that is one of them, passed back as the same type: it
   checked that value when it made it, and its reference keeps it from changing in place. Anything
   else is still checked in full.
2. Inside the VM, reading a record field, returning a record and storing a list or map into another
   value walked the whole value to check it. The verifier has typed every value and each value was
   checked where it was made, so these now check shape and size (`value_matches_shallow`,
   `stored_limit_error`). Operation results, host results and `invoke` arguments keep the full walk.
3. Machine code holds a list as a block of words, so it rebuilt a list of records on every read of a
   record field holding one. A function that reads such a field is now left to the interpreter;
   lists of records a function builds and works on itself stay in machine code. Record definitions are also looked up through
   a table built once per artifact instead of by name each time.
