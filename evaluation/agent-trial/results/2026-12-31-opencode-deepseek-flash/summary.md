# Agent trial: opencode-deepseek-flash

- agent: opencode (opencode v2.2.5)
- model: opencode/deepseek-v4.1-flash-free
- Guion reference copied in: core
- guion: guion 0.18.0 (artifact format 119, timezone data 2026c)
- date: 2026-12-31

Not reported by this agent tool, so null: duration. It has no turn limit here; only --agent-timeout bounds a run.

| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |
|---|---|---|---|---|---|---|---|---|---|
| 01-csv-report | guion | pass | 4/4 | 20 | 289942 | 6595 | 0 | 47.7 |  |
| 01-csv-report | python | pass | 4/4 | 8 | 35234 | 845 | 0 | 9.1 |  |
| 02-jsonl-group | guion | pass | 3/3 | 14 | 147774 | 2226 | 0 | 21.3 |  |
| 02-jsonl-group | python | pass | 3/3 | 5 | 34224 | 2554 | 0 | 19.7 |  |
| 03-xlsx-summary | guion | pass | 3/3 | 14 | 129306 | 3568 | 0 | 26.2 |  |
| 03-xlsx-summary | python | pass | 3/3 | 10 | 89263 | 7605 | 0 | 43.4 |  |
| 04-api-sqlite | guion | pass | 3/3 | 19 | 240841 | 5976 | 0 | 41.0 |  |
| 04-api-sqlite | python | pass | 3/3 | 7 | 33037 | 1452 | 0 | 10.6 |  |
| 05-toml-cli | guion | pass | 5/5 | 29 | 368678 | 5364 | 0 | 42.9 |  |
| 05-toml-cli | python | pass | 5/5 | 17 | 47140 | 1545 | 0 | 13.7 |  |
| 06-web-service | guion | pass | 3/3 | 20 | 237507 | 7581 | 0 | 49.5 |  |
| 06-web-service | python | pass | 3/3 | 7 | 33261 | 1802 | 0 | 13.2 |  |
| 07-pdf-text | guion | pass | 3/3 | 26 | 250746 | 3518 | 0 | 30.5 |  |
| 07-pdf-text | python | pass | 3/3 | 35 | 730554 | 25448 | 0 | 168.3 |  |
| 08-log-buckets | guion | pass | 3/3 | 26 | 316765 | 6656 | 0 | 54.3 |  |
| 08-log-buckets | python | pass | 3/3 | 8 | 41151 | 1575 | 0 | 13.4 |  |
| 09-join-parquet | guion | pass | 3/3 | 18 | 239784 | 7298 | 0 | 48.5 |  |
| 09-join-parquet | python | pass | 3/3 | 10 | 56412 | 2294 | 0 | 28.5 |  |
| 10-zip-to-targz | guion | pass | 3/3 | 19 | 205982 | 3764 | 0 | 29.7 |  |
| 10-zip-to-targz | python | pass | 3/3 | 8 | 38546 | 1589 | 0 | 13.7 |  |
| 11-ledger-money | guion | pass | 3/3 | 17 | 216559 | 4338 | 0 | 31.4 |  |
| 11-ledger-money | python | pass | 3/3 | 10 | 36567 | 1423 | 0 | 11.4 |  |
| 12-jwt | guion | FAIL | 0/7 | - | - | - | - | 2.2 | no guion.toml at the root of the working folder / agent ended: error: {"type": "provider.free-limit", "message": "Free usage limit reached. Connect a provider or subscribe to OpenCode Go to keep going, or switch models.", "status": 429, "response": {"body": "{\"type\":\"error\",\"error\":{\"type\":\"FreeUsageLimitError\",\"message\":\"Free usage limit reached. Free mo |
| 12-jwt | python | FAIL | 0/7 | - | - | - | - | 1.2 | agent ended: error: {"type": "provider.free-limit", "message": "Free usage limit reached. Connect a provider or subscribe to OpenCode Go to keep going, or switch models.", "status": 429, "response": {"body": "{\"type\":\"error\",\"error\":{\"type\":\"FreeUsageLimitError\",\"message\":\"Free usage limit reached. Free mo |

guion: 11 of 12 passed.
python: 11 of 12 passed.

## Guion failures to triage

### 12-jwt

- case1: exit status 1, expected 0: cannot read /private/var/folders/r9/60ct76ks20z0_j2dznkytq940000gn/T/trial-case-rwsq9gs6/guion.toml: No such file or directory (os error 2)
- case2: exit status 1, expected 0: cannot read /private/var/folders/r9/60ct76ks20z0_j2dznkytq940000gn/T/trial-case-i_26mjsc/guion.toml: No such file or directory (os error 2)
- case3: exit status 1, expected 0: cannot read /private/var/folders/r9/60ct76ks20z0_j2dznkytq940000gn/T/trial-case-nd850vn9/guion.toml: No such file or directory (os error 2)


## Guion errors seen, all runs

- E_SYNTAX: 4
- E_NAME_UNKNOWN: 3
- E_FSTRING_HOLE: 2
- E_PYTHON_CONDITIONAL: 2
- E_RESULT_TRY_ERROR: 2
- E_ASSIGN_IMMUTABLE: 1
- E_MATCH_TYPE: 1
- E_RESULT_TRY_FUNCTION: 1
- E_STRING_ESCAPE: 1
