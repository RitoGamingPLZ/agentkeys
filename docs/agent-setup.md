# Connect Your AI Coding Agent to agentkeys

Every role in `agentkeys` gets its own bearer token (`ak_...`) and connects to the same loopback HTTP MCP server:

```
http://127.0.0.1:47321/mcp
```

You can generate the exact snippet for any client from the desktop app (**Connect an agent**) or the CLI:

```sh
agentkeys-cli connect shop/builder --client claude-code
```

Replace `<ROLE_TOKEN>` with the one-time token shown when you created the role (or add `--rotate` to mint a fresh one).

> **Important:** Any config file that holds a role token should be added to `.gitignore`.

## Claude Code (also inside T3 Code)

Run in your project folder:

```sh
claude mcp add --transport http agentkeys http://127.0.0.1:47321/mcp --header "Authorization: Bearer <ROLE_TOKEN>"
```

Claude Code supports MCP elicitation, so approval prompts can appear directly in your terminal or in the native `agentkeys-ask` popup.

## OpenAI Codex (also inside T3 Code)

Add to `.codex/config.toml` in your project folder (Codex must trust the project):

```toml
[mcp_servers.agentkeys]
url = "http://127.0.0.1:47321/mcp"
http_headers = { Authorization = "Bearer <ROLE_TOKEN>" }
tool_timeout_sec = 150
```

## Cursor

Add to `.cursor/mcp.json` in your project folder:

```json
{
  "mcpServers": {
    "agentkeys": {
      "url": "http://127.0.0.1:47321/mcp",
      "headers": {
        "Authorization": "Bearer <ROLE_TOKEN>"
      }
    }
  }
}
```

## OpenCode

Add to `opencode.json` in your project folder:

```json
{
  "mcp": {
    "agentkeys": {
      "type": "remote",
      "url": "http://127.0.0.1:47321/mcp",
      "oauth": false,
      "headers": {
        "Authorization": "Bearer <ROLE_TOKEN>"
      },
      "timeout": 150000
    }
  }
}
```

## Antigravity

Add to `.agents/mcp_config.json` in your project folder:

```json
{
  "mcpServers": {
    "agentkeys": {
      "serverUrl": "http://127.0.0.1:47321/mcp",
      "headers": {
        "Authorization": "Bearer <ROLE_TOKEN>"
      }
    }
  }
}
```

## Windsurf

Add to `~/.codeium/windsurf/mcp_config.json`:

```json
{
  "mcpServers": {
    "agentkeys": {
      "serverUrl": "http://127.0.0.1:47321/mcp",
      "headers": {
        "Authorization": "Bearer <ROLE_TOKEN>"
      }
    }
  }
}
```

## Cline

Add to Cline's MCP settings JSON:

```json
{
  "mcpServers": {
    "agentkeys": {
      "type": "streamableHttp",
      "url": "http://127.0.0.1:47321/mcp",
      "headers": {
        "Authorization": "Bearer <ROLE_TOKEN>"
      }
    }
  }
}
```

## Kimi

```sh
kimi mcp add --transport http --header "Authorization:Bearer <ROLE_TOKEN>" agentkeys http://127.0.0.1:47321/mcp
```

## Generic HTTP MCP client

```json
{
  "mcpServers": {
    "agentkeys": {
      "type": "http",
      "url": "http://127.0.0.1:47321/mcp",
      "headers": {
        "Authorization": "Bearer <ROLE_TOKEN>"
      }
    }
  }
}
```

## Install the agent skill

Teach your agent to check `list_presets`, call `proxy_http`, use `request_access`, and stop asking for raw API keys:

- **Claude Code plugin:**
  ```
  /plugin marketplace add RitoGamingPLZ/agentkeys
  /plugin install agentkeys@agentkeys
  ```
- **Standalone skill (`SKILL.md`):** copy [`skills/agentkeys/`](../skills/agentkeys/) into your agent's skills directory (for example `~/.claude/skills/agentkeys`).

## Verify the connection

Ask your agent: *"List the presets available through agentkeys."* It should call `list_presets` and show only the secrets granted to that role. No secret values are ever returned.
