# OpenCode with a free model

The first round with another vendor's agent and model: OpenCode 2.2.5 with `opencode/deepseek-v4.1-flash-free`, guion 0.18.0, the core reference.

The free usage limit was reached before task 12, so `12-jwt` was not attempted in either language; its two FAIL rows are the limit, not the agent's work. Of the eleven tasks attempted, both languages passed eleven.

| eleven tasks | pass | turns | tokens |
|---|---|---:|---:|
| Guion | 11/11 | 222 | 2.65M |
| Python | 11/11 | 125 | 1.18M |

Turns here are tool calls plus the closing report, which is not how Claude Code counts them, so compare the two languages within this round and not this round with the others. 0.73M of Python's tokens are one task, `07-pdf-text`, where the agent copied a PDF library into the folder (that copy is not kept here); Guion did that task in 26 turns against 35.

The Guion errors of this round have not been read one by one.
