# libical golden capture (provenance)

These files record what Guion's `resolve_local` and `calendar_parse` answered while they were backed
by libical 4.0.5 (built-in zone tables, tzdata2026c), at commit `0e22870` plus the capture program.
They were written by `cargo xtask libical-golden` (`crates/runtime/examples/libical_golden.rs`
and `native/libical_golden.c`), which could run only while libical was in the tree; the program
is in commit `833e8f8b` and was removed with libical. Guion's own
time-zone engine (`crates/tz`) and iCalendar reader (`crates/ical`) are held to them by
`crates/runtime/tests/libical_golden.rs`. Do not edit or regenerate them.

Both files are JSON Lines compressed with Guion's zstd (`guion_vm_core::compress`).

## `zones.jsonl.zst`

One line per name tried: every zone in libical's built-in list, every `Zone` and `Link` name in
tzdata 2026c (`backzone` included), each built-in zone's own TZID, each built-in zone under five
TZID prefixes, and a few odd spellings.

- `zone`: the name passed to `resolve_local`.
- `origin`: why it was tried (`libical`, `iana-zone`, `iana-link`, `libical-tzid`, `prefixed`, `probe`).
- `accepted`: whether `resolve_local` at 2026-01-15 12:00 answered without an error.
- `error`: the error code when not accepted.
- `changes`: libical's offset changes in the years 1, 100, 1000, 1500, 1800, 1850, 1883, 1900 to
  2100, 2200, 2300, 2400, 2500 and 2582, as `[UTC seconds, previous offset, new offset]` (offsets
  in seconds east of UTC), from expanding the zone's VTIMEZONE.
- `probes`: `[delta, result]` pairs. `delta` is added to a running total that starts at 0 to give
  the local date and time probed, as seconds since 1970-01-01T00:00:00 read as a naive local time.
  `result` is the error code (a string), or the list of instants `resolve_local` returned, each
  written as the instant minus the naive local seconds (that is, minus the UTC offset used): `[]`
  is a gap, one entry exact, two a fold. Probes are each change's wall time before and after the
  change, at −1 s, exactly and +1 s, the middle of each gap or fold, 20 seeded random times per
  decade from 1800 to 2100, and the range edges (year 1 January 1 00:00, year 2582 December 31
  23:59:59, and one second past each). Names tried only for acceptance (prefixed forms) record
  two probes in 2026.
- The last line (`origin` `field-checks`) records the field and range checks in `America/New_York`:
  `[local fields, result]` with the result's kind and microsecond instants, or the error code.

## `calendars.jsonl.zst`

One line per calendar: `id`, `input` (the text) and `result` (`{"err": code}` or `{"ok": events}`,
each event with `uid`, `summary`, `status`, `all_day`, `rrule`, and `start`/`end` as a date
`[y, m, d]` or `{kind, local, tz, instants}` with instants in microseconds).

- `archive:…`: every `.ics` file in the libical 4.0.5 archive (1,831; the 4 that are not UTF-8
  cannot be Guion text and are left out).
- `test:…`, `test-fixture:…`, `test-template:…`: the calendars in `crates/runtime/tests`.
- `generated:N`: 1,000 seeded calendars (`generate_calendar` in the capture program).
- `limit:…`: the event-count and size limits. The calendar is not stored; `generate` names the
  generator (`limit_calendar`, repeated in the comparison test) and large results are recorded as
  the SHA-256 and length of their JSON.
