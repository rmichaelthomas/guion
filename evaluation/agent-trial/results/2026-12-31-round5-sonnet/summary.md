# Agent trial: round5-sonnet

- agent: claude (2.1.358 (Claude Code))
- model: sonnet
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 6 | 109347 | 3307 | 0.114747 | 24.2 |  |
| 01-csv-report | python | pass | 4/4 | 5 | 37783 | 1281 | 0.0282417 | 9.9 |  |
| 02-jsonl-group | guion | pass | 3/3 | 7 | 127142 | 3952 | 0.1343429 | 27.8 |  |
| 02-jsonl-group | python | pass | 3/3 | 5 | 39016 | 1939 | 0.0372036 | 23.4 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 6 | 106950 | 3690 | 0.1462153 | 25.3 |  |
| 03-xlsx-summary | python | pass | 3/3 | 5 | 52461 | 1899 | 0.041299300000000004 | 14.9 |  |
| 04-api-sqlite | guion | pass | 3/3 | 7 | 134852 | 3757 | 0.144509 | 27.6 |  |
| 04-api-sqlite | python | pass | 3/3 | 6 | 51297 | 2282 | 0.0468154 | 17.9 |  |
| 05-toml-cli | guion | pass | 5/5 | 9 | 182651 | 3657 | 0.1481271 | 208.9 |  |
| 05-toml-cli | python | pass | 5/5 | 5 | 39693 | 1640 | 0.0355046 | 12.4 |  |
| 06-web-service | guion | pass | 3/3 | 6 | 106993 | 4145 | 0.15169130000000003 | 27.3 |  |
| 06-web-service | python | pass | 3/3 | 5 | 41762 | 3007 | 0.0536401 | 19.7 |  |
| 07-pdf-text | guion | pass | 3/3 | 8 | 164006 | 2858 | 0.1426114 | 21.7 |  |
| 07-pdf-text | python | pass | 3/3 | 6 | 85524 | 3612 | 0.09130950000000002 | 45.1 |  |
| 08-log-buckets | guion | pass | 3/3 | 6 | 93717 | 3277 | 0.1181521 | 21.9 |  |
| 08-log-buckets | python | pass | 3/3 | 5 | 39964 | 1713 | 0.0367692 | 12.2 |  |
| 09-join-parquet | guion | pass | 3/3 | 7 | 145380 | 3784 | 0.1544286 | 23.9 |  |
| 09-join-parquet | python | pass | 3/3 | 4 | 38699 | 1776 | 0.0348835 | 25.1 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 6 | 107652 | 2620 | 0.131695 | 20.1 |  |
| 10-zip-to-targz | python | pass | 3/3 | 4 | 39642 | 1834 | 0.036956 | 14.1 |  |
| 11-ledger-money | guion | pass | 3/3 | 8 | 145065 | 4270 | 0.140348 | 27.9 |  |
| 11-ledger-money | python | pass | 3/3 | 4 | 37392 | 1233 | 0.0266939 | 9.6 |  |
| 12-jwt | guion | pass | 7/7 | 7 | 135865 | 5346 | 0.16465090000000002 | 35.0 |  |
| 12-jwt | python | pass | 7/7 | 5 | 42464 | 2918 | 0.0531334 | 19.0 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_NAME_UNKNOWN: 1
- E_STRING_ESCAPE: 1
