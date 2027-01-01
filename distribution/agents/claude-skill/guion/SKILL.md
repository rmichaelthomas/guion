---
name: guion
description: Use when writing, checking, testing or running Guion programs (`.gu` files, projects with a `guion.toml`), or when asked to build something in Guion.
---

# Writing Guion

Guion is a typed programming language with its own compiler and runtime, in one command: `guion`. It is pre-1.0. It looks a little like Python and is not Python: check names and signatures before using them.

## Install

macOS, and Linux with glibc (release archives are built and verified for Debian 12):

```sh
curl -fsSL https://raw.githubusercontent.com/rmichaelthomas/guion/main/distribution/get-guion.sh | sh
```

It installs to `~/.local`, so `~/.local/bin` must be on `PATH`. On Windows, download the `.zip` from <https://github.com/rmichaelthomas/guion/releases>. Confirm with `guion --version`.

## The loop

```sh
guion new DIR          # guion.toml, README.md and src/main.gu with one test
cd DIR
guion check            # compile without running; add --json for a stable code, line and column
guion test             # run the test_* functions
guion run . [ARGS...]  # run main
guion fmt src/main.gu  # format; --check only reports
```

`guion lint` reports unused imports, unused locals and unreachable statements. After each edit run `check`, then `test`; do not report code as working before `run` or `test` has shown it.

## Find the real names

Read the core reference first. It is one page: the whole language, the common built-ins and every standard-library module. With the install script above it is `~/.local/share/guion/guion-<platform>/share/guion/docs/agents/guion-core.md`; it is also [on GitHub](https://github.com/rmichaelthomas/guion/blob/main/docs/agents/guion-core.md).

```sh
guion doc --search WORD  # find a name across every module and built-in
guion doc std:json       # a module's functions, with signatures and what they do
guion doc json_parse     # one function or record
guion doc match          # a keyword, operator or type, with an example (after 0.18.0)
guion doc src/main.gu    # what a program declares
```

The core reference lists every module; `guion doc --list` prints the long full list.

Do not guess a function from another language. The core reference, `guion doc --search`, `guion doc --list` and `guion doc NAME` are in release 0.18.0 and later; with an older release use `guion doc std:MODULE` and search `guion-reference.md`, the full reference, which is large.

## Effects and grants

A program may read and write files under its own project folder. Other folders, the network and the clock are refused until granted.

```sh
guion inspect --json src/main.gu   # effects the program can reach, without running it
guion inspect --grants .           # what it needs against what guion.toml grants
guion run --allow-http-host api.example.org . https://api.example.org/health
guion run --file-root /tmp/data .
guion run --allow-clock .
```

A project can also list exact hostnames under `[network].hosts` in `guion.toml`. A refusal names the `guion.toml` line and the flag that would allow it. Grant only what the task needs, and tell the user what you granted. Grants limit the program; they are not an operating-system sandbox.

## Mistakes a newcomer makes

- Every function parameter and result needs a type. `main` returns `Int` or `Unit`.
- `let` cannot be reassigned. Use `var`, then `set name = value`.
- An empty list or map needs a type: `let names: List[Text] = []`.
- `Int` and `Float64` do not convert implicitly. Convert JSON numbers with the typed JSON helpers.
- Only `pub` functions and records are visible to an importing module. Imports are relative and stay inside the project.
- `Result[T, E]` and `Option[T]` are handled with `match`, or postfix `?` inside a function that returns a compatible `Result`. Use `unwrap` only when success is already established.
- A host grant must match the URL's host exactly.
- With `--file-root`, writes resolve under the last granted root.
- Python syntax and library behavior are not available unless the language says so. An unsupported form produces a diagnostic; look it up.

## MCP server

If the installed `guion` has the `mcp` command (release 0.18.0 and later), an agent host can start `guion mcp` for `guion_reference` (the core reference unless a section is asked for), `guion_doc`, `guion_check`, `guion_fmt` and `guion_inspect` without a shell. It runs no program.

```json
{ "mcpServers": { "guion": { "command": "guion", "args": ["mcp"] } } }
```
