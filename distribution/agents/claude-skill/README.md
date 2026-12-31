# The Guion skill for Claude Code

[`guion/SKILL.md`](guion/SKILL.md) tells Claude Code how to install Guion, work through check, test and run, look up names, and grant access.

## Install

From a checkout of this repository:

```sh
mkdir -p ~/.claude/skills
cp -R distribution/agents/claude-skill/guion ~/.claude/skills/
```

That makes `~/.claude/skills/guion/SKILL.md`. Claude Code picks it up in new sessions.

## The MCP server

`guion mcp` offers the reference, `doc`, `check`, `fmt` and `inspect` as tools ([details](../../../docs/agents/mcp.md)). The command is in release 0.18.0 and later. To add it to Claude Code:

```sh
claude mcp add guion -- guion mcp
```

Or, for a host configured with a JSON file:

```json
{ "mcpServers": { "guion": { "command": "guion", "args": ["mcp"] } } }
```
