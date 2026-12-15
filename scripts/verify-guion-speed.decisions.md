# std:decimal, std:formula and std:merge: faster, with identical results

This report checks that the three modules give exactly the answers they gave at the merge base, and
measures how much faster they are. `scripts/verify-guion-speed.sh` writes it; every row is a command.

## What changed

| Where | Change |
|---|---|
| `crates/model` (`BigInt`) | Addition, subtraction and multiplication of values up to 38 digits run on 128-bit integers; longer products on base-10^9 limbs; division on 128-bit integers, by splitting digits for a power of ten, or by Knuth's algorithm D on base-10^9 limbs, in place of digit-by-digit loops. The old digit algorithms stay as the tests' reference (A6). |
| `crates/vm-core` (register form) | `Int` arithmetic and comparison with an operand or result beyond 64 bits is done in the register form with the stack interpreter's own arithmetic, instead of leaving the register form; anything that would be refused (a zero divisor, a result over the digit limit) still leaves it, so the stack interpreter reports it as before. No new instruction. |
| `std:decimal` | `decimal_add`, `decimal_sub` and `decimal_mul` return a result that is already within 34 digits and range and has no trailing zero without the general rounding step. |
| `std:formula` | `AVERAGE`, `COUNT`, `MAX` and `MIN` take one pass over a range of plain numbers, as `SUM` already did, and fall back to the general path for anything else (errors, money, text, overflow past 18 digits). Arithmetic on two numbers past the inline path calls `std:decimal` directly. `fv_equal` compares numbers with equal exponents by coefficient. |
| `std:merge` | The sequence's indexes: the maps of runs, places and children are sharded two levels deep (32 × 32), so that an update copies two short lists and one small map; a run's offsets with explicit children and an origin's piece starts are sorted chunks searched by halving; a block is found by its id through a position list instead of a scan; each block keeps its pieces' starts so a piece is found with `list_index_of`; an insert into the middle of a piece copies the block list once instead of three times. |

## Decisions

| Question | Decision | Why |
|---|---|---|
| `Fugue`'s fields | Their types changed and a `positions` field was added. G3 checks every other public function and record of the three modules unchanged. | The record is public only so that other modules can name its type; its fields are undocumented (docs/reference.md describes the `fugue_` functions only) and nothing outside `std:merge` reads them. Snapshots, the format other programs see, are byte-identical (C2 to C4). |
| Identity of merge results | Compared through SHA-256 digests of each snapshot and of the slices, per seed. | The full snapshots of 1,000 histories exceed `guion run`'s output limit; equal digests mean equal bytes. |
| "Before" figures | The speed example is built from a checkout of the merge base with the same example file, so both the runtime and the library are the old ones. | A run of the new runtime with the old library would credit the old library with the new runtime's gains. |
| Downstream targets | The targets set for this build on an iPhone 14 Pro for one embedding application (an edit with 10,000 dependent formulas under 70 ms, opening a 100,000-cell sheet under 1.5 s, 100 batches of 100 scattered single-character inserts into 100,000 characters under 1.5 s) were checked on the Mac through that application's own benchmark, outside this repository. The first two were not reached (about 10% and 4% faster than before on the Mac); the third was (1.2 s on the Mac, from about 1.85 s). This change is merged as a speed improvement with identical results; it does not claim the first two targets. | Most of the time in those two is the application's own code and the cost of a guest call in the interpreter, which this change does not touch. |
