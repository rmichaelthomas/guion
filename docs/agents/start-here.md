# Start here: programming Guion

This guide is for an agent that needs to build a small program in Guion without relying on this conversation. Guion is pre-release; the [current status](../status.md) describes what is and is not verified.

Read the [core reference](guion-core.md) first: the whole language, the common built-ins and every standard-library module on one page. Everything else is one command away: `guion doc --search WORD`, `guion doc std:MODULE` and `guion doc NAME`, where the name may be a keyword such as `match` (`guion doc --list` is the long full list of modules). The [full agent reference](guion-reference.md) has every signature, the error codes and the recipes in one file; search it rather than reading it through.

## Get the `guion` command

On macOS, and on Linux with glibc (release archives are built and verified for Debian 12):

```sh
curl -fsSL https://raw.githubusercontent.com/rmichaelthomas/guion/main/distribution/get-guion.sh | sh
```

The script downloads the latest release for the machine, checks its SHA-256 and installs it under `~/.local`, so `~/.local/bin` must be on `PATH`. On Windows, download the `.zip` from the [releases page](https://github.com/rmichaelthomas/guion/releases). No Rust is needed, and Python is not required to compile or run a core Guion program. To build from this repository instead, see [Build from source](#build-from-source).

## First program

```sh
guion --version
guion new hello-guion
cd hello-guion
guion check
guion test
guion run .
```

The starter prints `Hello, Guion!`. Normal Guion source runs use the compiler inside the `guion` binary. Guion has compiled itself, and that compiler is kept as a historical proof that nothing builds or checks. Do not use Python to compile Guion source.

## Mental model

- A source file is a module. Functions declare parameter and return types; local values are inferred from their initial value.
- `let` creates an immutable binding. `var` creates a mutable binding, changed with `set`.
- `Option[T]` means a value may be absent. `Result[T, E]` means an operation may succeed or fail. Use `match`, or postfix `?` inside a function that returns a compatible `Result`; reserve `unwrap` for values whose success was already established.
- Lists and maps are immutable values; update operations return a new value.
- Updating a list, map or text through a helper (`set m = bump(m, key)`, with `return map_set(m, ...)` inside) is done in place when the result goes back into the same variable. Storing the result in a different variable (`let t = bump(m, key)`) keeps the old value alive, so each call copies it: correct, but slow for large values in a loop.
- File, network, environment, and clock operations follow explicit host permissions. Network and clock access are denied unless granted.
- Guion is a real programming language with structured syntax. “Plain English” is the goal for the learning experience and diagnostics, not a promise that arbitrary English is executable code.

The [language contract](../../language/spec.md) is the authority on implemented syntax and runtime behavior. The [built-in signature catalog](../../language/builtin-signatures.json), [standard-library source](../../language/stdlib/), and [host API contract](../../language/host-api.md) are the API sources of truth.

## Inspect effects and grants

Run `guion inspect --json src/main.gu` to see the statically reachable effects, such as `filesystem.read`, `filesystem.write`, `network.http`, and `clock.read`. The report follows reachable calls and `parallel_map` workers in the compiled program; it does not run the program. The compiler can identify that an HTTP operation is reachable, but it cannot know which host a runtime-supplied URL from `args()` will name.

The caller controls permissions. A project can list exact hostnames in `guion.toml` under `[network].hosts`; a caller can add a one-run host with `guion run --allow-http-host api.example.test`. In JSON, `required_effects` lists the reachable categories, `manifest_grants` identifies the adjacent manifest and its declared hosts/clock setting, and `grant_assessment` describes what those declarations establish. A runtime-supplied URL is reported as `present_but_target_dynamic` even when the manifest has hosts; no manifest means a later CLI grant is `unknown_external_runner`. The CLI grants and file roots passed to a later `run` are not supplied to `inspect`. The runtime checks the URL host and redirects against its grants. Host matching does not replace operating-system egress controls: DNS rebinding and network isolation remain host responsibilities.

Import `std:http` to use `http_request_bytes`, the typed `HttpResponse` record, and `std:http.http_response_json`; `std:types` remains a compatibility re-export. `http_request_bytes` returns status, headers, and a byte-preserving body. Use `http_response_text` when you need checked UTF-8 text, or `std:http.http_response_json` to parse JSON from the response bytes without creating an intermediate text value. The older `http_request` returns a checked JSON envelope. Non-success HTTP status remains in the response record; decoding and JSON parse failures are returned as typed errors.

For date grouping, `std:time.format_utc_date(instant)` returns the instant's UTC calendar date as `YYYY-MM-DD` without creating a full timestamp.

For text files, import `std:fs` and use `fs_read_text(path)` when you want filesystem failures returned as `StdError` with the requested path attached. The lower-level `read_text(path)` built-in returns `FileError`.

## Project layout

`guion new DIRECTORY` creates `guion.toml`, `README.md`, and `src/main.gu`. The manifest names the project entry point. Relative module imports stay within the project root. New source files use `.gu`; `guion build` writes a `.gub` artifact by default. The lock file is `guion.lock`; local generated state is in `.guion/`.

## Everyday commands

From inside the project directory:

```sh
guion fmt src/main.gu
guion lint src/main.gu
guion test
guion doc std:json
guion doc src/main.gu
guion build src/main.gu
guion package . --output ../hello-package
guion verify-package ../hello-package
```

`check`, `test` and `run` accept a source file or a project directory. For a structured command result, add `--json` where supported. For example, use `guion check --json src/main.gu`, `guion run --json src/main.gu`, and `guion doc --json src/main.gu`. Check and run diagnostics return a stable code and source location in JSON. The current report kinds and versions are in [`index.json`](index.json); their envelope schema and source-backed integration tests are linked there.

An agent host can also reach `check`, `fmt`, `doc`, `inspect` and the reference through [`guion mcp`](mcp.md), a command of release 0.18.0 and later.

`guion run` reuses a project-local compiled source cache when its source graph, lock state, standard library, compiler identity, target, and runtime grants match. The cache is stored under `.guion/cache/` and is ignored by Git. Use `guion run --no-cache TARGET` to force source compilation, or `guion cache clean [PROJECT]` to remove Guion-managed cache entries. Deleting `.guion/cache/` is safe; Guion recreates entries as needed.

## Common mistakes

- Every function parameter and result needs a type. `main` must return `Int` or `Unit`.
- Use `var` plus `set` when reassigning a name; `let` cannot be reassigned.
- Empty lists and maps need an expected type, such as `let names: List[Text] = []`.
- Integer and `Float64` values do not convert implicitly. Convert JSON numbers explicitly with the typed JSON helpers.
- Only `pub` functions and records are visible from an imported project module. Imports are relative and must remain inside the project.
- Filesystem access is limited to the project/artifact root and any roots passed with `--file-root`. Network examples need a grant for the exact hostname. A grant is permission to make a request, not proof that the remote service is trustworthy.
- Unsupported syntax should produce a diagnostic. Check the language contract instead of assuming Python syntax or behavior is available.

## When Python interoperability is needed

The default core profile does not discover or run Python. An optional CLI build can enable `python-interop` for declared external calls. Use it only when a project has a specific Python dependency or API it needs to keep; the bridge adds a managed interpreter and packaging requirements. See [compatibility and migration](../compatibility-and-migrations.md).

For offline app packaging, provide an installed matching interpreter with `GUION_PYTHON_INSTALL_DIR`, a preloaded uv cache with `GUION_PYTHON_CACHE_DIR`, and set `UV_OFFLINE=1` to forbid downloads. The cache is copied into the app as a whole; a project-scoped cache keeps unrelated wheels out of the bundle. See the [command reference](../reference.md), the [managed native-wheel package report](../../evaluation/completion/results/real-task-sprint/2026-10-27-current-format-managed-package-analysis.md), and the [Feed Digest pure-Python package report](../../evaluation/completion/results/real-task-sprint/2026-10-27-feed-digest-managed-package.md).

## Runnable agent recipes

[`recipes.md`](recipes.md) links to five runnable programs: file/data processing, HTTP with a host grant, SQLite plus TOML, bounded concurrent work, and four deliberate failure paths. Their paths and expected outputs also appear in [`index.json`](index.json).

## Build from source

This is for an agent working on the repository, or one that needs a change newer than the latest release. From the repository root, with Rust and Cargo:

```sh
cargo build --release --locked -p guion-cli
./target/release/guion --version
```

Use `./target/release/guion` wherever this guide says `guion`, or run it through Cargo: `cargo run --locked -p guion-cli -- check path/to/main.gu`.
