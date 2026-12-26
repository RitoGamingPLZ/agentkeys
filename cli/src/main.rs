//! `agentkeys-cli`: headless CLI and local MCP server sharing the desktop vault.
//!
//! Apache-2.0 licensed. Uses `agentkeys-broker` directly and never reads or
//! prints secret values or accepts vault passwords on the command line.

mod connect;
mod prompt;
mod serve;

use agentkeys_broker::keychain::AppKeychain;
use agentkeys_broker::{
    Broker, Level, SecretEntry, SendAs, UNLOCK_MINUTES, VaultState, default_data_dir, server,
};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use connect::ClientKind;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "agentkeys-cli",
    version,
    about = "Headless CLI and local MCP server for agentkeys"
)]
struct Cli {
    /// Override the agentkeys data folder (for testing or isolated setups).
    #[arg(long, global = true)]
    dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Show vault state and whether the local server is running.
    Status {
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check the credential store, config file, lock state and local port.
    Doctor,
    /// Manage the vault password and security state.
    Vault {
        #[command(subcommand)]
        action: VaultCmd,
    },
    /// Manage stored API keys (never prints secret values).
    Secret {
        #[command(subcommand)]
        action: SecretCmd,
    },
    /// Manage agent roles, grants and tokens.
    Role {
        #[command(subcommand)]
        action: RoleCmd,
    },
    /// Print MCP setup instructions for an AI coding agent.
    Connect {
        /// Role identifier: <project>/<name>.
        role: String,
        /// Target agent client.
        #[arg(long, value_enum, default_value_t = ClientKind::ClaudeCode)]
        client: ClientKind,
        /// Mint a new token for the role (stops the old token immediately).
        #[arg(long)]
        rotate: bool,
        /// Override the MCP server port in the snippet.
        #[arg(long, default_value_t = server::DEFAULT_PORT)]
        port: u16,
    },
    /// Show recent audit log events (never includes queries, bodies or secrets).
    Audit {
        /// Number of recent events to show.
        #[arg(long, default_value_t = 20)]
        last: usize,
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },
    /// Pause all agents (refuses every call until resumed).
    Pause,
    /// Resume serving agents after a pause.
    Resume,
    /// Run the local HTTP MCP server headless with interactive terminal approvals.
    Serve {
        /// Loopback port to listen on.
        #[arg(long, default_value_t = server::DEFAULT_PORT)]
        port: u16,
    },
}

#[derive(Subcommand)]
enum VaultCmd {
    /// Set the initial vault password (at least 10 characters).
    Init,
    /// Change the vault password and re-encrypt all stored values.
    ChangePassword,
    /// Set how long unlocking lasts (60, 480, 1440 or 7200 minutes).
    SetTimeout { minutes: u32 },
    /// Accept a settings file changed outside agentkeys (replaces all role tokens).
    AcceptOutsideChange,
    /// Delete every stored key and reset the vault password (keeps roles/settings).
    Reset {
        /// Confirm deleting every stored key value.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)] // parsed once
enum SecretCmd {
    /// List configured secret names and metadata (never values).
    List,
    /// Add a secret, or update an existing one with --update.
    Add {
        /// Secret name (lowercase, digits, - or _).
        name: String,
        /// Exact HTTPS API base URL the secret may be sent to.
        #[arg(long)]
        url: String,
        /// Project scope (omit for global).
        #[arg(long)]
        project: Option<String>,
        /// Short description shown to agents.
        #[arg(long, default_value = "")]
        description: String,
        /// How the API expects the secret.
        #[arg(long, value_enum, default_value_t = SendKind::Bearer)]
        send: SendKind,
        /// Header name when --send header.
        #[arg(long)]
        header_name: Option<String>,
        /// Optional prefix before the secret when --send header.
        #[arg(long)]
        header_prefix: Option<String>,
        /// Username when --send basic.
        #[arg(long)]
        basic_user: Option<String>,
        /// Query parameter name when --send query.
        #[arg(long)]
        query_name: Option<String>,
        /// Allowed whole-path regex pattern (repeatable; empty allows all paths).
        #[arg(long = "path")]
        paths: Vec<String>,
        /// Always ask in the app/terminal for every call, ignoring allow grants.
        #[arg(long)]
        always_ask: bool,
        /// Fixed header sent with every request, as 'Name: value' (repeatable).
        /// Not secret: kept and shown in clear.
        #[arg(long = "header", value_name = "NAME: VALUE")]
        headers: Vec<String>,
        /// Send bodies as form data, not JSON.
        #[arg(long)]
        form: bool,
        /// With --update: remove the fixed headers.
        #[arg(long, conflicts_with = "headers")]
        no_headers: bool,
        /// With --update: send bodies as JSON again.
        #[arg(long, conflicts_with = "form")]
        no_form: bool,
        /// Update an existing secret instead of adding a new one.
        #[arg(long)]
        update: bool,
    },
    /// Delete a secret and remove it from all roles.
    Remove { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum SendKind {
    Bearer,
    Header,
    Basic,
    Query,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum LevelArg {
    Off,
    Ask,
    Allow,
}

impl From<LevelArg> for Level {
    fn from(v: LevelArg) -> Self {
        match v {
            LevelArg::Off => Level::Off,
            LevelArg::Ask => Level::Ask,
            LevelArg::Allow => Level::Allow,
        }
    }
}

#[derive(Subcommand)]
enum RoleCmd {
    /// List roles and their secret grants.
    List,
    /// Add a role and print its one-time token and setup snippet.
    Add {
        /// Role identifier: <project>/<name>.
        role: String,
        /// Disable answering approval questions in the agent's terminal.
        #[arg(long)]
        no_terminal: bool,
        /// Agent client format for the setup snippet.
        #[arg(long, value_enum, default_value_t = ClientKind::ClaudeCode)]
        client: ClientKind,
    },
    /// Set read/write access for a secret on a role.
    Grant {
        /// Role identifier: <project>/<name>.
        role: String,
        /// Secret name.
        secret: String,
        /// Access for GET and HEAD.
        #[arg(long, value_enum)]
        read: Option<LevelArg>,
        /// Access for POST, PUT, PATCH and DELETE.
        #[arg(long, value_enum)]
        write: Option<LevelArg>,
    },
    /// Turn terminal approval questions on or off for a role.
    Terminal {
        /// Role identifier: <project>/<name>.
        role: String,
        /// on or off.
        state: String,
    },
    /// Replace a role's token and print the new setup snippet once.
    Token {
        /// Role identifier: <project>/<name>.
        role: String,
        /// Agent client format for the setup snippet.
        #[arg(long, value_enum, default_value_t = ClientKind::ClaudeCode)]
        client: ClientKind,
    },
    /// Delete a role.
    Remove {
        /// Role identifier: <project>/<name>.
        role: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let dir = resolve_dir(cli.dir)?;
    let url = format!("http://127.0.0.1:{}/mcp", server::DEFAULT_PORT);

    match cli.command {
        Commands::Status { json } => cmd_status(&dir, &url, json),
        Commands::Doctor => cmd_doctor(&dir),
        Commands::Connect {
            role,
            client,
            rotate,
            port,
        } => {
            parse_role_id(&role)?;
            let url = format!("http://127.0.0.1:{port}/mcp");
            if rotate {
                let _lock = acquire_idle_lock(&dir)?;
                let broker = open_broker(&dir)?;
                unlock_if_locked(&broker)?;
                let token = broker.new_role_token(&role)?;
                print_connect(client, &url, &token, true);
            } else {
                print_connect(client, &url, "<ROLE_TOKEN>", false);
            }
            Ok(())
        }
        Commands::Vault { action } => {
            let _lock = acquire_idle_lock(&dir)?;
            let broker = open_broker(&dir)?;
            match action {
                VaultCmd::Init => {
                    if broker.vault_state() != VaultState::New {
                        bail!("a vault password is already set");
                    }
                    let first = prompt::read_password("New vault password (10+ characters): ")?;
                    let second = prompt::read_password("Confirm password: ")?;
                    if first.expose() != second.expose() {
                        bail!("the two passwords are not the same");
                    }
                    broker.create_vault(&first)?;
                    println!("Vault created.");
                }
                VaultCmd::ChangePassword => {
                    unlock_if_locked(&broker)?;
                    let current = prompt::read_password("Current password: ")?;
                    let next = prompt::read_password("New password (10+ characters): ")?;
                    let confirm_pw = prompt::read_password("Confirm new password: ")?;
                    if next.expose() != confirm_pw.expose() {
                        bail!("the two new passwords are not the same");
                    }
                    broker.change_password(&current, &next)?;
                    println!("Password changed.");
                }
                VaultCmd::SetTimeout { minutes } => {
                    unlock_if_locked(&broker)?;
                    broker.set_unlock_minutes(minutes)?;
                    println!("Unlock duration set to {minutes} minutes.");
                }
                VaultCmd::AcceptOutsideChange => {
                    unlock_if_locked(&broker)?;
                    if !prompt::confirm(
                        "Accept outside changes to agentkeys.toml? Every role will get a new token",
                    )? {
                        bail!("cancelled");
                    }
                    let roles = broker.accept_outside_change()?;
                    println!("Accepted. Reconnect these roles: {}", roles.join(", "));
                }
                VaultCmd::Reset { yes } => {
                    if !yes
                        && !prompt::confirm(
                            "Delete EVERY stored secret value and reset the vault password?",
                        )?
                    {
                        bail!("cancelled");
                    }
                    let roles = broker.reset_vault()?;
                    println!("Vault reset. Run `agentkeys-cli vault init` to set a new password.");
                    if !roles.is_empty() {
                        println!("Roles needing new tokens: {}", roles.join(", "));
                    }
                }
            }
            Ok(())
        }
        Commands::Secret { action } => {
            let mutating = !matches!(action, SecretCmd::List);
            let _lock = if mutating {
                Some(acquire_idle_lock(&dir)?)
            } else {
                None
            };
            let broker = open_broker(&dir)?;
            unlock_if_locked(&broker)?;
            match action {
                SecretCmd::List => {
                    let book = broker.book();
                    if book.secret.is_empty() {
                        println!("No secrets configured.");
                        return Ok(());
                    }
                    for s in book.secret {
                        let scope = s.project.as_deref().unwrap_or("global");
                        let has = match broker.has_value(&s) {
                            Ok(true) => "stored",
                            Ok(false) => "MISSING",
                            Err(_) => "unknown",
                        };
                        let mut ask = String::from(if s.always_ask { " always-ask" } else { "" });
                        if s.form {
                            ask.push_str(" form");
                        }
                        for name in s.headers.keys() {
                            ask.push_str(&format!(" header:{name}"));
                        }
                        println!("{}  [{}]  {}  ({}){ask}", s.name, scope, s.base_url, has);
                    }
                }
                SecretCmd::Add {
                    name,
                    url,
                    project,
                    description,
                    send,
                    header_name,
                    header_prefix,
                    basic_user,
                    query_name,
                    paths,
                    always_ask,
                    headers,
                    form,
                    no_headers,
                    no_form,
                    update,
                } => {
                    let send =
                        build_send(send, header_name, header_prefix, basic_user, query_name)?;
                    let old = update
                        .then(|| broker.book().secret(&name).cloned())
                        .flatten();
                    let (headers, form) =
                        sent_settings(old.as_ref(), &headers, form, no_headers, no_form)?;
                    let entry = SecretEntry {
                        name: name.clone(),
                        description,
                        project,
                        base_url: url,
                        paths,
                        always_ask,
                        send,
                        headers,
                        form,
                    };
                    let value = if update {
                        if prompt::confirm("Replace the stored secret value too?")? {
                            Some(prompt::read_secret_value("New secret value: ")?)
                        } else {
                            None
                        }
                    } else {
                        Some(prompt::read_secret_value("Secret value: ")?)
                    };
                    broker.save_secret(entry, value, !update)?;
                    println!("Saved secret '{name}'.");
                }
                SecretCmd::Remove { name } => {
                    broker.delete_secret(&name)?;
                    println!("Deleted secret '{name}'.");
                }
            }
            Ok(())
        }
        Commands::Role { action } => {
            let mutating = !matches!(action, RoleCmd::List);
            let _lock = if mutating {
                Some(acquire_idle_lock(&dir)?)
            } else {
                None
            };
            let broker = open_broker(&dir)?;
            unlock_if_locked(&broker)?;
            match action {
                RoleCmd::List => {
                    let book = broker.book();
                    if book.role.is_empty() {
                        println!("No roles configured.");
                        return Ok(());
                    }
                    for r in book.role {
                        let term = if r.terminal { "on" } else { "off" };
                        let grants = if r.grants.is_empty() {
                            "none".to_string()
                        } else {
                            r.grants
                                .iter()
                                .map(|(k, g)| {
                                    format!(
                                        "{k}(r:{},w:{})",
                                        level_name(g.read),
                                        level_name(g.write)
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(", ")
                        };
                        let also = if r.also.is_empty() {
                            String::new()
                        } else {
                            format!("  also: {}", r.also.join(", "))
                        };
                        println!("{}  terminal={term}  grants: {grants}{also}", r.id());
                    }
                }
                RoleCmd::Add {
                    role,
                    no_terminal,
                    client,
                } => {
                    let (project, name) = parse_role_id(&role)?;
                    let token = broker.add_role(project, name, BTreeMap::new())?;
                    if no_terminal {
                        broker.set_role_terminal(&role, false)?;
                    }
                    println!("Created role '{role}'.");
                    print_connect(client, &url, &token, true);
                }
                RoleCmd::Grant {
                    role,
                    secret,
                    read,
                    write,
                } => {
                    parse_role_id(&role)?;
                    if read.is_none() && write.is_none() {
                        bail!("specify --read and/or --write");
                    }
                    let book = broker.book();
                    let current = book
                        .role(&role)
                        .with_context(|| format!("role '{role}' not found"))?;
                    let mut grants = current.grants.clone();
                    let mut g = grants.get(&secret).copied().unwrap_or_default();
                    if let Some(r) = read {
                        g.read = r.into();
                    }
                    if let Some(w) = write {
                        g.write = w.into();
                    }
                    if g.read == Level::Off && g.write == Level::Off {
                        grants.remove(&secret);
                    } else {
                        grants.insert(secret.clone(), g);
                    }
                    broker.set_grants(&role, grants)?;
                    println!(
                        "Updated '{role}' on '{secret}': read={}, write={}.",
                        level_name(g.read),
                        level_name(g.write)
                    );
                }
                RoleCmd::Terminal { role, state } => {
                    parse_role_id(&role)?;
                    let on = match state.to_ascii_lowercase().as_str() {
                        "on" | "true" | "yes" => true,
                        "off" | "false" | "no" => false,
                        _ => bail!("expected 'on' or 'off'"),
                    };
                    broker.set_role_terminal(&role, on)?;
                    println!(
                        "Terminal answers for '{role}': {}.",
                        if on { "on" } else { "off" }
                    );
                }
                RoleCmd::Token { role, client } => {
                    parse_role_id(&role)?;
                    let token = broker.new_role_token(&role)?;
                    println!("Rotated token for '{role}'. The old token no longer works.");
                    print_connect(client, &url, &token, true);
                }
                RoleCmd::Remove { role } => {
                    parse_role_id(&role)?;
                    broker.delete_role(&role)?;
                    println!("Deleted role '{role}'.");
                }
            }
            Ok(())
        }
        Commands::Audit { last, json } => {
            let broker = open_broker(&dir)?;
            unlock_if_locked(&broker)?;
            let events = broker.recent_activity(last)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&events)?);
                return Ok(());
            }
            if events.is_empty() {
                println!("No activity yet.");
                return Ok(());
            }
            for a in events {
                let decision = a
                    .event
                    .decision
                    .map(|d| format!("{d:?}").to_lowercase())
                    .unwrap_or_else(|| "-".into());
                let where_ = a
                    .answered_in
                    .map(|s| format!(" ({s:?})").to_lowercase())
                    .unwrap_or_default();
                println!(
                    "{}  {}  {}  {}  {}{}",
                    a.event.created_at.to_rfc3339(),
                    a.event.session.as_deref().unwrap_or("-"),
                    a.event.preset,
                    a.event.summary,
                    decision,
                    where_
                );
            }
            Ok(())
        }
        Commands::Pause => {
            let _lock = acquire_idle_lock(&dir)?;
            let broker = open_broker(&dir)?;
            unlock_if_locked(&broker)?;
            broker.set_paused(true)?;
            println!("All agents paused.");
            Ok(())
        }
        Commands::Resume => {
            let _lock = acquire_idle_lock(&dir)?;
            let broker = open_broker(&dir)?;
            unlock_if_locked(&broker)?;
            broker.set_paused(false)?;
            println!("Agents resumed.");
            Ok(())
        }
        Commands::Serve { port } => {
            let _lock = acquire_idle_lock(&dir)?;
            let broker = open_broker(&dir)?;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .max_blocking_threads(4)
                .enable_all()
                .build()?;
            runtime.block_on(serve::run(broker, port))
        }
    }
}

fn resolve_dir(override_dir: Option<PathBuf>) -> Result<PathBuf> {
    override_dir
        .or_else(default_data_dir)
        .context("could not find the account config directory; pass --dir")
}

fn open_broker(dir: &Path) -> Result<Arc<Broker>> {
    agentkeys_broker::log::init(dir);
    let kc = AppKeychain::open().context("could not open the OS credential store")?;
    Ok(Arc::new(Broker::open(dir, Arc::new(kc))?))
}

fn unlock_if_locked(broker: &Broker) -> Result<()> {
    match broker.vault_state() {
        VaultState::New => bail!("no vault exists yet. Run `agentkeys-cli vault init` first."),
        VaultState::Locked => {
            let pw = prompt::read_password("Vault password: ")?;
            broker.unlock(&pw)?;
        }
        VaultState::Unlocked => {}
    }
    Ok(())
}

fn acquire_idle_lock(dir: &Path) -> Result<File> {
    std::fs::create_dir_all(dir)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("agentkeys.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => bail!(
            "agentkeys (desktop app or `agentkeys-cli serve`) is currently running. Stop it first before making changes."
        ),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn lock_held(dir: &Path) -> bool {
    let path = dir.join("agentkeys.lock");
    if !path.exists() {
        return false;
    }
    let Ok(file) = File::options().write(true).open(path) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

fn port_open(port: u16) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
}

fn cmd_status(dir: &Path, url: &str, as_json: bool) -> Result<()> {
    let running = lock_held(dir);
    let server_up = port_open(server::DEFAULT_PORT);
    let opened = open_broker(dir).ok();
    let vault = opened
        .as_ref()
        .map(|b| match b.vault_state() {
            VaultState::New => "new",
            VaultState::Locked => "locked",
            VaultState::Unlocked => "unlocked",
        })
        .unwrap_or("unavailable");
    let paused = opened.as_ref().is_some_and(|b| b.paused());
    let changed_outside = opened.as_ref().is_some_and(|b| b.changed_outside());
    let port_warning = opened.as_ref().is_some_and(|b| b.port_warning());

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "version": env!("CARGO_PKG_VERSION"),
                "folder": dir.display().to_string(),
                "url": url,
                "ready": opened.is_some(),
                "vault": vault,
                "running": running,
                "server_reachable": server_up,
                "paused": paused,
                "changed_outside": changed_outside,
                "port_warning": port_warning,
            }))?
        );
        return Ok(());
    }

    println!("agentkeys-cli {}", env!("CARGO_PKG_VERSION"));
    println!("Folder:  {}", dir.display());
    println!("URL:     {url}");
    println!("Vault:   {vault}");
    println!("Core:    {}", if running { "running" } else { "stopped" });
    println!(
        "Server:  {}",
        if server_up { "reachable" } else { "stopped" }
    );
    if paused {
        println!("State:   paused");
    }
    if changed_outside {
        println!("Warning: agentkeys.toml changed outside the app");
    }
    if port_warning {
        println!("Warning: another program used the local port earlier");
    }
    Ok(())
}

fn cmd_doctor(dir: &Path) -> Result<()> {
    let mut problems = 0;
    println!("Data folder: {}", dir.display());
    if dir.exists() {
        println!("ok:   data folder exists");
    } else {
        println!("info: data folder not created yet (normal before first init)");
    }

    match AppKeychain::open() {
        Ok(kc) => {
            println!("ok:   OS credential store opened");
            match Broker::open(dir, Arc::new(kc)) {
                Ok(broker) => {
                    println!("ok:   agentkeys.toml parsed");
                    println!("info: vault state is {:?}", broker.vault_state());
                    if broker.changed_outside() {
                        println!("warn: agentkeys.toml changed outside agentkeys");
                        problems += 1;
                    }
                    if broker.port_warning() {
                        println!("warn: another program used port {}", server::DEFAULT_PORT);
                    }
                }
                Err(e) => {
                    println!("FAIL: could not open broker: {e}");
                    problems += 1;
                }
            }
        }
        Err(e) => {
            println!("FAIL: OS credential store unavailable: {e}");
            problems += 1;
        }
    }

    let running = lock_held(dir);
    let up = port_open(server::DEFAULT_PORT);
    println!(
        "info: core lock is {}, port {} is {}",
        if running { "held (running)" } else { "free" },
        server::DEFAULT_PORT,
        if up { "reachable" } else { "closed" }
    );
    println!(
        "info: allowed unlock durations (minutes): {}",
        UNLOCK_MINUTES
            .iter()
            .map(|m| m.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    if problems > 0 {
        bail!("doctor found {problems} problem(s)");
    }
    Ok(())
}

fn build_send(
    kind: SendKind,
    header_name: Option<String>,
    header_prefix: Option<String>,
    basic_user: Option<String>,
    query_name: Option<String>,
) -> Result<SendAs> {
    match kind {
        SendKind::Bearer => Ok(SendAs::Bearer),
        SendKind::Header => Ok(SendAs::Header {
            name: header_name.context("--header-name is required with --send header")?,
            prefix: header_prefix,
        }),
        SendKind::Basic => Ok(SendAs::Basic {
            username: basic_user.context("--basic-user is required with --send basic")?,
        }),
        SendKind::Query => Ok(SendAs::Query {
            name: query_name.context("--query-name is required with --send query")?,
        }),
    }
}

/// The headers and form switch to save. An update keeps the stored ones
/// unless told otherwise.
fn sent_settings(
    old: Option<&SecretEntry>,
    given: &[String],
    form: bool,
    no_headers: bool,
    no_form: bool,
) -> Result<(BTreeMap<String, String>, bool)> {
    let headers = if given.is_empty() {
        old.filter(|_| !no_headers)
            .map(|s| s.headers.clone())
            .unwrap_or_default()
    } else {
        eprintln!(
            "Note: header values are not encrypted and are shown in questions. \
             Do not put secrets in them."
        );
        parse_headers(given)?
    };
    let form = form || (!no_form && old.is_some_and(|s| s.form));
    Ok((headers, form))
}

/// `--header 'Name: value'`, each name once. What a name and a value may be
/// is checked when the secret is saved.
fn parse_headers(given: &[String]) -> Result<BTreeMap<String, String>> {
    let mut headers = BTreeMap::new();
    for line in given {
        let (name, value) = line
            .split_once(':')
            .context("--header must have the form 'Name: value'")?;
        let name = name.trim().to_string();
        if headers.insert(name, value.trim().to_string()).is_some() {
            bail!("--header: each name once");
        }
    }
    Ok(headers)
}

fn parse_role_id(role: &str) -> Result<(&str, &str)> {
    let (project, name) = role
        .split_once('/')
        .context("role must have the form <project>/<name>")?;
    if project.is_empty() || name.is_empty() || name.contains('/') {
        bail!("role must have the form <project>/<name>");
    }
    Ok((project, name))
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Off => "off",
        Level::Ask => "ask",
        Level::Allow => "allow",
    }
}

fn print_connect(client: ClientKind, url: &str, token: &str, one_time: bool) {
    let snippet = connect::render(client, url, token);
    if one_time {
        println!("\nCopy this now. The role token is shown only once.");
    }
    println!("\n[{}]\n{}", snippet.label, snippet.hint);
    println!("\n{}\n", snippet.code);
    if let Some((file, line)) = &snippet.env {
        println!("Put the token in {file} and keep that file out of git:\n\n{line}\n");
    }
    if snippet.gitignore_warning {
        println!("Add this file to .gitignore: it contains the role token.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_id_parsing_enforces_single_slash() {
        assert_eq!(parse_role_id("shop/builder").unwrap(), ("shop", "builder"));
        assert!(parse_role_id("shop").is_err());
        assert!(parse_role_id("/builder").is_err());
        assert!(parse_role_id("shop/").is_err());
        assert!(parse_role_id("a/b/c").is_err());
    }

    #[test]
    fn send_as_requires_matching_flag() {
        assert_eq!(
            build_send(SendKind::Bearer, None, None, None, None).unwrap(),
            SendAs::Bearer
        );
        assert!(build_send(SendKind::Header, None, None, None, None).is_err());
        assert!(build_send(SendKind::Basic, None, None, None, None).is_err());
        assert!(build_send(SendKind::Query, None, None, None, None).is_err());
        assert_eq!(
            build_send(
                SendKind::Header,
                Some("X-API-Key".into()),
                Some("Token ".into()),
                None,
                None
            )
            .unwrap(),
            SendAs::Header {
                name: "X-API-Key".into(),
                prefix: Some("Token ".into())
            }
        );
    }

    #[test]
    fn cli_never_accepts_password_argument() {
        use clap::CommandFactory;
        let cmd = Cli::command();
        for sub in cmd.get_subcommands() {
            for arg in sub.get_arguments() {
                assert_ne!(
                    arg.get_id().as_str(),
                    "password",
                    "subcommand {} must not take password via argv",
                    sub.get_name()
                );
            }
        }
    }

    #[test]
    fn an_update_keeps_headers_and_form_unless_told_otherwise() {
        let given = |line: &str| vec![line.to_string()];
        let (headers, form) =
            sent_settings(None, &given(" X-A : b:c "), true, false, false).unwrap();
        assert_eq!(headers, BTreeMap::from([("X-A".into(), "b:c".into())]));
        let old = SecretEntry {
            name: "s".into(),
            description: String::new(),
            project: None,
            base_url: "https://api.example.com".into(),
            paths: vec![],
            always_ask: false,
            form,
            send: SendAs::Bearer,
            headers,
        };
        let kept = sent_settings(Some(&old), &[], false, false, false).unwrap();
        assert_eq!(kept, (old.headers.clone(), true));
        let cleared = sent_settings(Some(&old), &[], false, true, true).unwrap();
        assert_eq!(cleared, (BTreeMap::new(), false));
        assert!(sent_settings(None, &given("no colon"), false, false, false).is_err());
        let twice = ["a: 1".to_string(), "a: 2".to_string()];
        assert!(sent_settings(None, &twice, false, false, false).is_err());
    }
}
