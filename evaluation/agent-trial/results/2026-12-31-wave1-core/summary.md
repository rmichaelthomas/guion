# Agent trial: wave1-core

- model: sonnet
- Guion reference copied in: core
- guion: guion 0.17.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 10 | 173449 | 3828 | 0.1343215 | 32.5 |  |
| 01-csv-report | python | pass | 4/4 | 5 | 36922 | 1238 | 0.026583300000000004 | 9.7 |  |
| 02-jsonl-group | guion | pass | 3/3 | 11 | 209258 | 4305 | 0.13801090000000002 | 34.6 |  |
| 02-jsonl-group | python | pass | 3/3 | 4 | 37365 | 1635 | 0.0309635 | 12.5 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 17 | 438813 | 9910 | 0.2583491 | 71.0 |  |
| 03-xlsx-summary | python | pass | 3/3 | 5 | 44007 | 2048 | 0.048208100000000004 | 15.0 |  |
| 04-api-sqlite | guion | pass | 3/3 | 15 | 340378 | 5606 | 0.17437249999999999 | 47.0 |  |
| 04-api-sqlite | python | pass | 3/3 | 5 | 50703 | 1863 | 0.040209400000000006 | 15.5 |  |
| 05-toml-cli | guion | pass | 5/5 | 8 | 148252 | 3444 | 0.11262649999999999 | 26.8 |  |
| 05-toml-cli | python | pass | 5/5 | 5 | 37929 | 1467 | 0.0304565 | 11.0 |  |
| 06-web-service | guion | pass | 3/3 | 14 | 337873 | 7413 | 0.2201148 | 121.7 |  |
| 06-web-service | python | pass | 3/3 | 5 | 40787 | 2898 | 0.05125060000000001 | 19.0 |  |
| 07-pdf-text | guion | pass | 3/3 | 11 | 223501 | 3800 | 0.1456287 | 31.0 |  |
| 07-pdf-text | python | pass | 3/3 | 5 | 54182 | 3134 | 0.061689 | 24.6 |  |
| 08-log-buckets | guion | pass | 3/3 | 10 | 195335 | 4339 | 0.14151829999999999 | 29.6 |  |
| 08-log-buckets | python | pass | 3/3 | 5 | 40053 | 1734 | 0.037196599999999996 | 13.3 |  |
| 09-join-parquet | guion | pass | 3/3 | 20 | 510859 | 10784 | 0.27237690000000003 | 72.6 |  |
| 09-join-parquet | python | pass | 3/3 | 4 | 39229 | 1614 | 0.0339177 | 18.8 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 8 | 149417 | 3540 | 0.13325589999999998 | 28.3 |  |
| 10-zip-to-targz | python | pass | 3/3 | 4 | 41263 | 1882 | 0.0409239 | 15.3 |  |
| 11-ledger-money | guion | pass | 3/3 | 9 | 154717 | 4513 | 0.128696 | 31.1 |  |
| 11-ledger-money | python | pass | 3/3 | 5 | 37829 | 1394 | 0.029485900000000002 | 11.1 |  |
| 12-jwt | guion | pass | 7/7 | 9 | 197645 | 5817 | 0.16468850000000002 | 43.9 |  |
| 12-jwt | python | pass | 7/7 | 5 | 42377 | 3245 | 0.0567091 | 21.9 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_TYPE_FIELD: 31
- E_NAME_DUPLICATE: 5
- E_SYNTAX: 4
- E_FSTRING_HOLE: 2
- E_NAME_UNKNOWN: 2
- R_RESULT_UNWRAP: 2
- E_STMT_EXPR: 1
- E_STRING_ESCAPE: 1
- E_TYPE_INDEX: 1
- {"builtins":[],"capabilities":{"grant_model":"exact hostname; network access is denied when no grant is present","manifest_key":"[network].hosts","required_for_entry":false,"run_option":"guion run --allow-http-host HOST","runtime_supplied_urls_require_an_explicit_hostname_grant":true},"functions":[{"effects":[],"host_calls":[],"name":"parquet_keys_none","parameters":[],"profile_requirements":[],"r: 1
