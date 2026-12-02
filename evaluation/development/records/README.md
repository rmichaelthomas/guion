# Records in machine code

`utc_datetime` (std:time) turns an `Instant` into a `LocalDateTime`: one record in, one record
out, seven Int fields, about forty integer operations. This kit times it 1,000,000 times from two
kinds of caller, with CPython's `datetime` for reference. Run with
`python3 run.py [trials] [output.json]`.

## Lanes

- `vm_caller.gu`: the loop is in `main`, which stays on the interpreter (it pushes onto a list), so
  every call crosses from the interpreter into machine code. This is the cost of the boundary:
  building the argument record, entering machine code, reading the result record back.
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
