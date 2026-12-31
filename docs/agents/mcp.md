# `guion mcp`: Guion for an agent host

`guion mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server over standard input and output: JSON-RPC 2.0, one message per line. Configure it in an agent host that starts local servers:

```json
{
  "mcpServers": {
    "guion": { "command": "guion", "args": ["mcp"] }
  }
}
```

The shape of the file around `command` and `args` depends on the host. If `guion` is not on the host's `PATH`, give the binary's full path.

The command is in release 0.18.0 and later; if `guion mcp` says `unknown command`, the installed binary does not have it yet.

## Tools

| Tool | Arguments | Returns |
| --- | --- | --- |
| `guion_reference` | `section` (optional) | With none, [the core reference](guion-core.md), at most 32 KiB. A heading gives that section of [the full reference](guion-reference.md) or of the core; `full` gives the whole full reference, about 170 KB. |
| `guion_doc` | `name` (optional) | With none, the standard-library modules. `std:json` gives what `guion doc std:json` prints; `std:json.json_parse`, `json_parse` or `len` gives one signature and, where there is one, what it does. |
| `guion_check` | `source` or `path` | The `guion check --json` report: `guion_check_report`, or `guion_diagnostic` with a code, line and column. |
| `guion_fmt` | `source` or `path` | The formatted text. No file is changed. |
| `guion_inspect` | `path` | The `guion inspect --json` report: the effects the program can reach, and how they compare with the grants in `guion.toml`. |

The reports are described by [cli-reports.schema.json](cli-reports.schema.json).

## Limits

- **No tool runs a program.** Running stays a `guion run` or `guion test` command, with its grants.
- A relative `path` is resolved against the folder the host started the server in.
- `source` is compiled alone in a private temporary folder, so it can import `std:` modules but not local files or packages. Use `path` for a program in a project.
- `guion_check` on a project does what `guion check` does, including refreshing a path dependency that was edited since it was installed. A template-backed project also generates its modules when compiled.
- `path` is not confined to the project: the server reads what the user who started it can read.
- A message longer than 16 MiB is refused. JSON-RPC batches (arrays) are refused.
