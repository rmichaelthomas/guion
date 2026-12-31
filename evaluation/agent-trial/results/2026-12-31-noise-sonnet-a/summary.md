# Agent trial: noise-sonnet-a

- model: sonnet
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 9 | 171183 | 5853 | 0.1534249 | 40.9 |  |
| 01-csv-report | python | pass | 4/4 | 5 | 37689 | 1219 | 0.027427399999999998 | 9.9 |  |
| 02-jsonl-group | guion | pass | 3/3 | 7 | 122777 | 2950 | 0.1017643 | 22.3 |  |
| 02-jsonl-group | python | pass | 3/3 | 5 | 38962 | 1959 | 0.037107600000000004 | 14.3 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 6 | 93920 | 3176 | 0.1196256 | 21.5 |  |
| 03-xlsx-summary | python | pass | 3/3 | 4 | 42354 | 1945 | 0.043868000000000004 | 14.2 |  |
| 04-api-sqlite | guion | pass | 3/3 | 8 | 150877 | 3496 | 0.13690529999999998 | 27.2 |  |
| 04-api-sqlite | python | pass | 3/3 | 5 | 39485 | 1623 | 0.0351634 | 13.1 |  |
| 05-toml-cli | guion | pass | 5/5 | 5 | 67411 | 2871 | 0.1038972 | 19.0 |  |
| 05-toml-cli | python | pass | 5/5 | 5 | 38492 | 1551 | 0.0326938 | 11.5 |  |
| 06-web-service | guion | pass | 3/3 | 6 | 102491 | 4005 | 0.13944600000000001 | 26.0 |  |
| 06-web-service | python | pass | 3/3 | 5 | 40774 | 2949 | 0.0515631 | 19.1 |  |
| 07-pdf-text | guion | pass | 3/3 | 9 | 183783 | 2422 | 0.134095 | 19.3 |  |
| 07-pdf-text | python | pass | 3/3 | 7 | 105524 | 4573 | 0.1076086 | 45.6 |  |
| 08-log-buckets | guion | pass | 3/3 | 6 | 91487 | 3042 | 0.1132704 | 20.4 |  |
| 08-log-buckets | python | pass | 3/3 | 4 | 38165 | 1508 | 0.0313657 | 11.8 |  |
| 09-join-parquet | guion | pass | 3/3 | 7 | 126708 | 4357 | 0.1402629 | 27.5 |  |
| 09-join-parquet | python | pass | 3/3 | 4 | 38546 | 1719 | 0.0339061 | 19.5 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 7 | 130071 | 2727 | 0.126849 | 21.4 |  |
| 10-zip-to-targz | python | pass | 3/3 | 4 | 38899 | 1808 | 0.0352086 | 13.6 |  |
| 11-ledger-money | guion | pass | 3/3 | 7 | 111363 | 3263 | 0.11376420000000001 | 22.5 |  |
| 11-ledger-money | python | pass | 3/3 | 4 | 36489 | 1235 | 0.0253247 | 9.7 |  |
| 12-jwt | guion | pass | 7/7 | 11 | 251642 | 8208 | 0.2140624 | 56.3 |  |
| 12-jwt | python | pass | 7/7 | 4 | 41886 | 2766 | 0.0501239 | 18.7 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_NAME_UNKNOWN: 4
- E_STRING_ESCAPE: 4
- E_STRING_UNCLOSED: 1
