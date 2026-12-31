# Agent trial: first-baseline

- model: sonnet
- guion: guion 0.17.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 14 | 315277 | 5152 | 0.20694909999999997 | 43.0 |  |
| 01-csv-report | python | pass | 4/4 | 5 | 37663 | 1206 | 0.027249300000000004 | 10.3 |  |
| 05-toml-cli | guion | pass | 5/5 | 11 | 239083 | 6034 | 0.1913541 | 45.1 |  |
| 05-toml-cli | python | pass | 5/5 | 11 | 64598 | 2404 | 0.04979 | 17.6 |  |

guion: 2 of 2 passed.
python: 2 of 2 passed.

## Guion failures to triage

None in this run.

## Guion errors seen, all runs

- E_NAME_UNKNOWN: 3
- E_STMT_EXPR: 1
