# Agent trial: baseline-full

- model: sonnet
- guion: guion 0.17.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 11 | 193792 | 2938 | 0.1273731 | 26.2 |  |
| 01-csv-report | python | pass | 4/4 | 5 | 37737 | 1263 | 0.027879499999999998 | 10.1 |  |
| 02-jsonl-group | guion | pass | 3/3 | 14 | 307184 | 6015 | 0.1988416 | 53.6 |  |
| 02-jsonl-group | python | pass | 3/3 | 4 | 38328 | 1676 | 0.0328073 | 12.7 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 20 | 700137 | 9016 | 0.3163426000000001 | 81.5 |  |
| 03-xlsx-summary | python | pass | 3/3 | 5 | 42510 | 2075 | 0.045486500000000006 | 17.5 |  |
| 04-api-sqlite | guion | pass | 3/3 | 13 | 232522 | 5251 | 0.1852083 | 40.5 |  |
| 04-api-sqlite | python | pass | 3/3 | 5 | 39753 | 1735 | 0.0379448 | 14.4 |  |
| 05-toml-cli | guion | pass | 5/5 | 12 | 468576 | 5209 | 0.36324349999999994 | 40.3 |  |
| 05-toml-cli | python | pass | 5/5 | 4 | 38635 | 1440 | 0.030903299999999998 | 12.3 |  |
| 06-web-service | guion | pass | 3/3 | 19 | 502024 | 8988 | 0.274196 | 859.1 |  |
| 06-web-service | python | pass | 3/3 | 5 | 41669 | 2909 | 0.052648900000000005 | 20.1 |  |
| 07-pdf-text | guion | pass | 3/3 | 16 | 292201 | 4221 | 0.17822949999999999 | 35.9 |  |
| 07-pdf-text | python | pass | 3/3 | 7 | 106581 | 4179 | 0.1024214 | 67.6 |  |
| 08-log-buckets | guion | pass | 3/3 | 10 | 329810 | 5339 | 0.3495348 | 41.3 |  |
| 08-log-buckets | python | pass | 3/3 | 4 | 39056 | 1518 | 0.032844700000000004 | 12.5 |  |
| 09-join-parquet | guion | pass | 3/3 | 15 | 372261 | 5443 | 0.24411940000000001 | 163.4 |  |
| 09-join-parquet | python | pass | 3/3 | 4 | 39685 | 1843 | 0.037084500000000006 | 26.4 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 13 | 310361 | 6611 | 0.24932490000000002 | 51.5 |  |
| 10-zip-to-targz | python | pass | 3/3 | 5 | 39475 | 2004 | 0.0384858 | 15.6 |  |
| 11-ledger-money | guion | pass | 3/3 | 12 | 221280 | 4771 | 0.1762589 | 35.3 |  |
| 11-ledger-money | python | pass | 3/3 | 5 | 38261 | 1504 | 0.0312265 | 11.9 |  |
| 12-jwt | guion | pass | 7/7 | 22 | 426318 | 9441 | 0.23921199999999998 | 74.1 |  |
| 12-jwt | python | pass | 7/7 | 5 | 42378 | 2841 | 0.0524093 | 19.6 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_FIELD_UNKNOWN: 10
- E_NAME_UNKNOWN: 10
- E_SYNTAX: 7
- E_STMT_EXPR: 6
- E_MATCH_PATTERN: 2
- E_STRING_ESCAPE: 2
- E_TYPE_INDEX: 2
- E_ASSIGN_IMMUTABLE: 1
- E_MATCH_MISSING_VARIANT: 1
- E_TYPE_ARGUMENT: 1
- R_FILE_LIMIT: 1
