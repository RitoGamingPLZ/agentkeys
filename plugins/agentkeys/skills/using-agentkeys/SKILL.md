---
name: using-agentkeys
description: Use whenever a task needs an API key, token, or external HTTP API call and the `agentkeys` MCP server is connected. Calls `list_presets`, `proxy_http`, and `request_access` so secrets stay encrypted in the user's vault and never enter chat.
---

# Using agentkeys

Follow the canonical skill instructions at [`skills/agentkeys/SKILL.md`](../../../skills/agentkeys/SKILL.md):

1. Call `list_presets` before any external HTTP API call. Never ask the user to paste an API key or vault password into chat.
2. Invoke `proxy_http` with a preset from `list_presets` (`<secret>.read` for GET/HEAD, `<secret>.write` for changes, or `<secret>` when both are `allow`).
3. If no preset matches, call `request_access` with `service`, `reason`, and optional `url`.
4. Wait for approvals (terminal elicitation or `agentkeys-ask` popup). Respect denials and cooldowns (do not loop-retry).
5. Never read another project's role token or suggest bypassing allow-lists.
