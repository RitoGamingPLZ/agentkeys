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
    #[value(name = "vscode")]
    VsCode,
    Zed,
    Continue,
    RooCode,
    GeminiCli,
    Json,
}

pub struct Snippet {
    pub label: &'static str,
    pub hint: &'static str,
    pub code: String,
    /// A file and the line to put in it, for clients whose config can read
    /// the token from there instead of holding it.
    pub env: Option<(&'static str, String)>,
    pub gitignore_warning: bool,
}

/// The variable the configs with an [`Snippet::env`] line read.
const TOKEN_VAR: &str = "AGENTKEYS_TOKEN";

/// Render the MCP configuration snippet for `client`.
pub fn render(client: ClientKind, url: &str, token: &str) -> Snippet {
    let auth = format!("Bearer {token}");
    let pretty = |v: serde_json::Value| serde_json::to_string_pretty(&v).unwrap();
    let env_line = || format!("{TOKEN_VAR}={token}");
    // A command, or a file of the person's own outside the project.
    let private = |label, hint, code| Snippet {
        label,
        hint,
        code,
        env: None,
        gitignore_warning: false,
    };
    // A file in the project that holds the token.
    let in_project = |label, hint, code| Snippet {
        label,
        hint,
        code,
        env: None,
        gitignore_warning: true,
    };
    let claude_add = || {
        format!(
            "claude mcp add --transport http agentkeys {url} --header \"Authorization: {auth}\""
        )
    };
    match client {
        ClientKind::ClaudeCode => private(
            "Claude Code",
            "Run this in the project folder:",
            claude_add(),
        ),
        ClientKind::T3Code => private(
            "T3 Code",
            "In T3 Code, use the Claude Code or Codex project config below (Claude Code shown):",
            claude_add(),
        ),
        ClientKind::Codex => in_project(
            "Codex",
            "Put this in .codex/config.toml in the project folder. Codex must trust the project.",
            format!(
                "[mcp_servers.agentkeys]\nurl = \"{url}\"\nhttp_headers = {{ Authorization = \"{auth}\" }}\ntool_timeout_sec = 150"
            ),
        ),
        ClientKind::Cursor => in_project(
            "Cursor",
            "Put this in .cursor/mcp.json in the project folder:",
            pretty(json!({
                "mcpServers": {
                    "agentkeys": { "url": url, "headers": { "Authorization": auth } }
                }
            })),
        ),
        ClientKind::Opencode => in_project(
            "OpenCode",
            "Put this in opencode.json in the project folder:",
            pretty(json!({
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
        ),
        ClientKind::Antigravity => in_project(
            "Antigravity",
            "Put this in .agents/mcp_config.json in the project folder:",
            pretty(json!({
                "mcpServers": {
                    "agentkeys": { "serverUrl": url, "headers": { "Authorization": auth } }
                }
            })),
        ),
        ClientKind::Windsurf => private(
            "Windsurf (Devin Desktop)",
            "Put this in ~/.config/devin/mcp_config.json (Windows: %APPDATA%\\devin\\mcp_config.json; older Windsurf: ~/.codeium/windsurf/mcp_config.json). It holds the role token, and every project then uses this role.",
            pretty(json!({
                "mcpServers": {
                    "agentkeys": { "serverUrl": url, "headers": { "Authorization": auth } }
                }
            })),
        ),
        ClientKind::Cline => in_project(
            "Cline",
            "Add this entry to Cline's MCP settings JSON (streamableHttp):",
            pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "type": "streamableHttp",
                        "url": url,
                        "headers": { "Authorization": auth }
                    }
                }
            })),
        ),
        ClientKind::Kimi => in_project(
            "Kimi Code",
            "Put this in .kimi-code/mcp.json in the project folder:",
            pretty(json!({
                "mcpServers": {
                    "agentkeys": { "url": url, "headers": { "Authorization": auth } }
                }
            })),
        ),
        ClientKind::VsCode => private(
            "VS Code (GitHub Copilot)",
            "Put this in ~/.copilot/mcp-config.json. It holds the role token, and every project then uses this role.",
            pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "type": "http",
                        "url": url,
                        "headers": { "Authorization": auth },
                        "tools": ["*"]
                    }
                }
            })),
        ),
        ClientKind::Zed => private(
            "Zed",
            "Add this to Zed's user settings (command \"zed: open settings file\"). It holds the role token, and every project then uses this role.",
            pretty(json!({
                "context_servers": {
                    "agentkeys": { "url": url, "headers": { "Authorization": auth } }
                }
            })),
        ),
        ClientKind::Continue => Snippet {
            label: "Continue",
            hint: "Put this in .continue/mcpServers/agentkeys.yaml in the project folder:",
            code: format!(
                "name: agentkeys\nversion: 0.0.1\nschema: v1\nmcpServers:\n  - name: agentkeys\n    type: streamable-http\n    url: {url}\n    requestOptions:\n      headers:\n        Authorization: \"Bearer ${{{{ secrets.{TOKEN_VAR} }}}}\""
            ),
            env: Some((".continue/.env", env_line())),
            gitignore_warning: false,
        },
        ClientKind::RooCode => in_project(
            "Roo Code",
            "Put this in .roo/mcp.json in the project folder:",
            pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "type": "streamable-http",
                        "url": url,
                        "headers": { "Authorization": auth }
                    }
                }
            })),
        ),
        ClientKind::GeminiCli => Snippet {
            label: "Gemini CLI",
            hint: "Put this in .gemini/settings.json in the project folder:",
            code: pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "httpUrl": url,
                        "headers": { "Authorization": format!("Bearer ${{{TOKEN_VAR}}}") }
                    }
                }
            })),
            env: Some((".gemini/.env", env_line())),
            gitignore_warning: false,
        },
        ClientKind::Json => in_project(
            "Generic HTTP MCP client",
            "Most MCP clients accept this HTTP config:",
            pretty(json!({
                "mcpServers": {
                    "agentkeys": {
                        "type": "http",
                        "url": url,
                        "headers": { "Authorization": auth }
                    }
                }
            })),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const URL: &str = "http://127.0.0.1:47321/mcp";
    const TOKEN: &str = "ak_test_token";

    /// The `agentkeys` server entry of a client's config, parsed with the
    /// parser of its format.
    fn entry(client: ClientKind) -> Value {
        let code = render(client, URL, TOKEN).code;
        match client {
            ClientKind::Codex => {
                let v: toml::Value = toml::from_str(&code).unwrap();
                serde_json::to_value(v).unwrap()["mcp_servers"]["agentkeys"].clone()
            }
            ClientKind::Continue => {
                let v: Value = serde_yaml::from_str(&code).unwrap();
                assert_eq!(v["schema"], "v1");
                v["mcpServers"][0].clone()
            }
            _ => {
                let v: Value = serde_json::from_str(&code).unwrap();
                let key = match client {
                    ClientKind::Opencode => "mcp",
                    ClientKind::Zed => "context_servers",
                    _ => "mcpServers",
                };
                v[key]["agentkeys"].clone()
            }
        }
    }

    #[test]
    fn every_config_file_has_the_exact_url_and_header() {
        for &client in ClientKind::value_variants() {
            if matches!(
                client,
                ClientKind::ClaudeCode | ClientKind::T3Code // commands
            ) {
                let code = render(client, URL, TOKEN).code;
                assert!(code.contains(&format!(" agentkeys {URL} ")), "{code}");
                assert!(
                    code.ends_with(&format!("\"Authorization: Bearer {TOKEN}\"")),
                    "{code}"
                );
                continue;
            }
            let e = entry(client);
            let url = match client {
                ClientKind::Antigravity | ClientKind::Windsurf => &e["serverUrl"],
                ClientKind::GeminiCli => &e["httpUrl"],
                _ => &e["url"],
            };
            assert_eq!(url, URL, "{client:?}");
            let header = match client {
                ClientKind::Codex => &e["http_headers"]["Authorization"],
                ClientKind::Continue => &e["requestOptions"]["headers"]["Authorization"],
                _ => &e["headers"]["Authorization"],
            };
            let want = match client {
                ClientKind::Continue => "Bearer ${{ secrets.AGENTKEYS_TOKEN }}".to_string(),
                ClientKind::GeminiCli => "Bearer ${AGENTKEYS_TOKEN}".to_string(),
                _ => format!("Bearer {TOKEN}"),
            };
            assert_eq!(header, &Value::String(want), "{client:?}");
        }
    }

    #[test]
    fn transport_words_match_each_client() {
        for (client, word) in [
            (ClientKind::VsCode, "http"),
            (ClientKind::Json, "http"),
            (ClientKind::Cline, "streamableHttp"),
            (ClientKind::Continue, "streamable-http"),
            (ClientKind::RooCode, "streamable-http"),
            (ClientKind::Opencode, "remote"),
        ] {
            assert_eq!(entry(client)["type"], word, "{client:?}");
        }
    }

    #[test]
    fn token_appears_once_and_only_where_intended() {
        for &client in ClientKind::value_variants() {
            let s = render(client, URL, TOKEN);
            assert!(!s.label.contains(TOKEN) && !s.hint.contains(TOKEN));
            match s.env {
                Some((file, line)) => {
                    assert!(file.ends_with(".env"));
                    assert_eq!(line, format!("AGENTKEYS_TOKEN={TOKEN}"), "{client:?}");
                    assert!(!s.code.contains(TOKEN), "{client:?}");
                }
                None => assert_eq!(s.code.matches(TOKEN).count(), 1, "{client:?}"),
            }
        }
    }
}
