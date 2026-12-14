# Records in machine code

`utc_datetime` (std:time) turns an `Instant` into a `LocalDateTime`: one record in, one record
out, seven Int fields, about forty integer operations. This kit times it 1,000,000 times from two
kinds of caller, with CPython's `datetime` for reference. Run with
`python3 run.py [trials] [output.json]`.

## Lanes

- `vm_caller.gu`: the loop is in `main`, which stayed on the interpreter (it pushes onto a list), so
  every call crossed from the interpreter into machine code. This is the cost of the boundary:
  building the argument record, entering machine code, reading the result record back. Since
  `results_s6b.json`, `main` has machine code too (a push onto a list does), so the lane no longer
  crosses the boundary; see the results below.
- `native_caller.gu`: the loop and the call are both machine code. No boundary is crossed.
- `python_caller.py`: CPython `datetime(1970, 1, 1) + timedelta(microseconds=...)` and the same
  seven fields. It builds no record of its own, so it is a reference, not a like-for-like lane.

All three print the same checksum; the run stops if they differ. Machine code is confirmed with
`guion inspect --speed --json` on a scratch copy: `utc_datetime`, `main` and `run` all report
`machine code`.

## Protocol

Each trial runs every lane once, and the same programs with 1 iteration (a startup baseline), in a
shuffled order (seed 2026), as `guion run --no-cache` (compilation included) or `python3 -I`.
`ns per call` is (median full run - median baseline run) / 1,000,000. Apple M1 Pro, 16 GB.

## Results

ns per call, median of 9 trials. The stage files hold the full samples.

| Stage | VM caller | Native caller | CPython datetime |
|---|---|---|---|
| Before (`results_stage0.json`) | 726 | 87 | 642 |
| 1: fast boundary for records of scalars (`results_stage1.json`) | 535 | 86 | 662 |
| 3: records inside Option and Result (`results_stage3.json`) | 534 | 86 | 638 |
| Pushes onto a list in machine code (`results_s6b.json`) | 135 | 87 | 669 |
| Remaining machine-code rows (`results_s6c.json`), no change to this kit's path | 134 | 88 | 660 |
| Remaining edges (`results_s7.json`), no change to this kit's path | 137 | 89 | 658 |

In `results_s6b.json` the VM-caller lane's `main` runs in machine code (`guion inspect --speed`
named it `unsupported_types_or_control_flow` at its `list_push` before), so it no longer measures
the boundary: its 135 ns is the loop, the call and one `list_push` per iteration, all in machine
code. The rows above it are the boundary's cost.

`utc_datetime` neither makes nor reads an Option or Result, so stage 3 leaves its numbers where
stage 1 put them. What stage 3 changes is a function that returns `Some(record)` or `Ok(record)`:
before it left machine code at the constructor and finished in the interpreter; now it runs
start to finish in machine code. A one-off loop of 1,000,000 calls to such a function from machine
code (`find(i)` returning `Option[P]`, read with `match`) ran in 0.17 s end to end, about 160 ns
per iteration, with no exits to the interpreter.

## Where the rest of the VM-caller time goes

The 535 ns from an interpreter caller is the interpreter's own work around the call (about 30
instructions in the loop body, building the `Instant`, and seven field reads of the result with
their clone charges) plus the entry into machine code. A scalar-only function of similar weight
called the same way costs about 250 ns per iteration, so the record boundary is now roughly half
of what is left. The native-caller lane never crosses the boundary and is unchanged at about
86 ns per iteration including the loop and the seven field reads.
