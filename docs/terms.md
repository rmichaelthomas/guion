# Data terms

Data terms are rules written by whoever owns some data, saying where that data may and may not
go. `guion terms check` compares them with what a program can do and gives one outcome for each
place data can go. The program's author cannot widen the terms: they belong to the data owner and
live in their own file, `terms.toml`, apart from the program's `guion.toml`.

The checking is done by `packages/terms`, a Guion package with no capabilities: it cannot read
files, reach the network or read the clock. The command line and the browser page run the same
compiled package. Rust only reads the files you name, works out what a program can do, and signs.
The design is in [design-data-terms.md](design-data-terms.md).

## Writing terms

```toml
[terms]
format = 1
owner = "Riverside Youth League"
version = 3
summary = "How youth participant records may be used."

[[permit]]
data = "youth_record"
to = { kind = "network.http", host = "records.example.org" }
because = "The system of record we chose."

[[forbid]]
data = "youth_record"
to = { kind = "python.opaque" }
because = "No youth data goes to outside AI or analysis code."

[[forbid]]
data = "*"
to = { kind = "output.stderr" }
because = "Nothing we hold lands in error logs."
```

- `[terms]` needs `format = 1`, `owner` and a whole-number `version` (raise it each time the terms
  change); `summary` is optional.
- Each `[[permit]]` and `[[forbid]]` names `data`, `to` and `because`. Nothing else is allowed in
  a rule: conditions such as consent are not part of format 1.
- `data` is a label name (lowercase letters, digits and underscores, as declared in a program
  with `label`) or `"*"` for any data, labelled or not.
- `to.kind` is one of the effect strings `guion inspect` reports: `clock.read`, `clock.sleep`,
  `concurrency.parallel`, `filesystem.read`, `filesystem.write`, `host.call`, `network.http`,
  `network.socket`, `output.stderr`, `output.write`, `process.arguments`,
  `process.environment`, `process.signals`, `process.spawn`, `process.stdin`, `python.opaque`.
- `to.host` (for `network.http` and `network.socket`), `to.path` (for `filesystem.read` and
  `filesystem.write`) and `to.command` (for `process.spawn`) narrow a rule to one exact target.
  Left out, the rule covers every target of that kind. Hosts compare lowercased with a trailing
  dot trimmed, and a scheme, port, path or query written around a host is ignored. Paths compare
  without the parts that change nothing, so `./report.csv` is `report.csv`. Wildcards
  such as `*.example.org` are not part of format 1.
- `because` is required, in words the people the data is about would understand.
- A `forbid` beats a `permit`. A `permit` and a `forbid` with the same `data` and the same `to`
  are a conflict, and the file is refused.

`guion terms validate FILE` checks a terms file on its own. Every problem names its line, says
what to write instead, and ends "Terms belong to the data owner; a program cannot change them."

| Code | Meaning |
|---|---|
| `E_TERMS_PARSE` | the file is not valid TOML |
| `E_TERMS_FORMAT` | not format 1, a missing `[terms]` field, an unknown key, a malformed rule or `[systems]` table, or a wildcard target |
| `E_TERMS_UNKNOWN_KIND` | `to.kind` is not an effect string Guion reports |
| `E_TERMS_MISSING_BECAUSE` | a rule gives no reason |
| `E_TERMS_CONFLICT` | a `permit` and a `forbid` name the same data and target |
| `E_SURFACE_FORMAT` | a surface file is not surface format 1 |
| `E_RESULT_FORMAT` | a file given to `diff` or `verify` is not a result (or not a signed one) |

## Checking

```sh
guion terms check --terms terms.toml src/main.gu        # a Guion program or project
guion terms check --terms terms.toml --surface s.json   # a surface written elsewhere
guion terms check --terms terms.toml --cutter .cutter/catalog.json --system records_app
```

