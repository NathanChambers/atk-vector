---
name: atk-vector
description: Use atk-vector to create, edit and export vector drawings, inspect contours and register artwork for other tools.
---

# atk-vector

## Connect

Prefer direct atk-vector MCP calls. Use `list_workspaces` if the session is unknown. Call `select_workspace` with the absolute project root in `project` and the session ID in `session`. Set `create:true` only for a new session, then use the native creation command. Check `current_workspace` when resuming and reselect when switching projects.

## Discover

Read `help` with `topic:"workflow"` for authoring guidance. Use `schema` to list commands or pass `name` for parameters.

## Execute

Pass one native JSON command in `execute.request` or a list in `batch.commands`. Use `preview` for inline images. Check results before retrying. Scripts may submit commands and handle results. Try native operations first and limit scripted authoring to demonstrated gaps. Report any fallback.

If MCP is unavailable, send JSON to `atk-vector-cli --project DIR --session ID` via stdin.
