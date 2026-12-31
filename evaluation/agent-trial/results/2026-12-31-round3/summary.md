# Agent trial: round3

- model: sonnet
- Guion reference copied in: core
- guion: guion 0.17.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 6 | 93160 | 2781 | 0.10938350000000002 | 22.1 |  |
| 01-csv-report | python | pass | 4/4 | 5 | 36858 | 1239 | 0.0264191 | 11.8 |  |
| 02-jsonl-group | guion | pass | 3/3 | 7 | 149970 | 3750 | 0.1342397 | 32.9 |  |
| 02-jsonl-group | python | pass | 3/3 | 5 | 38934 | 1960 | 0.0369782 | 16.4 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 7 | 150675 | 3299 | 0.12965810000000003 | 24.9 |  |
| 03-xlsx-summary | python | pass | 3/3 | 6 | 54487 | 2212 | 0.0474164 | 18.3 |  |
| 04-api-sqlite | guion | pass | 3/3 | 8 | 142661 | 3405 | 0.1415788 | 29.9 |  |
| 04-api-sqlite | python | pass | 3/3 | 5 | 40037 | 2001 | 0.0396511 | 17.6 |  |
| 05-toml-cli | guion | pass | 5/5 | 8 | 152345 | 3172 | 0.1280881 | 28.3 |  |
| 05-toml-cli | python | pass | 5/5 | 5 | 39556 | 1611 | 0.035067299999999996 | 13.1 |  |
| 06-web-service | guion | pass | 3/3 | 8 | 167716 | 4873 | 0.1669362 | 44.6 |  |
| 06-web-service | python | pass | 3/3 | 5 | 41883 | 3108 | 0.054745699999999994 | 19.9 |  |
| 07-pdf-text | guion | pass | 3/3 | 7 | 146319 | 2800 | 0.12430580000000001 | 23.1 |  |
| 07-pdf-text | python | pass | 3/3 | 4 | 41247 | 2407 | 0.046287499999999995 | 19.6 |  |
| 08-log-buckets | guion | pass | 3/3 | 8 | 166480 | 4438 | 0.156621 | 30.4 |  |
| 08-log-buckets | python | pass | 3/3 | 4 | 39217 | 1629 | 0.034135200000000004 | 12.6 |  |
| 09-join-parquet | guion | pass | 3/3 | 12 | 321435 | 5422 | 0.2022313 | 45.5 |  |
| 09-join-parquet | python | pass | 3/3 | 4 | 39244 | 1647 | 0.0342771 | 20.7 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 8 | 167814 | 3354 | 0.14983700000000003 | 26.8 |  |
| 10-zip-to-targz | python | pass | 3/3 | 5 | 38603 | 1699 | 0.033787899999999996 | 13.2 |  |
| 11-ledger-money | guion | pass | 3/3 | 8 | 148681 | 4016 | 0.1355976 | 27.3 |  |
| 11-ledger-money | python | pass | 3/3 | 5 | 37935 | 1443 | 0.0302156 | 11.5 |  |
| 12-jwt | guion | pass | 7/7 | 10 | 247399 | 5853 | 0.196357 | 43.2 |  |
| 12-jwt | python | pass | 7/7 | 5 | 41972 | 3053 | 0.053902 | 21.5 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_TYPE_ARGUMENT: 3
- E_CALL_ARITY: 2
- E_TYPE_UNKNOWN: 2
- R_OPTION_UNWRAP: 2
- E_STRING_ESCAPE: 1
- R_ASSERTION: 1
- R_JSON_TYPE: 1