Add `--json` for the result as JSON, and `--strict` to fail on `cannot_tell` as well. The
command exits 1 when anything is `forbidden` or `not_covered` (and, with `--strict`, when
anything is `cannot_tell`), 2 when the terms or the surface are invalid or the command cannot run
(a usage mistake, a file it cannot read), and 0 otherwise. Every `guion terms` command exits 2 on
an error, so a script can tell a refusal from a mistake.

Each place data can go is a *flow*, and each flow gets exactly one outcome:

| Outcome | When |
|---|---|
| `forbidden` | a `forbid` matches; its `because` is shown |
| `permitted` | a `permit` matches and no `forbid` does; or the data carries no label and no rule speaks about this kind of effect |
| `not_covered` | the data carries a label (or a rule about `"*"` names this kind of effect) and no `permit` matches: labelled data is refused unless permitted |
| `cannot_tell` | what decides the outcome is not known: the target is computed while running and a rule names a target, the data carries no label and a rule is about one label, the flow is declared rather than verified, or the effect has no Guion counterpart |

The checker only says `cannot_tell` where the missing fact would change the answer. A computed
file path with no rule about files is still `permitted`, because no path could make a rule apply.

## Surfaces

What the checker reads about a system is a *surface*, one JSON shape whatever produced it:

```json
{"surface": 1,
 "subject": {"kind": "guion", "name": "src/main.gu", "digest": "sha256:…"},
 "flows": [{"data": null,
            "sink": {"kind": "network.http", "target": "api.example.com", "computed": false},
            "confidence": "proven", "path": ["main", "send_report"], "span": "src/main.gu:41:9"}]}
```

`subject.kind` is `guion`, `cutter` or `declared`; `data` is a label or `null`; `confidence` is
`proven`, `possible` or `declared`. For a Guion program that declares no labels, the surface has
one flow, carrying no label, for each effect of each function the entry point can reach, with the
literal targets `guion inspect --grants` finds and `computed: true` where a target is only known
while running.

## Cutter catalogs

