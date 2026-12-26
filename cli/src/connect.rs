//! Copy-paste MCP setup snippets for supported AI coding agents.

use clap::ValueEnum;
use serde_json::{Value, json};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum ClientKind {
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

pub(crate) struct Snippet {
    pub(crate) label: &'static str,
    pub(crate) hint: &'static str,
    pub(crate) code: Zeroizing<String>,
    /// A file and the line to put in it, for clients whose config can read
    /// the token from there instead of holding it.
    pub(crate) env: Option<(&'static str, Zeroizing<String>)>,
    pub(crate) gitignore_warning: bool,
}

/// The variable the configs with an [`Snippet::env`] line read.
const TOKEN_VAR: &str = "AGENTKEYS_TOKEN";

/// Render the MCP configuration snippet for `client`.
pub(crate) fn render(client: ClientKind, url: &str, token: &str) -> Snippet {
    let (label, hint) = words(client);
    let auth = Zeroizing::new(format!("Bearer {token}"));
    Snippet {
        label,
        hint,
        code: code(client, url, &auth),
        env: env_file(client).map(|file| {
            let line = Zeroizing::new(format!("{TOKEN_VAR}={token}"));
            (file, line)
        }),
        gitignore_warning: holds_token_in_project(client),
    }
}

/// The client's name, and where its snippet goes.
fn words(client: ClientKind) -> (&'static str, &'static str) {
    match client {
        ClientKind::ClaudeCode => ("Claude Code", "Run this in the project folder:"),
        ClientKind::T3Code => (
            "T3 Code",
            "In T3 Code, use the Claude Code or Codex project config below (Claude Code shown):",
        ),
        ClientKind::Codex => (
            "Codex",
            "Put this in .codex/config.toml in the project folder. Codex must trust the project.",
        ),
        ClientKind::Cursor => (
            "Cursor",
            "Put this in .cursor/mcp.json in the project folder:",
        ),
        ClientKind::Opencode => (
            "OpenCode",
            "Put this in opencode.json in the project folder:",
        ),
        ClientKind::Antigravity => (
            "Antigravity",
            "Put this in .agents/mcp_config.json in the project folder:",
        ),
        ClientKind::Windsurf => (
            "Windsurf (Devin Desktop)",
            "Put this in ~/.config/devin/mcp_config.json (Windows: %APPDATA%\\devin\\mcp_config.json; older Windsurf: ~/.codeium/windsurf/mcp_config.json). It holds the role token, and every project then uses this role.",
        ),
        ClientKind::Cline => (
            "Cline",
            "Add this entry to Cline's MCP settings JSON (streamableHttp):",
        ),
        ClientKind::Kimi => (
            "Kimi Code",
            "Put this in .kimi-code/mcp.json in the project folder:",
        ),
        ClientKind::VsCode => (
            "VS Code (GitHub Copilot)",
            "Put this in ~/.copilot/mcp-config.json. It holds the role token, and every project then uses this role.",
        ),
        ClientKind::Zed => (
            "Zed",
            "Add this to Zed's user settings (command \"zed: open settings file\"). It holds the role token, and every project then uses this role.",
        ),
        ClientKind::Continue => (
            "Continue",
            "Put this in .continue/mcpServers/agentkeys.yaml in the project folder:",
        ),
        ClientKind::RooCode => (
            "Roo Code",
            "Put this in .roo/mcp.json in the project folder:",
        ),
        ClientKind::GeminiCli => (
            "Gemini CLI",
            "Put this in .gemini/settings.json in the project folder:",
        ),
        ClientKind::Json => (
            "Generic HTTP MCP client",
            "Most MCP clients accept this HTTP config:",
        ),
    }
}

/// Where the client reads the token from, if its config need not hold it.
fn env_file(client: ClientKind) -> Option<&'static str> {
    match client {
        ClientKind::Continue => Some(".continue/.env"),
        ClientKind::GeminiCli => Some(".gemini/.env"),
        ClientKind::ClaudeCode
        | ClientKind::Codex
        | ClientKind::T3Code
        | ClientKind::Cursor
        | ClientKind::Opencode
        | ClientKind::Antigravity
        | ClientKind::Windsurf
        | ClientKind::Cline
        | ClientKind::Kimi
        | ClientKind::VsCode
        | ClientKind::Zed
        | ClientKind::RooCode
        | ClientKind::Json => None,
    }
}

/// Whether the snippet is a file in the project that holds the token. The
/// others are a command, a file of the person's own outside the project, or
/// read the token from an env file.
fn holds_token_in_project(client: ClientKind) -> bool {
    match client {
        ClientKind::Codex
        | ClientKind::Cursor
        | ClientKind::Opencode
        | ClientKind::Antigravity
        | ClientKind::Cline
        | ClientKind::Kimi
        | ClientKind::RooCode
        | ClientKind::Json => true,
        ClientKind::ClaudeCode
        | ClientKind::T3Code
        | ClientKind::Windsurf
        | ClientKind::VsCode
        | ClientKind::Zed
        | ClientKind::Continue
        | ClientKind::GeminiCli => false,
    }
}

/// The command or config text itself. `auth` is the whole header value.
fn code(client: ClientKind, url: &str, auth: &str) -> Zeroizing<String> {
    Zeroizing::new(match client {
        ClientKind::ClaudeCode | ClientKind::T3Code => format!(
            "claude mcp add --transport http agentkeys {url} --header \"Authorization: {auth}\""
        ),
        ClientKind::Codex => format!(
            "[mcp_servers.agentkeys]\nurl = \"{url}\"\nhttp_headers = {{ Authorization = \"{auth}\" }}\ntool_timeout_sec = 150"
        ),
        ClientKind::Continue => format!(
            "name: agentkeys\nversion: 0.0.1\nschema: v1\nmcpServers:\n  - name: agentkeys\n    type: streamable-http\n    url: {url}\n    requestOptions:\n      headers:\n        Authorization: \"Bearer ${{{{ secrets.{TOKEN_VAR} }}}}\""
        ),
        // The `Value` tree holds the token and is not zeroized: it lives only
        // until the text is made, which is printed to stdout right after.
        ClientKind::Cursor
        | ClientKind::Opencode
        | ClientKind::Antigravity
        | ClientKind::Windsurf
        | ClientKind::Cline
        | ClientKind::Kimi
        | ClientKind::VsCode
        | ClientKind::Zed
        | ClientKind::RooCode
        | ClientKind::GeminiCli
        | ClientKind::Json => serde_json::to_string_pretty(&json_config(client, url, auth))
            .expect("valid JSON value serializes"),
    })
}

/// The config of the clients that read JSON.
fn json_config(client: ClientKind, url: &str, auth: &str) -> Value {
    let headers = json!({ "Authorization": auth });
    let (key, server) = match client {
        ClientKind::Cursor | ClientKind::Kimi => {
            ("mcpServers", json!({ "url": url, "headers": headers }))
        }
        ClientKind::Antigravity | ClientKind::Windsurf => (
            "mcpServers",
            json!({ "serverUrl": url, "headers": headers }),
        ),
        ClientKind::Zed => ("context_servers", json!({ "url": url, "headers": headers })),
        ClientKind::Opencode => (
            "mcp",
            json!({
                "type": "remote",
                "url": url,
                "oauth": false,
                "headers": headers,
                "timeout": 150_000
            }),
        ),
        ClientKind::Cline => (
            "mcpServers",
            json!({ "type": "streamableHttp", "url": url, "headers": headers }),
        ),
        ClientKind::RooCode => (
            "mcpServers",
            json!({ "type": "streamable-http", "url": url, "headers": headers }),
        ),
        ClientKind::VsCode => (
            "mcpServers",
            json!({ "type": "http", "url": url, "headers": headers, "tools": ["*"] }),
        ),
        // The token stays in the env file.
        ClientKind::GeminiCli => (
            "mcpServers",
            json!({
                "httpUrl": url,
                "headers": { "Authorization": format!("Bearer ${{{TOKEN_VAR}}}") }
            }),
        ),
        ClientKind::Json => (
            "mcpServers",
            json!({ "type": "http", "url": url, "headers": headers }),
        ),
        ClientKind::ClaudeCode | ClientKind::T3Code | ClientKind::Codex | ClientKind::Continue => {
            unreachable!("{client:?} has no JSON config")
        }
    };
    json!({ key: { "agentkeys": server } })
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
                let code = render(client, URL, TOKEN).code.to_string();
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
                    assert!(std::path::Path::new(file).ends_with(".env"));
                    assert_eq!(*line, format!("AGENTKEYS_TOKEN={TOKEN}"), "{client:?}");
                    assert!(!s.code.contains(TOKEN), "{client:?}");
                }
                None => assert_eq!(s.code.matches(TOKEN).count(), 1, "{client:?}"),
            }
        }
    }
}
