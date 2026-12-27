---
name: using-agentkeys
description: Use whenever a task needs an API key, token, or external HTTP API call and the `agentkeys` MCP server is connected. Calls `list_presets`, `proxy_http`, `request_role`, and `request_access` so secrets stay encrypted in the user's vault and never enter chat.
---

# Using agentkeys

Follow the canonical skill instructions at [`skills/agentkeys/SKILL.md`](../../../../skills/agentkeys/SKILL.md):

1. Call `list_presets` before any external HTTP API call. Never ask the user to paste an API key or vault password into chat.
2. Invoke `proxy_http` with a preset from `list_presets` (`<secret>.read` for GET/HEAD, `<secret>.write` for changes, or `<secret>` when both are `allow`).
3. If the task needs more access than `list_presets` shows, call `request_role` (no arguments lists your project's roles; `role` and `reason` ask the user for one, for this session).
4. If no preset or role matches, call `request_access` with `service`, `reason`, and optional `url`, `name`, `needs` (`read` or `change`), `auth` and `auth_name`. Never put a key in any of them. It waits for the answer: after `granted` or `done` call `list_presets`; on `waiting` tell the user and call it again with the same service, or check `list_presets` when they say it is done.
5. Wait for approvals (terminal elicitation or `agentkeys-ask` popup). Respect denials and cooldowns (do not loop-retry).
6. Never read another project's role token or suggest bypassing allow-lists.
