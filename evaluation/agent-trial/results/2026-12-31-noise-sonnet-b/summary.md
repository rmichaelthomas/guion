# Agent trial: noise-sonnet-b

- model: sonnet
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 6 | 102669 | 2856 | 0.0976491 | 21.5 |  |
| 01-csv-report | python | pass | 4/4 | 5 | 38049 | 1417 | 0.0300983 | 10.9 |  |
| 02-jsonl-group | guion | pass | 3/3 | 5 | 81772 | 3027 | 0.0980831 | 22.4 |  |
| 02-jsonl-group | python | pass | 3/3 | 5 | 39090 | 1953 | 0.0374627 | 14.6 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 5 | 96116 | 2962 | 0.1243293 | 21.3 |  |
| 03-xlsx-summary | python | pass | 3/3 | 4 | 42743 | 1947 | 0.0444805 | 14.8 |  |
| 04-api-sqlite | guion | pass | 3/3 | 5 | 92405 | 3026 | 0.11967780000000001 | 23.7 |  |
| 04-api-sqlite | python | pass | 3/3 | 5 | 50436 | 1930 | 0.0406666 | 16.4 |  |
| 05-toml-cli | guion | pass | 5/5 | 8 | 144255 | 3516 | 0.12774409999999997 | 165.6 |  |
| 05-toml-cli | python | pass | 5/5 | 5 | 39317 | 1586 | 0.0340276 | 12.0 |  |
| 06-web-service | guion | pass | 3/3 | 7 | 131426 | 3858 | 0.1438364 | 26.4 |  |
| 06-web-service | python | pass | 3/3 | 5 | 41555 | 2888 | 0.0520201 | 18.6 |  |
| 07-pdf-text | guion | pass | 3/3 | 9 | 180092 | 3115 | 0.1350213 | 25.8 |  |
| 07-pdf-text | python | pass | 3/3 | 5 | 62610 | 2883 | 0.0742351 | 21.4 |  |
| 08-log-buckets | guion | pass | 3/3 | 8 | 146355 | 3997 | 0.131741 | 26.3 |  |
| 08-log-buckets | python | pass | 3/3 | 4 | 39104 | 1530 | 0.033108700000000005 | 11.1 |  |
| 09-join-parquet | guion | pass | 3/3 | 8 | 165681 | 4150 | 0.1530893 | 28.1 |  |
| 09-join-parquet | python | pass | 3/3 | 4 | 40046 | 2088 | 0.0398581 | 21.5 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 8 | 161538 | 3010 | 0.13665049999999998 | 23.7 |  |
| 10-zip-to-targz | python | pass | 3/3 | 5 | 41271 | 2060 | 0.043084700000000004 | 15.4 |  |
| 11-ledger-money | guion | pass | 3/3 | 8 | 144076 | 3984 | 0.1323555 | 26.8 |  |
| 11-ledger-money | python | pass | 3/3 | 5 | 37802 | 1362 | 0.029185899999999997 | 10.6 |  |
| 12-jwt | guion | pass | 7/7 | 6 | 101399 | 4951 | 0.1444668 | 33.8 |  |
| 12-jwt | python | pass | 7/7 | 6 | 56672 | 3444 | 0.0629478 | 24.1 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_STRING_ESCAPE: 4
- E_TYPE_ARGUMENT: 2
