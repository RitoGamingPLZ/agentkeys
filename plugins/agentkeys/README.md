# agentkeys Claude Code Plugin

Installs the `agentkeys` skill so Claude Code automatically discovers role-scoped API presets with `list_presets`, calls `proxy_http`, asks for another role with `request_role` or missing access with `request_access`, and stops asking you to paste secrets into chat.

## Install

```
/plugin marketplace add RitoGamingPLZ/agentkeys
/plugin install agentkeys@agentkeys
```

Install the `agentkeys` desktop app or `agentkeys-cli` separately and connect your project role with:

```sh
claude mcp add --transport http agentkeys http://127.0.0.1:47321/mcp --header "Authorization: Bearer <ROLE_TOKEN>"
```

See [docs/agent-setup.md](../../docs/agent-setup.md) for Codex, T3 Code, Cursor, OpenCode, Antigravity, Windsurf, Cline, Kimi, VS Code (Copilot), Zed, Continue, Roo Code, and Gemini CLI.
