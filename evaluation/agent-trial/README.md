# Agent trial

A fresh coding agent is given a task to do in Guion; another fresh agent is given the same task in
Python. Both are scored by hidden checks. The results are used to choose what to build next in Guion.

It measures what an agent gets done, in how many turns and tokens, with what errors on the way. One
run per task and language is a single sample: read a difference as a lead to look into, not as a rate.

## Running it

    python3 evaluation/agent-trial/run_trial.py --dry-run --label check                 # no model
    python3 evaluation/agent-trial/run_trial.py --dry-run --stub-mode bad --label bad   # must all fail
    python3 evaluation/agent-trial/run_trial.py --tasks 01,05 --model sonnet --label first

`--reference core|full` chooses which Guion reference the agent is given (default `core`, the one-page
file; `full` is every signature, several times longer); the choice is in each result and the summary.
`--tasks` takes ids or their numbers; `--languages guion,python`; `--guion PATH` (default: the release
build in the main checkout, else `guion` on PATH); `--agent-timeout SECONDS`; `--results-dir DIR`.
Runs are sequential, one agent at a time. Needs `python3` and `uv`; some Python references and checks
fetch `pyarrow`, `pypdf` or `openpyxl` through uv the first time.

`--agent claude|codex|opencode` picks the agent tool (default `claude`):

    python3 evaluation/agent-trial/run_trial.py --agent codex --tasks 01 --label codex-first
    python3 evaluation/agent-trial/run_trial.py --agent opencode --model opencode/deepseek-v4.1-flash-free --label oc-first

`--model` defaults to `sonnet` for Claude Code, is left off for Codex (the plan's default) and is
required for OpenCode.

The command for Claude Code is its CLI, headless, with `--safe-mode` (no CLAUDE.md, memory,
skills, hooks, plugins or MCP servers), the tools limited to Bash and file reading and editing, and
`acceptEdits`. `--agent-cmd` replaces the command of the tool named by `--agent`, whose output is
still read as that tool's; `{prompt}`, `{model}`, `{max_turns}` and `{workdir}` are filled in.

## Codex and OpenCode

Written for Codex CLI 0.163.0 and OpenCode 2.2.5.

- **Codex** runs `codex exec --json` in its `workspace-write` sandbox with network access, so it can
  write only in the working folder and temporary folders. It gets a new `CODEX_HOME` holding only a
  link to the sign-in file, so the user's config, `AGENTS.md` and history are not loaded; skills,
  plugins, hooks, sub-agents and web search are turned off.
- **OpenCode** runs `opencode run --standalone --auto` with a new, empty `HOME`, so the user's
  `AGENTS.md`, `CLAUDE.md`, skills and sign-ins are not loaded; web fetch and search, sub-agents and
  skills are denied. Only free models, or providers that take a key from the environment, work.
  `--auto` approves every other action and there is no sandbox.

The three tools differ in their tools, system prompts and limits, so compare languages within one
tool. Comparing tools compares all of that at once. Neither Codex nor OpenCode gets a turn limit.

| | Claude Code | Codex | OpenCode |
|---|---|---|---|
| turns | as reported | tool calls + the closing report | tool calls + the closing report |
| tokens | as reported | one total per run; cached input is taken out of input | summed over steps; reasoning is added to output |
| cost | as reported | null | sum of the steps' cost (0 for a free model) |
| `duration_ms` | as reported | null (`wall_seconds` is kept) | null (`wall_seconds` is kept) |
| model requests | - | null | number of steps |

A run that does not finish has null turns and tokens. The script does not sort turns by kind
(brief, lookup, write, fix, test, other, report) for any tool; the triage notes do that by hand from
the raw `*.agent.jsonl`, which each tool writes in its own format. Codex's lists commands, file
changes and messages; reading a file is a command.

## What an agent sees

A new temporary folder holding `brief.md`, `public/` (sample cases) and `HOW-TO-RUN.md`; the Guion
lane also gets `GUION-REFERENCE.md` (the core or the full reference) and a copy of the `guion` binary, outside the repository, on PATH.
`hidden/` and `reference/` are never copied in.

## Limits of the isolation

The agent has a shell and could read anything this user can, including the reference solutions. That
is not prevented. A run whose tool calls or output name the repository or the trial's task folders is
marked **TAINTED** in the summary: discard it. A search that reads a file without showing a path would
not be noticed.

## Scoring

A run passes when every hidden case passes: exit status, standard output byte for byte, any named
output files, and for some tasks a `hidden/check.py` over a database, Parquet file or archive. The web
service task is started, sent requests and stopped. Each case runs in a fresh folder holding the
agent's program and the case's inputs.

The Guion lane also fails if there is no `guion.toml` with a `.gu` entry, or the manifest grants
process commands (a program could otherwise hand the work to Python). `.py` files the agent wrote, and
its Python commands, are recorded; using Python to inspect data is not a failure.

Guion errors are counted from `guion check|run|test|build|lint|fmt` output in the transcript; when
there is no transcript, from `guion check` of the final folder, which shows only what was left broken.
Turns, tokens (input, output, cache read, cache creation), cost and duration come from the agent
command's JSON output (see the table above); the raw output is kept.

## Tasks

`tasks/<id>/`: `brief.md`, `task.json` (turn budget, the Guion modules it `needs`, grants, and
`guion_blocked_by` when Guion cannot do it at all), `public/`, `hidden/`, `reference/guion/`,
`reference/python/`. A case folder is `case.json`, `in/`, `expected/`.

To change a case, edit `tools/make_fixtures.py`, then:

    cd evaluation/agent-trial
    uv run --script tools/make_fixtures.py
    python3 run_trial.py --write-expected     # expected outputs come from the Python references

The Guion references are written separately and must then match, so run the good stub afterwards.

## Results

`results/<date>-<label>/` holds `summary.md`, one JSON record and the raw agent output per run, and a
copy of each final working folder under `workdirs/`. Only the Markdown files are committed: the
summary, and the triage or notes written from it. The records, the raw output and the working folders
stay on the machine that ran the round and are ignored by git, since raw output can show the setup of
whoever ran it. A triage that quotes them should quote enough to stand without them. The copies leave
out virtual environments, caches, the sample cases and the reference file. Stub runs are not results: write them elsewhere with `--results-dir`.
