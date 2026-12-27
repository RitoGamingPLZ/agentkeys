use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

fn cli() -> Command {
    Command::cargo_bin("agentkeys-cli").expect("the binary is built")
}

#[test]
fn help_and_version_work() {
    cli()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("agentkeys-cli"));
    cli()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("serve"))
        .stdout(predicate::str::contains("connect"))
        .stdout(predicate::str::contains("vault"));
}

#[test]
fn status_json_works_in_empty_dir() {
    let dir = TempDir::new().unwrap();
    let out = cli()
        .args(["--dir", dir.path().to_str().unwrap(), "status", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let value: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(value["url"], "http://127.0.0.1:47321/mcp");
    assert!(value.get("vault").is_some());
    assert!(value.get("secrets").is_none());
    assert!(value.get("roles").is_none());
}

#[test]
fn connect_prints_snippet_without_unlocking() {
    cli()
        .args(["connect", "shop/builder", "--client", "claude-code"])
        .assert()
        .success()
        .stdout(predicate::str::contains("claude mcp add"))
        .stdout(predicate::str::contains("<ROLE_TOKEN>"));

    cli()
        .args(["connect", "shop/builder", "--client", "codex"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[mcp_servers.agentkeys]"))
        .stdout(predicate::str::contains(".gitignore"));
}

#[test]
fn connect_rejects_bad_role_format() {
    cli()
        .args(["connect", "not-a-role"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("<project>/<name>"));
}

#[test]
fn connect_prints_each_added_client_with_url_and_header_shape() {
    let url = "http://127.0.0.1:47321/mcp";
    for (client, header, key) in [
        (
            "vscode",
            "\"Authorization\": \"Bearer <ROLE_TOKEN>\"",
            "\"mcpServers\"",
        ),
        (
            "zed",
            "\"Authorization\": \"Bearer <ROLE_TOKEN>\"",
            "\"context_servers\"",
        ),
        (
            "continue",
            "Authorization: \"Bearer ${{ secrets.AGENTKEYS_TOKEN }}\"",
            "streamable-http",
        ),
        (
            "roo-code",
            "\"Authorization\": \"Bearer <ROLE_TOKEN>\"",
            "streamable-http",
        ),
        (
            "gemini-cli",
            "\"Authorization\": \"Bearer ${AGENTKEYS_TOKEN}\"",
            "\"httpUrl\"",
        ),
    ] {
        cli()
            .args(["connect", "shop/builder", "--client", client])
            .assert()
            .success()
            .stdout(predicate::str::contains(url))
            .stdout(predicate::str::contains(header))
            .stdout(predicate::str::contains(key));
    }
}

#[test]
fn update_help_describes_the_check_switch() {
    cli()
        .args(["update", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--check"))
        .stdout(predicate::str::contains("newer release"));
}

#[test]
fn connect_puts_the_placeholder_in_the_env_line_only() {
    for client in ["continue", "gemini-cli"] {
        cli()
            .args(["connect", "shop/builder", "--client", client])
            .assert()
            .success()
            .stdout(predicate::str::contains("AGENTKEYS_TOKEN=<ROLE_TOKEN>"))
            .stdout(predicate::str::contains("keep that file out of git"))
            .stdout(predicate::str::contains("Bearer <ROLE_TOKEN>").not());
    }
}
