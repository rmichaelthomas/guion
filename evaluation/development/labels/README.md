# Labelled records

`records_work.gu` reads made-up participant records from JSON, whose names and schools are labelled,
maps them, joins them into text, writes a file and prints one number. `records_terms.toml` permits all it does. The program is the
measurement behind rows L2 and L3 of
[labels-at-run-time-verification.md](../../../labels-at-run-time-verification.md): what a run costs
when labels are declared and when they are followed.

```sh
guion run evaluation/development/labels/records_work.gu
guion run --terms evaluation/development/labels/records_terms.toml evaluation/development/labels/records_work.gu
```

No record is about a real person.
