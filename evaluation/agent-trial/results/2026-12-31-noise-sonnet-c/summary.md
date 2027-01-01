# Agent trial: noise-sonnet-c

- model: sonnet
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 5 | 84956 | 3681 | 0.1063113 | 24.7 |  |
| 01-csv-report | python | pass | 4/4 | 5 | 37714 | 1225 | 0.0275088 | 9.7 |  |
| 02-jsonl-group | guion | pass | 3/3 | 6 | 93057 | 3143 | 0.11866660000000001 | 22.4 |  |
| 02-jsonl-group | python | pass | 3/3 | 5 | 38833 | 1872 | 0.036015000000000005 | 13.6 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 7 | 150562 | 3532 | 0.15432 | 26.3 |  |
| 03-xlsx-summary | python | pass | 3/3 | 5 | 49570 | 1903 | 0.0583932 | 14.8 |  |
| 04-api-sqlite | guion | pass | 3/3 | 10 | 226186 | 4621 | 0.16737880000000002 | 36.4 |  |
| 04-api-sqlite | python | pass | 3/3 | 4 | 38954 | 1543 | 0.0325633 | 13.5 |  |
| 05-toml-cli | guion | pass | 5/5 | 6 | 95480 | 2855 | 0.1159212 | 20.1 |  |
| 05-toml-cli | python | pass | 5/5 | 5 | 39413 | 1715 | 0.035587299999999995 | 13.4 |  |
| 06-web-service | guion | pass | 3/3 | 8 | 169789 | 4495 | 0.16508609999999999 | 30.4 |  |
| 06-web-service | python | pass | 3/3 | 5 | 41648 | 2912 | 0.052610199999999996 | 19.5 |  |
| 07-pdf-text | guion | pass | 3/3 | 8 | 147863 | 2259 | 0.1199701 | 18.5 |  |
| 07-pdf-text | python | pass | 3/3 | 4 | 38446 | 1289 | 0.0295377 | 12.7 |  |
| 08-log-buckets | guion | pass | 3/3 | 6 | 88598 | 2933 | 0.10736280000000001 | 20.5 |  |
| 08-log-buckets | python | pass | 3/3 | 5 | 38858 | 1818 | 0.0359509 | 13.0 |  |
| 09-join-parquet | guion | pass | 3/3 | 7 | 133282 | 4475 | 0.15371439999999997 | 153.0 |  |
| 09-join-parquet | python | pass | 3/3 | 4 | 39724 | 1877 | 0.0374523 | 21.4 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 5 | 86930 | 2803 | 0.10211040000000002 | 20.5 |  |
| 10-zip-to-targz | python | pass | 3/3 | 4 | 37731 | 1749 | 0.0327605 | 13.2 |  |
| 11-ledger-money | guion | pass | 3/3 | 7 | 111704 | 3518 | 0.11685709999999999 | 23.4 |  |
| 11-ledger-money | python | pass | 3/3 | 5 | 37925 | 1457 | 0.0302128 | 11.0 |  |
| 12-jwt | guion | pass | 7/7 | 8 | 189103 | 5889 | 0.1789733 | 40.1 |  |
| 12-jwt | python | pass | 7/7 | 6 | 56038 | 3300 | 0.060281 | 22.2 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_NAME_UNKNOWN: 3
- E_STRING_ESCAPE: 2
- E_EXISTS: 1
