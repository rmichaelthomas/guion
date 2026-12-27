# Data labels while a program runs: verification

Written by `scripts/verify-labels-at-run-time.sh` on 2026-12-26, at fbc1b136 on `feat/labels-at-run-time`. `main` was at `20b61c0c` when the work began: `9da94b3`, which the build named, and the page and text-diff libraries merged on top of it.

Machine: Apple M1 Pro, 16 GB, macOS 27.0.1. The speeds before any change are in [labels-benchmarks-pre.md](labels-benchmarks-pre.md). The rows below compare that build with this one, run in turn on the same machine.

| Id | Check | Result |
|---|---|---|
| T1 | never less than the static check: each place a run refused is one `guion terms check` had reported, and a program it reported nothing about was not refused (programs: 300; refused: 67; not reported: 0) | PASS |
| T2 | it really stops: output, error output, files, folders, HTTP, sockets, commands, databases, workers, the environment and Python, each permitted, forbidden and covered by no rule; the refused file, server, socket and command received no byte | PASS |
| T3 | host functions, and labels an application gives its arguments and gets with the result | PASS |
| T4 | leaks: generated programs, each run twice over different labelled data with everything refused, gave the same output, errors, files and denials (programs: 2000; stopped: 410; differ: 0) | PASS |
| T5 | every road from a labelled field to print is stopped, and the same roads without a label are not | PASS |
| T6 | completeness: every instruction and every named host function has been looked at for labels; every effect kind has a test that refuses it | PASS |
| T7 | one reading of the terms: the package and the runtime decide the same (cases: 2943; differ: 0) | PASS |
| T8 | the text of an error, a TaskError, the denials and the --json report hold no labelled data; the error keeps its code and position | PASS |
| T9 | a program cannot catch a refusal, and neither it nor its guion.toml can give terms; --record with --terms is refused for a labelled program; guion test --terms | PASS |
| T10 | a file is one file by any spelling or link, and a redirect carries nothing to another host | PASS |
| T11 | without terms, labels change nothing in either tier | PASS |
| T12 | guion terms check, validate, explain and inspect --flows print the same bytes as before on every fixture and example (89 outputs) | PASS |
| T13 | guion fmt --check and guion lint on the labelled program and the terms package; the package's own tests | PASS |
| L1.1 | richards, interpreter, no terms: 47.64 ms against 46.67 ms before (+2.1%, allowance 5%) | PASS |
| L1.2 | nbody, interpreter, no terms: 258.88 ms against 257.92 ms before (+0.4%, allowance 5%) | PASS |
| L1.3 | mandelbrot, interpreter, no terms: 15.52 ms against 15.50 ms before (+0.1%, allowance 5%) | PASS |
| L1.4 | text_processing, interpreter, no terms: 29.50 ms against 30.66 ms before (-3.8%, allowance 5%) | PASS |
| L1.5 | parallel_cpu, interpreter, no terms: 1.10 ms against 1.08 ms before (+1.9%, allowance 5%) | PASS |
| L2.1 | labelled, interpreter, no terms: 339.91 ms against 336.42 ms before (+1.0%, allowance 5%) | PASS |
| L1.6 | unlabelled, interpreter, no terms: 338.10 ms against 342.51 ms before (-1.3%, allowance 5%) | PASS |
| L1.7 | richards, machine code, no terms: 47.13 ms against 45.58 ms before (+3.4%, allowance 5%) | PASS |
| L1.8 | nbody, machine code, no terms: 15.11 ms against 15.00 ms before (+0.7%, allowance 5%) | PASS |
| L1.9 | mandelbrot, machine code, no terms: 2.25 ms against 2.25 ms before (+0.0%, allowance 5%) | PASS |
| L1.10 | text_processing, machine code, no terms: 35.27 ms against 35.61 ms before (-0.9%, allowance 5%) | PASS |
| L1.11 | parallel_cpu, machine code, no terms: 0.16 ms against 0.16 ms before (-0.3%, allowance 5%) | PASS |
| L2.2 | labelled, machine code, no terms: 297.46 ms against 302.81 ms before (-1.8%, allowance 5%) | PASS |
| L1.12 | unlabelled, machine code, no terms: 301.74 ms against 302.04 ms before (-0.1%, allowance 5%) | PASS |
| L3.1 | labelled, under terms: 580.4 ms against 339.9 ms in the interpreter without (1.71x, goal under 2x) | PASS |
| M1 | scripts/pre-merge-check.sh speed | PASS |
| M2 | scripts/verify-data-terms.sh (its workspace tests and clippy are in M1) | PASS |
| M3 | scripts/verify-vm-size.sh check | PASS |

Not run: nothing.

## Choices made while building

Each was left open by the design and can be struck.

- **Redirects.** The HTTP client already refuses a redirect to another origin before it sends anything, so there is no second gate after a redirect. A test starts a second server and finds that it receives no byte (T10).
- **An error a program turns into a value** (`TaskError`) has its text withheld whenever it is labelled, whatever the rules say about standard error, because the program may send that value anywhere.
- **A target worked out from labelled data is not named** in a refusal, a question for a grant, or a run's list of effects, where it reads `(withheld)`.
- **The text of a runtime error whose contents the flow analysis does not know** is withheld when anything the instruction took was labelled. It is not counted as a refusal, because `terms check` does not report it.
- **Paths** compare without the parts that change nothing (`./report.csv` is `report.csv`), in `terms check` too, so that both decide alike. No existing fixture or example gives another answer.
- **`guion terms rules FILE`** prints the rules as the runtime takes them, so an application that embeds Guion needs no reader of terms.
- **`--record`** is refused only for a program that labels data; `--replay` is allowed, and the replayed run is held to the terms.
- **A run can be stricter than the static check in two cases**, where only the run can know: a path that leads through a symbolic link to a file a rule names, and labels an application gives its arguments.
- **The browser VM does not enforce terms.** Nothing in a browser runs a program under them.
