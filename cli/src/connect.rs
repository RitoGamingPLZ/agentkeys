//! Copy-paste MCP setup snippets for supported AI coding agents.

use clap::ValueEnum;
use serde_json::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ClientKind {
    ClaudeCode,
    Codex,
    T3Code,
    Cursor,
    Opencode,
    Antigravity,
    Windsurf,
    Cline,
    Kimi,
    Json,
}

pub struct Snippet {
    pub label: &'static str,
    pub hint: &'static str,
    pub code: String,
    pub gitignore_warning: bool,
}

/// Render the MCP configuration snippet for `client`.
pub fn render(client: ClientKind, url: &str, token: &str) -> Snippet {
    let auth = format!("Bearer {token}");
    let pretty = |v: serde_json::Value| serde_json::to_string_pretty(&v).unwrap();
    match client {
        ClientKind::ClaudeCode => Snippet {
            label: "Claude Code",
            hint: "Run this in the project folder:",
            code: format!(
                "claude mcp add --transport http agentkeys {url} --header \"Authorization: {auth}\""
            ),
            gitignore_warning: false,
        },
        ClientKind::T3Code => Snippet {
            label: "T3 Code",
            hint: "In T3 Code, use the Claude Code or Codex project config below (Claude Code shown):",
            code: format!(
                "claude mcp add --transport http agentkeys {url} --header \"Authorization: {auth}\""
            ),
            gitignore_warning: false,
        },
        ClientKind::Codex => Snippet {
            label: "Codex",
            hint: "Put this in .codex/config.toml in the project folder. Codex must trust the project.",
            code: format!(
                "[mcp_servers.agentkeys]\nurl = \"{url}\"\nhttp_headers = {{ Authorization = \"{auth}\" }}\ntool_timeout_sec = 150"
            ),
            gitignore_warning: true,
        },
        ClientKind::Cursor => Snippet {
            label: "Cursor",
            hint: "Put this in .cursor/mcp.json in the project folder:",
            code: pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "url": url,
                        "headers": { "Authorization": auth }
                    }
                }
            })),
            gitignore_warning: true,
        },
        ClientKind::Opencode => Snippet {
            label: "OpenCode",
            hint: "Put this in opencode.json in the project folder:",
            code: pretty(json!({
                "mcp": {
                    "agentkeys": {
                        "type": "remote",
                        "url": url,
                        "oauth": false,
                        "headers": { "Authorization": auth },
                        "timeout": 150000
                    }
                }
            })),
            gitignore_warning: true,
        },
        ClientKind::Antigravity => Snippet {
            label: "Antigravity",
            hint: "Put this in .agents/mcp_config.json in the project folder:",
            code: pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "serverUrl": url,
                        "headers": { "Authorization": auth }
                    }
                }
            })),
            gitignore_warning: true,
        },
        ClientKind::Windsurf => Snippet {
            label: "Windsurf",
            hint: "Put this in ~/.codeium/windsurf/mcp_config.json:",
            code: pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "serverUrl": url,
                        "headers": { "Authorization": auth }
                    }
                }
            })),
            gitignore_warning: true,
        },
        ClientKind::Cline => Snippet {
            label: "Cline",
            hint: "Add this entry to Cline's MCP settings JSON (streamableHttp):",
            code: pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "type": "streamableHttp",
                        "url": url,
                        "headers": { "Authorization": auth }
                    }
                }
            })),
            gitignore_warning: true,
        },
        ClientKind::Kimi => Snippet {
            label: "Kimi",
            hint: "Run this. Kimi then uses this role in every project:",
            code: format!(
                "kimi mcp add --transport http --header \"Authorization:{auth}\" agentkeys {url}"
            ),
            gitignore_warning: false,
        },
        ClientKind::Json => Snippet {
            label: "Generic HTTP MCP client",
            hint: "Most MCP clients accept this HTTP config:",
            code: pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "type": "http",
                        "url": url,
                        "headers": { "Authorization": auth }
                    }
                }
            })),
            gitignore_warning: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_client_renders_url_and_bearer_token() {
        let url = "http://127.0.0.1:47321/mcp";
        let token = "ak_test_token";
        for client in [
            ClientKind::ClaudeCode,
            ClientKind::Codex,
            ClientKind::T3Code,
            ClientKind::Cursor,
            ClientKind::Opencode,
            ClientKind::Antigravity,
            ClientKind::Windsurf,
            ClientKind::Cline,
            ClientKind::Kimi,
            ClientKind::Json,
        ] {
            let s = render(client, url, token);
            assert!(s.code.contains(url), "{:?}: {}", client, s.code);
            assert!(s.code.contains(token), "{:?}: {}", client, s.code);
        }
    }

    #[test]
    fn json_clients_emit_valid_json() {
        let url = "http://127.0.0.1:47321/mcp";
        let token = "ak_placeholder";
        for client in [
            ClientKind::Cursor,
            ClientKind::Opencode,
            ClientKind::Antigravity,
            ClientKind::Windsurf,
            ClientKind::Cline,
            ClientKind::Json,
        ] {
            let s = render(client, url, token);
            let parsed: serde_json::Value = serde_json::from_str(&s.code).unwrap();
            assert!(parsed.is_object());
        }
    }
}
