# Agent trial: round6-haiku

- agent: claude (2.1.358 (Claude Code))
- model: haiku
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 14 | 354053 | 8089 | 0.01193157 | 38.5 |  |
| 01-csv-report | python | pass | 4/4 | 10 | 52494 | 2394 | 0.00245396 | 11.4 |  |
| 02-jsonl-group | guion | pass | 3/3 | 9 | 192734 | 5404 | 0.008191859999999999 | 24.9 |  |
| 02-jsonl-group | python | pass | 3/3 | 5 | 40476 | 2231 | 0.0022292199999999996 | 10.3 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 12 | 202018 | 6029 | 0.00984306 | 26.3 |  |
| 03-xlsx-summary | python | pass | 3/3 | 9 | 110406 | 4937 | 0.00495019 | 24.4 |  |
| 04-api-sqlite | guion | pass | 3/3 | 15 | 341128 | 11739 | 0.015371530000000001 | 51.0 |  |
| 04-api-sqlite | python | pass | 3/3 | 8 | 58323 | 3207 | 0.00328758 | 15.3 |  |
| 05-toml-cli | guion | pass | 5/5 | 14 | 379458 | 8582 | 0.01339942 | 38.1 |  |
| 05-toml-cli | python | pass | 5/5 | 6 | 54046 | 3065 | 0.00305515 | 14.3 |  |
| 06-web-service | guion | pass | 3/3 | 17 | 297683 | 10152 | 0.01311445 | 47.1 |  |
| 06-web-service | python | pass | 3/3 | 7 | 56357 | 3907 | 0.0035381500000000003 | 17.5 |  |
| 07-pdf-text | guion | pass | 3/3 | 15 | 415322 | 7150 | 0.01320496 | 33.8 |  |
| 07-pdf-text | python | pass | 3/3 | 7 | 80416 | 3628 | 0.0037185800000000004 | 17.8 |  |
| 08-log-buckets | guion | pass | 3/3 | 15 | 394031 | 8300 | 0.01266102 | 39.3 |  |
| 08-log-buckets | python | pass | 3/3 | 8 | 79642 | 4155 | 0.00405761 | 19.8 |  |
| 09-join-parquet | guion | pass | 3/3 | 15 | 453635 | 10891 | 0.015574119999999997 | 47.6 |  |
| 09-join-parquet | python | pass | 3/3 | 7 | 79036 | 3906 | 0.00386817 | 23.9 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 8 | 192875 | 6489 | 0.00969811 | 29.8 |  |
| 10-zip-to-targz | python | pass | 3/3 | 5 | 41671 | 2824 | 0.00262427 | 13.2 |  |
| 11-ledger-money | guion | pass | 3/3 | 14 | 365473 | 9272 | 0.0130252 | 42.3 |  |
| 11-ledger-money | python | pass | 3/3 | 5 | 41127 | 2526 | 0.00241353 | 11.8 |  |
| 12-jwt | guion | pass | 7/7 | 15 | 414105 | 13047 | 0.01695329 | 54.9 |  |
| 12-jwt | python | pass | 7/7 | 7 | 79712 | 5727 | 0.00527662 | 24.7 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_NAME_UNKNOWN: 14
- E_SYNTAX: 6
- E_TYPE_INDEX: 1
- R_ASSERTION: 1
