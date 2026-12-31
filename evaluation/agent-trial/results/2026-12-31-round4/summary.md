# Agent trial: round4

- model: sonnet
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 9 | 163660 | 3973 | 0.1354919 | 29.0 |  |
| 01-csv-report | python | pass | 4/4 | 4 | 37101 | 1350 | 0.0276905 | 10.8 |  |
| 02-jsonl-group | guion | pass | 3/3 | 6 | 106959 | 2576 | 0.09979500000000001 | 18.9 |  |
| 02-jsonl-group | python | pass | 3/3 | 4 | 37473 | 1711 | 0.0317579 | 13.4 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 5 | 93923 | 2550 | 0.11493389999999999 | 16.8 |  |
| 03-xlsx-summary | python | pass | 3/3 | 4 | 42355 | 1752 | 0.0416298 | 13.1 |  |
| 04-api-sqlite | guion | pass | 3/3 | 7 | 134949 | 3846 | 0.14255669999999998 | 28.6 |  |
| 04-api-sqlite | python | pass | 3/3 | 5 | 40805 | 1950 | 0.0410053 | 13.4 |  |
| 05-toml-cli | guion | pass | 5/5 | 6 | 88032 | 2948 | 0.1075639 | 19.4 |  |
| 05-toml-cli | python | pass | 5/5 | 4 | 37558 | 1342 | 0.028222500000000005 | 10.7 |  |
| 06-web-service | guion | pass | 3/3 | 7 | 153235 | 5112 | 0.1593912 | 32.7 |  |
| 06-web-service | python | pass | 3/3 | 5 | 41245 | 2734 | 0.0499302 | 18.2 |  |
| 07-pdf-text | guion | pass | 3/3 | 7 | 114531 | 2953 | 0.11383560000000001 | 20.6 |  |
| 07-pdf-text | python | pass | 3/3 | 4 | 40836 | 2441 | 0.0456899 | 18.5 |  |
| 08-log-buckets | guion | pass | 3/3 | 5 | 86634 | 3251 | 0.10901589999999999 | 21.5 |  |
| 08-log-buckets | python | pass | 3/3 | 4 | 39168 | 1607 | 0.03384619999999999 | 11.6 |  |
| 09-join-parquet | guion | pass | 3/3 | 8 | 170050 | 5513 | 0.17316240000000002 | 36.6 |  |
| 09-join-parquet | python | pass | 3/3 | 4 | 39743 | 1871 | 0.0374923 | 20.7 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 6 | 99213 | 2889 | 0.1204882 | 22.0 |  |
| 10-zip-to-targz | python | pass | 3/3 | 5 | 39817 | 2102 | 0.0401103 | 15.5 |  |
| 11-ledger-money | guion | pass | 3/3 | 7 | 127828 | 3766 | 0.1170168 | 25.4 |  |
| 11-ledger-money | python | pass | 3/3 | 5 | 37324 | 1542 | 0.0301323 | 11.6 |  |
| 12-jwt | guion | pass | 7/7 | 7 | 158733 | 5157 | 0.1649963 | 36.1 |  |
| 12-jwt | python | pass | 7/7 | 4 | 41726 | 3042 | 0.052906600000000005 | 20.1 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_TYPE_LIST_EMPTY: 2
- E_STRING_ESCAPE: 1
- R_JSON_TYPE: 1
