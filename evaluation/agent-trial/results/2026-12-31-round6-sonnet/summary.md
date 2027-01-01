# Agent trial: round6-sonnet

- agent: claude (2.1.358 (Claude Code))
- model: sonnet
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 4 | 62452 | 2458 | 0.0902997 | 16.5 |  |
| 01-csv-report | python | pass | 4/4 | 4 | 37131 | 1391 | 0.0280448 | 11.0 |  |
| 02-jsonl-group | guion | pass | 3/3 | 7 | 115390 | 3686 | 0.12330759999999999 | 27.8 |  |
| 02-jsonl-group | python | pass | 3/3 | 6 | 47368 | 2043 | 0.0385379 | 15.3 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 6 | 105943 | 3122 | 0.13847510000000002 | 21.0 |  |
| 03-xlsx-summary | python | pass | 3/3 | 4 | 42478 | 1828 | 0.0426285 | 13.6 |  |
| 04-api-sqlite | guion | pass | 3/3 | 9 | 148440 | 4037 | 0.1486553 | 28.7 |  |
| 04-api-sqlite | python | pass | 3/3 | 5 | 40189 | 2018 | 0.0403455 | 15.4 |  |
| 05-toml-cli | guion | pass | 5/5 | 6 | 95454 | 2813 | 0.11239060000000001 | 19.2 |  |
| 05-toml-cli | python | pass | 5/5 | 5 | 39000 | 1513 | 0.032766199999999995 | 11.0 |  |
| 06-web-service | guion | pass | 3/3 | 7 | 133700 | 3826 | 0.1454201 | 26.3 |  |
| 06-web-service | python | pass | 3/3 | 5 | 42405 | 3258 | 0.0577142 | 20.7 |  |
| 07-pdf-text | guion | pass | 3/3 | 9 | 176057 | 2266 | 0.1248672 | 18.4 |  |
| 07-pdf-text | python | pass | 3/3 | 5 | 65920 | 3812 | 0.0880064 | 28.5 |  |
| 08-log-buckets | guion | pass | 3/3 | 7 | 141462 | 3404 | 0.12340759999999999 | 23.7 |  |
| 08-log-buckets | python | pass | 3/3 | 5 | 39765 | 1814 | 0.0374996 | 13.4 |  |
| 09-join-parquet | guion | pass | 3/3 | 6 | 127290 | 3959 | 0.1422465 | 26.3 |  |
| 09-join-parquet | python | pass | 3/3 | 4 | 39903 | 1976 | 0.038731100000000004 | 24.3 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 7 | 149524 | 2828 | 0.15082689999999999 | 22.7 |  |
| 10-zip-to-targz | python | pass | 3/3 | 4 | 38329 | 1978 | 0.036116999999999996 | 14.2 |  |
| 11-ledger-money | guion | pass | 3/3 | 6 | 92115 | 3829 | 0.12222039999999999 | 24.1 |  |
| 11-ledger-money | python | pass | 3/3 | 4 | 37500 | 1311 | 0.0275471 | 10.8 |  |
| 12-jwt | guion | pass | 7/7 | 9 | 205191 | 6129 | 0.1929343 | 42.5 |  |
| 12-jwt | python | pass | 7/7 | 5 | 42703 | 2937 | 0.0543165 | 20.4 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_NAME_UNKNOWN: 2
- E_STRING_ESCAPE: 2
