# Agent trial: codex-free-plan

- agent: codex (codex-cli 0.163.0)
- model: the plan default (not reported)
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

Not reported by this agent tool, so null: cost, duration, the model used when none is named, the number of model requests, and tokens per step (only one total for the run). It has no turn limit here; only --agent-timeout bounds a run.

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 14 | 247596 | 2118 | - | 53.4 |  |
| 01-csv-report | python | pass | 4/4 | 6 | 54765 | 892 | - | 22.1 |  |
| 02-jsonl-group | guion | pass | 3/3 | 10 | 175613 | 1362 | - | 34.3 |  |
| 02-jsonl-group | python | pass | 3/3 | 6 | 67094 | 1143 | - | 27.1 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 10 | 146704 | 1524 | - | 36.4 |  |
| 03-xlsx-summary | python | pass | 3/3 | 6 | 66267 | 1193 | - | 30.0 |  |
| 04-api-sqlite | guion | pass | 3/3 | 14 | 260457 | 1757 | - | 43.8 |  |
| 04-api-sqlite | python | pass | 3/3 | 7 | 92999 | 1431 | - | 35.0 |  |
| 05-toml-cli | guion | pass | 5/5 | 15 | 258672 | 2153 | - | 51.4 |  |
| 05-toml-cli | python | pass | 5/5 | 7 | 82123 | 1695 | - | 37.8 |  |
| 06-web-service | guion | pass | 3/3 | 29 | 645855 | 4167 | - | 99.3 |  |
| 06-web-service | python | pass | 3/3 | 6 | 71642 | 2174 | - | 48.6 |  |
| 07-pdf-text | guion | pass | 3/3 | 11 | 194986 | 1295 | - | 32.4 |  |
| 07-pdf-text | python | pass | 3/3 | 7 | 76269 | 943 | - | 24.0 |  |
| 08-log-buckets | guion | pass | 3/3 | 16 | 301692 | 3049 | - | 67.1 |  |
| 08-log-buckets | python | pass | 3/3 | 8 | 56931 | 1250 | - | 29.7 |  |
| 09-join-parquet | guion | pass | 3/3 | 24 | 341007 | 3180 | - | 73.3 |  |
| 09-join-parquet | python | pass | 3/3 | 8 | 94405 | 1702 | - | 50.5 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 16 | 283228 | 1960 | - | 51.1 |  |
| 10-zip-to-targz | python | pass | 3/3 | 7 | 55083 | 1315 | - | 31.6 |  |
| 11-ledger-money | guion | pass | 3/3 | 14 | 292554 | 2092 | - | 50.2 |  |
| 11-ledger-money | python | pass | 3/3 | 5 | 56419 | 1611 | - | 36.2 |  |
| 12-jwt | guion | pass | 7/7 | 12 | 252358 | 2676 | - | 61.1 |  |
| 12-jwt | python | pass | 7/7 | 7 | 80305 | 1643 | - | 37.7 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_NAME_UNKNOWN: 6
- E_NAME_DUPLICATE: 2
- R_RESULT_UNWRAP: 2
- E_FSTRING_HOLE: 1
- E_INDENT_WIDTH: 1
- E_SYNTAX: 1
- E_TYPE_ARGUMENT: 1
- E_TYPE_FIELD: 1
- E_TYPE_INDEX: 1
- E_TYPE_ITERATION: 1
