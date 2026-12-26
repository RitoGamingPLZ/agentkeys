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

## Windsurf (Devin Desktop)

Add to `~/.config/devin/mcp_config.json` (Windows: `%APPDATA%\devin\mcp_config.json`; older Windsurf builds: `~/.codeium/windsurf/mcp_config.json`). The file is yours, not the project's, so every project then uses this role:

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

## Kimi Code

Add to `.kimi-code/mcp.json` in your project folder:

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

## VS Code (GitHub Copilot)

Add to `~/.copilot/mcp-config.json`. The token stays out of your repository, and every project then uses this role:

```json
{
  "mcpServers": {
    "agentkeys": {
      "type": "http",
      "url": "http://127.0.0.1:47321/mcp",
      "headers": {
        "Authorization": "Bearer <ROLE_TOKEN>"
      },
      "tools": ["*"]
    }
  }
}
```

## Zed

Run `zed: open settings file` and add to your user settings. The token stays out of your repository, and every project then uses this role:

```json
{
  "context_servers": {
    "agentkeys": {
      "url": "http://127.0.0.1:47321/mcp",
      "headers": {
        "Authorization": "Bearer <ROLE_TOKEN>"
      }
    }
  }
}
```

## Continue

Continue is no longer maintained. Add `.continue/mcpServers/agentkeys.yaml` in your project folder:

```yaml
name: agentkeys
version: 0.0.1
schema: v1
mcpServers:
  - name: agentkeys
    type: streamable-http
    url: http://127.0.0.1:47321/mcp
    requestOptions:
      headers:
        Authorization: "Bearer ${{ secrets.AGENTKEYS_TOKEN }}"
```

Put the token in `.continue/.env` and keep that file out of git:

```
AGENTKEYS_TOKEN=<ROLE_TOKEN>
```

## Roo Code

The Roo Code extension was shut down in May 2026. For installs you still use, add to `.roo/mcp.json` in your project folder:

```json
{
  "mcpServers": {
    "agentkeys": {
      "type": "streamable-http",
      "url": "http://127.0.0.1:47321/mcp",
      "headers": {
        "Authorization": "Bearer <ROLE_TOKEN>"
      }
    }
  }
}
```

## Gemini CLI

Add to `.gemini/settings.json` in your project folder:

```json
{
  "mcpServers": {
    "agentkeys": {
      "httpUrl": "http://127.0.0.1:47321/mcp",
      "headers": {
        "Authorization": "Bearer ${AGENTKEYS_TOKEN}"
      }
    }
  }
}
```

Put the token in `.gemini/.env` and keep that file out of git:

```
AGENTKEYS_TOKEN=<ROLE_TOKEN>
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

Teach your agent to check `list_presets`, call `proxy_http`, use `request_role` and `request_access`, and stop asking for raw API keys:

- **Claude Code plugin:**
  ```
  /plugin marketplace add RitoGamingPLZ/agentkeys
  /plugin install agentkeys@agentkeys
  ```
- **Standalone skill (`SKILL.md`):** copy [`skills/agentkeys/`](../skills/agentkeys/) into your agent's skills directory (for example `~/.claude/skills/agentkeys`).

## Verify the connection

When a key is missing, the agent calls `request_access` and waits. In the app, **Add secret** opens the form with all but the key filled in: paste the key, check the address and the access, and save. The agent then goes on by itself.

A token gives the agent one default role. When a task needs more, the agent calls `request_role` and you allow another role of the same project for that session, or always.

Ask your agent: *"List the presets available through agentkeys."* It should call `list_presets` and show only the secrets granted to that role. No secret values are ever returned.