For software that is not written in Guion, a [Cutter](https://github.com/rmichaelthomas/cloudflare-backward-channel)
catalog (format 2, `.cutter/catalog.json`) lists what each file of a repository can reach. The
terms say which files handle which data, in a `[systems.NAME]` table:

```toml
[systems.records_app]
youth_record = ["src/routes/participants.ts", "src/store.ts"]
```

Paths are from the repository root, as the catalog writes them. A file is labelled when it is
listed, or when one of its relative imports names a listed file (`./store.js` names `src/store.ts`,
as TypeScript resolves it; `./lib` names `src/lib/index.ts`). Every place a labelled file can reach
becomes a flow of that label; the other files give flows that carry no label. A listed file that
is not in the catalog, or a `--system` the terms do not name, is an error (exit 2).

Cutter reads files, not data, so every flow from a catalog is `possible` and the report says the
data "may reach" a place, never that it goes there. Cutter's kinds become Guion's:

| Cutter | Guion |
|---|---|
| `ask`, `fetch` | `network.http` (the URL's host is compared) |
| `socket` | `network.socket` |
| `read`, `write` | `filesystem.read`, `filesystem.write` |
| `show` | `output.write`, or `output.stderr` for `stderr` |
| `clock` | `clock.read` |
| `env` | `process.environment` (`process.env:NAME` becomes `NAME`) |
| `process` | `process.spawn` |

Every other kind (`random`, the Cloudflare bindings such as `kv` and `d1`, tool and agent calls,
`unknown`) has no Guion counterpart: its flows are `unmapped`, keep the original kind
(`origin_kind`), and are always `cannot_tell`.

## Declared surfaces

When neither a Guion analysis nor a catalog is available, a system's maintainer can state what
it does. A declared surface is checked like any other, but every flow is `cannot_tell` and is shown
as "stated by NAME, not verified": the checker cannot confirm a statement. Start from this:

```json
{"surface": 1,
 "subject": {"kind": "declared", "name": "the records team", "digest": "sha256:0"},
 "flows": [
   {"data": "youth_record",
    "sink": {"kind": "network.http", "target": "records.example.org", "computed": false},
    "confidence": "declared", "path": ["nightly export"], "span": "export runbook, step 3"},
   {"data": null,
    "sink": {"kind": "unmapped", "origin_kind": "email", "target": "", "computed": false},
    "confidence": "declared", "path": ["failure alerts"], "span": "export runbook, step 5"}
 ]}
```

Write one flow for each place the system sends data, with the label it carries (`null` when it
carries none). A kind with no Guion counterpart is `unmapped` with the name you use in
`origin_kind`.

## Labelling data

A program says which of its data a rule is about by labelling record fields:

```
label youth_record

record Participant:
    id: Text
    first_name: Text labelled youth_record
    school: Text labelled youth_record, contact
    cohort: Text
```

`label NAME` declares a label, on a top-level line of its own. A field written `labelled NAME`
(or several names, separated by commas) carries those labels. A label must be declared in the
module or come from an import: every label a module declares goes to the modules that import it,
and `pub import` passes them on. `label` and `labelled` are not reserved, so they still work as
names of variables, parameters, functions and fields. An undeclared name is `E_LABEL_UNKNOWN`;
a label declared twice in one module, or repeated on one field, is `E_LABEL_DUPLICATE`. Labels
change nothing when the program runs without terms; with them, see
[Holding a run to terms](#holding-a-run-to-terms). A program that uses them is written as artifact
format 106.

When a program labels any field, `guion terms check` analyses where each label can go:

```sh
guion inspect --flows src/main.gu          # readable
guion inspect --flows --json src/main.gu   # the surface terms check reads
```

```
flows of src/main.gu (static; labels from record fields):
  youth_record reaches network.http api.example.com
    through main > send_report, at src/main.gu:41:9
    read from Participant.first_name at src/main.gu:37:20
```

The analysis follows values through locals, calls, records, lists, maps and text built from
them: a value made from a labelled field keeps its label, whatever the instruction. It joins both
sides of every branch and runs every loop and recursive call until nothing changes, so it reports
every place a label can reach, and may report a place it cannot. Every value an effect uses counts,
the target included: a labelled school name used to build a URL is a flow of `youth_record` to
`network.http`. A call through a function value (a closure passed to `map_list`, a function stored
in a list) may run any function the program forms as a value, so what those functions reach is
`possible` (shown as "may reach") rather than `proven`. Each flow names the function path from
the entry point, the effect's position, and where the label was read (`origins`).

The message of an error goes to stderr, so a value shown in one is a flow to `output.stderr`: the
two sides of a failed `assert` of a comparison, the message of `assert(condition, message)`, and
the error that `unwrap` of an `Err` reports. A plain `assert(flag)` and `unwrap` of an empty
`Option` show no value, and neither does an `unwrap` the program has made sure of, as in the
`Ok` arm of a `match` or under `if is_ok(result):`.

A record handed on whole carries the labels of its fields, without any field being read:
`print(participant)`, `to_text(participant)`, `f"{participant}"`, a failed comparison of two
records, or writing or sending either. This holds at any depth: a record inside a record, and in a
`List`, `Map`, `Option`, `Result` or enum value. Reading one field carries that field's labels
only, and asking how long a list is, whether an `Option` has a value or a `Result` is `Ok`, or
for the keys of a map carries none of its records' labels.

Tests of results are followed through `and`, `or` and `not`: after
`if not is_ok(a) or not is_ok(b):` returns, `unwrap(a)` and `unwrap(b)` cannot show an error.
Giving the variable a new value ends this. A test kept in a `Bool` variable and branched on later
is not followed.

A labelled program's surface says `"labels_tracked": true`. There, a flow with `data: null`
carries no labelled data, so a rule about one label does not apply to it; without labels, such a
flow is `cannot_tell` under a rule about one label, because nothing says what it carries. A program
that declares no labels gets the surface described above, by construction the same bytes.

Rules about data the program does not label cannot be checked: a terms file about
`youth_record` says nothing to a program that never uses that label, and every unlabelled flow
that a rule about that label could cover is `cannot_tell` until the program labels its data.

## Holding a run to terms

```sh
guion run --terms terms.toml src/main.gu
guion test --terms terms.toml tests/main.gu
```

With `--terms`, the program is stopped before labelled data reaches a place the terms do not let it
go. The terms come from whoever runs the program: neither the program nor its `guion.toml` can
supply, widen or switch them off. Without `--terms` a program runs as it always did, at the same
speed.

At each effect the run looks at everything the effect was given, the target included, in the order
`terms check` uses. A matching `forbid` refuses it. With no matching `permit`, labelled data is
refused, and so is any data where a rule about `"*"` names that kind of place. Anything else goes
ahead. Hosts and commands compare as `terms check` compares them. A file is compared by the file
the path really leads to, so another spelling or a symbolic link does not get round a rule. The HTTP
client does not follow a redirect to another origin, so data is never sent on to a host the
rules were not asked about.

A refusal looks like this:

```
main.gu:9:5: runtime error[R_LABEL_DENIED]: the data terms do not permit data labelled `youth_record` to reach the program's output (output.write); it was read from Participant.first_name at main.gu:9:11; stopped at main.gu:9:5 before anything was sent
```

It names the label, the kind of place and the target, the `because` of a rule that forbids it, where the data was read
and where the run stopped, and never the data or a part of it. It ends the whole run, other tasks
and workers included; a program cannot catch it, and nobody is asked to allow it. An application
that embeds Guion finds it in `HostPolicy.denials` as well.

### What is followed

Labels go with values through variables, calls, closures, records, `parallel_map`, tasks and
channels. Reading a labelled field adds its labels, and every instruction gives its result the
labels of everything it took. A list, map or record has one set of labels for the whole of it, and
a record handed on whole carries the labels its type declares, at any depth.

The text of an error goes to standard error, so it counts as data going there. When the terms do
not let it, the error keeps its code and position and its text is replaced by words saying so.
An error a program turns into a value, such as a `TaskError`, has its text withheld whenever it was
made from labelled data. A target worked out from labelled data is not named in a message either.

Every place a run refuses is one `guion terms check` reports, as `forbidden`, `not_covered` or
`cannot_tell`. There are two exceptions, where only the run can know: a path that leads through a
symbolic link to a file a rule names, and labels an embedding application gives its arguments.

### What it does not do

- It follows values, not decisions. `if participant.age > 12: print("older")` prints one word that
  carries no label, though it tells something about a labelled field.
- Labels do not live in files or databases. Labelled data that is written to a file the terms permit
  and read back is unlabelled, until the program puts it in a labelled field again.
- Python and host functions are places data goes. Once a rule permits a call, nothing follows the
  data inside it, and what a host function returns carries the labels of what it was given.
- The browser VM does not enforce terms. The `terms/` page checks them; nothing in a browser runs a
  program under them.
- It guards against a program's mistakes. It is not a wall between processes: whoever can run the
  program without `--terms` can.

A run with terms uses the interpreter only, so it is slower than machine code. Against the
interpreter without terms, the project's benchmark of labelled records takes under twice as long
([figures](../labels-at-run-time-verification.md)). `--record` cannot be used with `--terms` for a
program that uses labels, because a recording holds the values the run was given.

### In an application that embeds Guion

`guion terms rules terms.toml` prints the rules as JSON, read by the same package as every other
command. `LabelRules::from_json` takes that text, and `HostPolicy.terms` holds the rules for a run.
The runtime only matches the list. `Instance::invoke_labelled` takes the labels of each argument and
gives the labels of the result, for data whose labels the application knows and for passing the
result on.

## Results

A result carries `result: 1`, `guion_version`, `terms` (`owner`, `version` and `digest`, the
SHA-256 of the exact terms bytes), `subject` (copied from the surface), `surface_digest`,
`findings` (each flow with its `outcome`, the deciding `rule` as `kind`, 1-based `index` and
`because`, and a `reason` for `cannot_tell`) and `counts`. Findings are sorted by sink kind,
target, data and path. The text form groups them by outcome and ends "Unsigned. Signed results
come from `guion terms check --sign`."

## Reading terms back

`guion terms explain terms.toml` writes the terms as plain sentences, one per rule, naming places
in words rather than effect kinds:

```
Terms from Riverside Youth League, version 3: How youth participant records may be used.

Youth records may be sent over the web to records.example.org, because The system of record we chose.
Youth records may not go to Python or outside analysis code, because No youth data goes to outside AI or analysis code.
Any data may not go to error output or logs, because Nothing we hold lands in error logs.

Labelled data may go only where a rule permits it. Data that carries no label may go anywhere no rule speaks about.
```

Invalid terms give their problems instead, and exit 2. The browser page shows the same sentences
beside every result.

## In the browser

The site has a page, `terms/` (`site/src/terms/page.html`), that runs the same checker in the
browser: pick a `terms.toml` and a surface, a Cutter catalog with its system name, or two results
to compare. The page reads the files with `FileReader` and passes them as text to `terms.gub`, the
compiled package, on the shared VM (browser ABI 1.0, `capabilities: []`). It requests only its own
two files, the VM and the checker, when you first press Check; the files you pick are never sent.
Given the same files, the page and `guion terms check --json` give byte-identical result JSON.
Results from the page are unsigned: the browser has no key. A file over 1,000,000 bytes is more
than one browser call takes; check it with `guion terms check`.

The same page has a form for writing terms: who owns the data, a version and a summary, then a
row per rule (which data, allowed or not, where to, exactly where, and why). It writes
`terms.toml`, checks it with the package's `validate`, shows each problem beside the row that
caused it, reads valid terms back as sentences, and offers the file as a download. The list of
places comes from the checker itself (`form_kinds`), so the form cannot offer a kind the checker
does not know. No command writes or edits a terms file; the form only offers one to save.

## Signed results

```sh
guion terms check --sign --terms terms.toml src/main.gu > result.json
guion terms verify result.json
guion terms verify --public-key 3b6a27bc…e6e9 result.json
guion terms key
```

`--sign` writes the signed result to standard output and the plain-language report to standard
error. The signed form is `{"signed": 1, "result": {...}, "signature": {"alg": "ed25519",
"public_key": "<hex>", "value": "<hex>"}}`, and what is signed is the canonical bytes of
`result`: keys sorted, no insignificant whitespace, UTF-8, as the package's `canonical` entry
writes them. Reformatting the file does not break the signature; changing any value does.

The key is an Ed25519 key in a PKCS#8 file named by `GUION_TERMS_KEY`, or
`~/.config/guion/terms-key.pk8`. The first `--sign` (or `guion terms key`) creates it, readable
only by its owner (mode 0600; see [known-issues.md](known-issues.md) for Windows), and prints its
path and public key. The private key is never printed. `guion terms key` prints the public key.

`guion terms verify FILE` exits 0 only when the signature verifies, and, with `--public-key HEX`,
only when it was made with that key. Publish your public key wherever people who read your
results will find it; a signature says who checked, not that the check was right.

## Comparing results

```sh
guion terms diff last-month.json this-month.json
```

`diff` takes two results, signed or not, and reports new flows, removed flows, new targets and
outcomes that changed. A flow is the same flow when its data, sink and path are, so a moved line
is not a change. It exits 1 on widening: a new flow, a new target, or, while the terms are
unchanged, an outcome that moved toward `permitted` (from `forbidden`, or from `not_covered` or
`cannot_tell` to `permitted`). When the terms differ between the two results, it says so, and
outcome changes are reported without counting as widening. `--json` gives the diff as JSON.
`E_RESULT_FORMAT` marks an input that is not a result.
