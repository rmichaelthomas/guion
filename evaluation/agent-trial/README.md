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

The default agent command is the Claude Code CLI, headless, with `--safe-mode` (no CLAUDE.md, memory,
skills, hooks, plugins or MCP servers), the tools limited to Bash and file reading and editing, and
`acceptEdits`. `--agent-cmd` replaces it; `{prompt}`, `{model}`, `{max_turns}` and `{workdir}` are
filled in. The default command had not been run against a model when this was written.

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
command's JSON result; the raw output is kept.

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
copy of each final working folder under `workdirs/`. Results are committed. The copies leave out
virtual environments, caches, the sample cases and the reference file, so they stay small; check the
size before committing. Stub runs are not results: write them elsewhere with `--results-dir`.
