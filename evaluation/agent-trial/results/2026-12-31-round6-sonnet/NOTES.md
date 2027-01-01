# Rounds five and six: after the additive fixes

Round five (Sonnet only) ran on the build with literals typed across `==`, every missing import reported at once, the clearer `match` and `?` errors and the import lines in `guion doc`. Round six (Sonnet and Haiku) ran on the build that also answers `guion doc` for keywords. Neither has the later one-line `record` help or the block form of records in `guion doc`. A Haiku run of round five was discarded: the core reference changed while it ran.

| round | model | Guion pass | Guion turns | Guion tokens | Python turns | Python tokens |
|---|---|---|---:|---:|---:|---:|
| four and its three repeats | Sonnet | 12/12 | 80 to 88 | 1.50M to 1.60M | 52 to 58 | 0.48M to 0.54M |
| five | Sonnet | 12/12 | 83 | 1.56M | 59 | 0.55M |
| six | Sonnet | 12/12 | 83 | 1.55M | 56 | 0.51M |
| before the fixes | Haiku | 12/12 | 172 | 4.03M | 88 | 0.72M |
| six | Haiku | 12/12 | 163 | 4.00M | 84 | 0.77M |

Sonnet is unchanged, inside its noise band. Haiku's 9 fewer turns cannot be called a gain: there is no noise band for Haiku.

What changed in Haiku's Guion errors: `match` used as a value fell from five programs to two, and both got the new message. A missing import is still the most common error. Two programs wrote a record on one line, `record Bucket(info: Int, warn: Int)`, the form `guion doc` then printed records in; that error has since been given a help line and `guion doc` prints records as they are declared.

No syntax and no existing signature was changed for these rounds.
