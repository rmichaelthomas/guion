# Agent trial: noise-haiku

> Correction: the Guion row of `11-ledger-money` shows the last of two segments of one run. The whole run took 17 turns and 421,098 tokens, so the Guion lane took 172 turns and 4,025,825 tokens. The harness has since been changed to add the segments; see `TRIAGE.md`.

- model: haiku
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 13 | 212262 | 8955 | 0.011345029999999999 | 39.2 |  |
| 01-csv-report | python | pass | 4/4 | 6 | 39913 | 2213 | 0.00209374 | 10.8 |  |
| 02-jsonl-group | guion | pass | 3/3 | 11 | 250914 | 7227 | 0.01027871 | 34.2 |  |
| 02-jsonl-group | python | pass | 3/3 | 9 | 40654 | 2260 | 0.0022119600000000002 | 10.6 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 10 | 231557 | 7224 | 0.010768449999999999 | 31.6 |  |
| 03-xlsx-summary | python | pass | 3/3 | 7 | 53132 | 2954 | 0.0027776800000000003 | 14.1 |  |
| 04-api-sqlite | guion | pass | 3/3 | 12 | 314946 | 9865 | 0.013014389999999999 | 45.7 |  |
| 04-api-sqlite | python | pass | 3/3 | 8 | 88301 | 3874 | 0.0041644 | 20.0 |  |
| 05-toml-cli | guion | pass | 5/5 | 16 | 256712 | 9004 | 0.011765270000000001 | 39.0 |  |
| 05-toml-cli | python | pass | 5/5 | 5 | 43882 | 3386 | 0.00313665 | 14.0 |  |
| 06-web-service | guion | pass | 3/3 | 18 | 537043 | 10807 | 0.01631799 | 55.0 |  |
| 06-web-service | python | pass | 3/3 | 7 | 59870 | 5076 | 0.00443793 | 22.2 |  |
| 07-pdf-text | guion | pass | 3/3 | 15 | 324581 | 7379 | 0.01197943 | 33.3 |  |
| 07-pdf-text | python | pass | 3/3 | 6 | 54878 | 2886 | 0.00291002 | 14.5 |  |
| 08-log-buckets | guion | pass | 3/3 | 10 | 198674 | 7828 | 0.010643820000000002 | 35.9 |  |
| 08-log-buckets | python | pass | 3/3 | 8 | 57634 | 3406 | 0.0032993499999999995 | 16.2 |  |
| 09-join-parquet | guion | pass | 3/3 | 13 | 412875 | 12054 | 0.01623915 | 52.2 |  |
| 09-join-parquet | python | pass | 3/3 | 8 | 56407 | 3334 | 0.0031908099999999997 | 19.1 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 19 | 400159 | 7867 | 0.013381290000000004 | 38.8 |  |
| 10-zip-to-targz | python | pass | 3/3 | 7 | 53523 | 3123 | 0.00289689 | 16.4 |  |
| 11-ledger-money | guion | pass | 3/3 | 2 | 62545 | 737 | 0.012695529999999998 | 171.9 |  |
| 11-ledger-money | python | pass | 3/3 | 6 | 54623 | 3082 | 0.00296703 | 14.3 |  |
| 12-jwt | guion | pass | 7/7 | 18 | 465004 | 14235 | 0.0183216 | 62.3 |  |
| 12-jwt | python | pass | 7/7 | 11 | 114042 | 6074 | 0.00609963 | 26.8 |  |

guion: 12 of 12 passed.
python: 12 of 12 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_SYNTAX: 10
- E_NAME_UNKNOWN: 9
- E_STRING_ESCAPE: 3
- E_RESULT_TRY_ERROR: 1
- E_TYPE_UNKNOWN: 1
- R_JSON_TYPE: 1
- R_OUTPUT_CLOSED: 1
