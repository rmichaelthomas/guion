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
  dot trimmed, and a scheme, port, path or query written around a host is ignored. Wildcards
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

## Checking

```sh
guion terms check --terms terms.toml src/main.gu        # a Guion program or project
guion terms check --terms terms.toml --surface s.json   # a surface written elsewhere
```

Add `--json` for the result as JSON, and `--strict` to fail on `cannot_tell` as well. The
command exits 1 when anything is `forbidden` or `not_covered` (and, with `--strict`, when
anything is `cannot_tell`), 2 when the terms or the surface are invalid, and 0 otherwise.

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

## Results

A result carries `result: 1`, `guion_version`, `terms` (`owner`, `version` and `digest`, the
SHA-256 of the exact terms bytes), `subject` (copied from the surface), `surface_digest`,
`findings` (each flow with its `outcome`, the deciding `rule` as `kind`, 1-based `index` and
`because`, and a `reason` for `cannot_tell`) and `counts`. Findings are sorted by sink kind,
target, data and path. The text form groups them by outcome and ends "Unsigned. Signed results
come from `guion terms check --sign`."
