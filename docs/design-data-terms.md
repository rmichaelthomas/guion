# Design: data terms

Status: built. All six phases are implemented, each with tests: terms and checking, signed
results and diff, labels and flow analysis (artifact format 106), Cutter catalogs and declared
surfaces, the browser page, and explain with the terms form. How to use it is in
[terms.md](terms.md). Notes on where the build settled a detail are at the end.

## The idea in one paragraph

Whoever owns some data should be able to say where it may go, in a file they control, and get a
plain answer about whether a piece of software respects that. The program's author cannot widen
those rules: they live in `terms.toml`, apart from the program's `guion.toml`. A program says which
of its data a rule is about by labelling record fields. The checker compares the rules with what
the software can do and gives every place data can go exactly one outcome: forbidden, permitted,
not covered, or cannot tell. It never hides what it does not know: a computed target, a flow only
stated by someone, or a kind of effect with no Guion counterpart is `cannot_tell`, with the reason.

## The parts

- **One checker.** Every decision (reading terms, matching rules, outcomes, rendering, canonical
  bytes, diff, Cutter conversion, explain) lives in `packages/terms`, a Guion package with an
  empty `[capabilities]` table. Every entry takes and returns text. The command line compiles it
  once per process and runs it under `PortableHost`; the site ships it compiled (`terms.gub`) and
  runs it on the browser VM. Rust only reads the files named, works out a program's surface, and
  signs.
- **Surfaces.** What the checker reads about a system is a surface (format 1): a subject and a list
  of flows, each a label (or none), a sink (kind, target, computed), a confidence (`proven`,
  `possible`, `declared`), the function path and a position. Three producers write it: Guion's
  flow analysis, the Cutter conversion, and a person (a declared surface).
- **Labels and flows.** `label NAME` and `field: Type labelled NAME` (artifact format 106) mark
  data. `crates/cli/src/flows.rs` interprets each function's bytecode abstractly, tracking which
  labels each stack slot and local can hold, with call summaries iterated to a fixed point and
  every unknown instruction joining its operands, so a label is never lost. Stack effects come from
  the verifier (`guion_vm_core::stack_shapes`), so the analysis cannot disagree with the VM about
  what an instruction pops and pushes.
- **Results.** A result names the terms (owner, version, digest), the subject and the surface
  digest, and lists every finding. `--sign` signs the package's canonical bytes of the result with
  Ed25519; `verify` and `diff` read the same canonical bytes.

## Outcomes

For each flow, in order:

1. a declared flow is `cannot_tell` (reason `declared`), and an unmapped kind is `cannot_tell`
   (reason `unmapped`);
2. a `forbid` that matches gives `forbidden`; one that might match gives `cannot_tell`;
3. a `permit` that matches gives `permitted`; one that might match gives `cannot_tell`;
4. labelled data, or a flow of a kind that a rule about `"*"` names, is `not_covered`: labelled
   data is refused unless permitted;
5. anything else is `permitted` (reason `no_rule`).

A rule *might* match when the flow carries no label and the rule is about one label (unless the
surface says its labels were tracked), or when the rule names a target and the flow's target is
computed.

## Where the build settled details

- **Artifact format 106, not 77.** The format had reached 105 on `main` when this was built.
  Format 106 writes each record field's labels after its type; formats 14 to 105 are read with no
  labels.
- **No seed regeneration.** The self-hosted compiler is frozen (out of the build, tests and
  releases), so its seed was not regenerated; it does not read labels.
- **`ring` for signing.** Signing uses `ring`'s Ed25519, already a dependency of the CLI.
- **Names kept from the design:** `terms.toml` format 1 and its keys, surface format 1,
  `guion inspect --flows`, `[systems.NAME]` tables, `cutter_to_surface`, `explain`, the four
  outcomes and the reasons `computed`, `unlabelled`, `declared`, `unmapped`, `no_rule`.
- **Added:** `subject.labels_tracked` in a surface (a Guion analysis of a labelling program sets
  it, and then a `data: null` flow carries no labelled data), an optional `origins` list on a flow
  (where each label was read), `guion terms explain`, `guion terms key`, and the package entry
  `form_kinds`, which gives the site's form its list of places.
- **Every operand of an effect counts as data**, the target included, rather than a per-instruction
  table of which operands are data. It reports a labelled value used to build a URL, and never
  misses a data operand an instruction table might have left out. Targets are read from the
  builtin's argument order, and a URL target is reduced to its host as `inspect --grants` does.
- **Cutter labelling is one step:** a card is labelled when it is listed or one of its relative
  imports resolves to a listed file, as the design said; labels do not travel further along
  imports. A listed file that is not in the catalog, or a system the terms do not name, is an error
  rather than an empty result.
- **Exit codes.** 1 means the check found something (forbidden, not covered, `--strict` and cannot
  tell, a widening diff, a signature that does not verify). Every error, a usage mistake included,
  exits 2.
- **Step budget.** One call may run 4,000,000,000 instructions on the command line. A 2,000-card
  catalog converts in about 6.2 million and checks in about 8.0 million; a check of 2,000 flows
  takes about 3.3 million. The browser allows 50,000,000 per call and 1,000,000 bytes per file.

## Not in this build

Conditions such as consent, wildcard targets, signing in the browser, and flow analysis of
TypeScript are listed in [known-issues.md](known-issues.md).

Runtime enforcement of labels was on this list until 2026-12-26, when `guion run --terms` was built.
The choices made for it:

- **One set of rules for what a value carries.** `guion_vm_core::labels` holds what each instruction
  does with labels, which effects it has and which operand is the target. The flow analysis and the
  run both use it, so a run refuses only what the analysis reports. A new instruction fails
  `crates/vm-core/tests/labels_cover_every_op.rs` until someone has looked at it.
- **Terms are read in one place.** `rules_json` of `packages/terms` turns valid terms into a list,
  and Rust matches the list. 2,943 cases run through both.
- **Labels are kept beside values, not in them.** A frame has a second stack of label numbers, and
  the interpreter's loop is compiled twice, with and without it, so a run without terms has no
  test for them.
- **A refusal ends the run.** It is not an error value, because a program that could catch it could
  go on and try another way.
- **An error text kept as a value is withheld whenever it is labelled**, whatever the rules say about
  standard error, because the program may send that value anywhere.
- **A target made from labelled data is not named** in a refusal, a question for a grant, or a run's
  list of effects.
- **No check after a redirect.** The HTTP client refuses every redirect to another origin before it
  sends anything, so the host the rules were asked about is the only one that receives data.
- **`guion terms rules FILE`** prints the list, so an embedding application needs no reader of terms.
