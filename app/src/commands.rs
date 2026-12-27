//! What the windows may ask for. A secret's value only ever comes in; no
//! command returns one. A role's token goes out once, when it is made.

use crate::Core;
use crate::update::{self, UpdateView};
use agentkeys_broker::{
    Activity, Answer, Broker, Grant, Pending, PendingKind, SecretEntry, SessionInfo, VaultState,
    server,
};
use agentkeys_channel::{Command, Hidden, Program, Window};
use auto_launch::{AutoLaunch, AutoLaunchBuilder};
use chrono::{DateTime, Utc};
use mcp_warden_core::error::WardenError;
use mcp_warden_core::secret::Secret;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

type Done<T = ()> = Result<T, String>;

#[derive(Serialize)]
struct SecretView {
    #[serde(flatten)]
    entry: SecretEntry,
    /// `false`: the person has to enter the value again. `None`: the
    /// credential store did not say.
    has_value: Option<bool>,
}

#[derive(Serialize)]
struct RoleView {
    id: String,
    project: String,
    name: String,
    grants: BTreeMap<String, Grant>,
    terminal: bool,
    also: Vec<String>,
}

#[derive(Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "what the screens show, not states"
)]
struct Overview {
    /// `false`: the data or the credential store could not be opened.
    ready: bool,
    problem: Option<String>,
    paused: bool,
    changed_outside: bool,
    autostart: bool,
    url: String,
    folder: String,
    version: &'static str,
    vault: VaultState,
    unlocked_until: Option<DateTime<Utc>>,
    unlock_minutes: u32,
    secrets: Vec<SecretView>,
    roles: Vec<RoleView>,
    pending: Vec<Pending>,
    sessions: Vec<SessionInfo>,
    /// Another program had the server's port, and the person has not
    /// dismissed that.
    port_warning: bool,
    update: UpdateView,
}

/// Do what `from` asked. The channel already checked that it may ask that.
#[expect(clippy::too_many_lines, reason = "one arm per command")]
pub(crate) fn run(core: &Arc<Core>, from: Program, command: Command) -> Done<Value> {
    let broker = || core.broker();
    match command {
        Command::Overview {} => out(overview(core)),
        Command::Pending {} => {
            let broker = broker().ok();
            let vault = broker
                .as_ref()
                .map_or(VaultState::Locked, |b| b.vault_state());
            out(questions(broker.as_ref(), vault))
        }
        Command::Activity {} => {
            let recent: Vec<Activity> = broker()?.recent_activity(200).map_err(say)?;
            out(recent)
        }
        Command::SaveSecret {
            entry,
            value,
            is_new,
            question,
            grant,
        } => save_secret(&broker()?, entry, value, is_new, question, grant),
        Command::DeleteSecret { name } => out(broker()?.delete_secret(&name).map_err(say)?),
        Command::AddRole {
            project,
            name,
            grants,
        } => out(broker()?
            .add_role(&project, &name, read(grants)?)
            .map_err(say)?),
        Command::SetGrants { id, grants } => {
            out(broker()?.set_grants(&id, read(grants)?).map_err(say)?)
        }
        Command::NewRoleToken { id } => out(broker()?.new_role_token(&id).map_err(say)?),
        Command::DeleteRole { id } => out(broker()?.delete_role(&id).map_err(say)?),
        // `false`: the question was no longer open, so nothing was approved.
        Command::Answer { id, answer } => {
            let answer = match answer {
                agentkeys_channel::Answer::Once => Answer::Once,
                agentkeys_channel::Answer::Window => Answer::Window,
                agentkeys_channel::Answer::Deny => Answer::Deny,
                agentkeys_channel::Answer::Always => Answer::Always,
            };
            out(broker()?.answer(id, answer).map_err(say)?)
        }
        Command::SetPaused { paused } => out(broker()?.set_paused(paused).map_err(say)?),
        Command::SetAutostart { on } => {
            let broker = require_unlocked(core)?;
            autostart(core, on)?;
            broker.notify();
            out(())
        }
        Command::AcceptOutsideChange {} => out(broker()?.accept_outside_change().map_err(say)?),
        // Try again to open the data, for example after unlocking the keychain.
        Command::Retry {} => {
            crate::start(core);
            out(())
        }
        Command::ShowMain { question } => {
            // The question window makes room; the question stays listed.
            if from == Program::Ask {
                core.ui.close(Window::Ask);
            }
            core.open_main(true, question);
            out(())
        }
        // Set the first password. The vault is then open.
        Command::CreateVault { mut password } => {
            let password = Secret::new(std::mem::take(&mut *password));
            out(broker()?.create_vault(&password).map_err(say)?)
        }
        Command::Unlock { mut password } => {
            let password = Secret::new(std::mem::take(&mut *password));
            out(broker()?.unlock(&password).map_err(say)?)
        }
        Command::Lock {} => {
            broker()?.lock();
            out(())
        }
        Command::ChangePassword {
            mut current,
            mut new,
        } => {
            let current = Secret::new(std::mem::take(&mut *current));
            let new = Secret::new(std::mem::take(&mut *new));
            out(broker()?.change_password(&current, &new).map_err(say)?)
        }
        Command::SetUnlockMinutes { minutes } => {
            out(broker()?.set_unlock_minutes(minutes).map_err(say)?)
        }
        // Returns the roles whose agents must be connected again.
        Command::ResetVault {} => out(broker()?.reset_vault().map_err(say)?),
        Command::SetRoleTerminal { id, on } => {
            out(broker()?.set_role_terminal(&id, on).map_err(say)?)
        }
        Command::DismissPortWarning {} => out(broker()?.dismiss_port_warning().map_err(say)?),
        Command::SetSessionRoles { id, roles } => {
            out(broker()?.set_session_roles(id, roles).map_err(say)?)
        }
        Command::SetRoleAlso { id, also } => {
            out(broker()?.set_role_also(&id, also).map_err(say)?)
        }
        Command::SetCheckUpdates { on } => out(broker()?.set_check_updates(on).map_err(say)?),
        Command::CheckUpdate {} => {
            require_unlocked(core)?;
            out(update::check_now(core.clone())?)
        }
        Command::InstallUpdate {} => {
            require_unlocked(core)?;
            out(update::install_now(core.clone())?)
        }
        Command::DismissUpdate { version } => {
            require_unlocked(core)?;
            core.update
                .lock()
                .expect("update lock poisoned")
                .dismiss(version);
            core.ui.changed();
            out(())
        }
        Command::OpenReleaseNotes {} => {
            require_unlocked(core)?;
            out(update::open_found_notes(core)?)
        }
    }
}

fn require_unlocked(core: &Arc<Core>) -> Done<Arc<Broker>> {
    let broker = core.broker()?;
    if broker.vault_state() != VaultState::Unlocked {
        return Err("Unlock agentkeys first".into());
    }
    Ok(broker)
}

fn out(value: impl Serialize) -> Done<Value> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

/// An argument as the broker's own type, which refuses unknown fields.
fn read<T: DeserializeOwned>(value: Value) -> Done<T> {
    serde_json::from_value(value).map_err(|e| e.to_string())
}

fn overview(core: &Arc<Core>) -> Overview {
    let broker = core.broker().ok();
    // Before the data is open nothing is known to be unlocked.
    let vault = broker
        .as_ref()
        .map_or(VaultState::Locked, |b| b.vault_state());
    let unlocked = vault == VaultState::Unlocked;
    let book = broker
        .as_ref()
        .filter(|_| unlocked)
        .map(|b| b.book())
        .unwrap_or_default();
    let pending = questions(broker.as_ref(), vault);
    let mut problem = core.problem.lock().expect("problem lock poisoned").clone();
    let secrets = book
        .secret
        .into_iter()
        .map(|entry| {
            let has_value = broker.as_ref().and_then(|b| match b.has_value(&entry) {
                Ok(has) => Some(has),
                Err(e) => {
                    problem = Some(format!("The credential store did not answer: {}", say(e)));
                    None
                }
            });
            SecretView { entry, has_value }
        })
        .collect();
    Overview {
        ready: broker.is_some(),
        problem,
        paused: broker.as_ref().is_some_and(|b| b.paused()),
        changed_outside: broker.as_ref().is_some_and(|b| b.changed_outside()),
        autostart: autostart_is_on(core),
        url: format!("http://127.0.0.1:{}/mcp", server::DEFAULT_PORT),
        folder: broker
            .as_ref()
            .map(|b| b.dir().display().to_string())
            .unwrap_or_default(),
        version: env!("CARGO_PKG_VERSION"),
        vault,
        unlocked_until: broker.as_ref().and_then(|b| b.unlocked_until()),
        unlock_minutes: broker.as_ref().map_or(1440, |b| b.unlock_minutes()),
        secrets,
        // Without the token's hash: the window has no use for it.
        roles: book
            .role
            .into_iter()
            .map(|r| RoleView {
                id: r.id(),
                project: r.project,
                name: r.name,
                grants: r.grants,
                terminal: r.terminal,
                also: r.also,
            })
            .collect(),
        pending,
        sessions: broker
            .as_ref()
            .filter(|_| unlocked)
            .map(|b| b.sessions())
            .unwrap_or_default(),
        port_warning: broker.as_ref().is_some_and(|b| b.port_warning()),
        update: update::view(core, broker.as_ref().is_none_or(|b| b.check_updates())),
    }
}

/// A new or changed secret; with `question` and `grant`, the one an access
/// request asked for.
fn save_secret(
    broker: &Arc<Broker>,
    entry: Value,
    value: Option<Hidden>,
    is_new: bool,
    question: Option<u64>,
    grant: Option<Value>,
) -> Done<Value> {
    let entry: SecretEntry = read(entry)?;
    let value = value
        .filter(|v| !v.is_empty())
        .map(|mut v| Secret::new(std::mem::take(&mut *v)));
    match (question, grant) {
        (None, None) => broker.save_secret(entry, value, is_new),
        (Some(question), Some(grant)) if is_new => {
            let value = value.ok_or("enter the secret's value")?;
            broker.add_requested_secret(question, entry, value, read(grant)?)
        }
        _ => return Err("wrong arguments".into()),
    }
    .map_err(say)?;
    out(())
}

/// The open questions, without those about calls and roles while locked.
fn questions(broker: Option<&Arc<Broker>>, vault: VaultState) -> Vec<Pending> {
    let mut pending = broker.map(|b| b.approvals.list()).unwrap_or_default();
    pending.retain(|p| {
        vault == VaultState::Unlocked
            || !matches!(p.kind, PendingKind::Call { .. } | PendingKind::Role { .. })
    });
    pending
}

/// The entry that starts the app at login: its name, argument and kind are
/// those the app has always used.
fn launcher() -> Done<AutoLaunch> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    let exe = exe.canonicalize().map_err(|e| e.to_string())?;
    let path = exe.display().to_string();
    // An AppImage is started through its file, not from where it is mounted.
    #[cfg(target_os = "linux")]
    let path = std::env::var_os("APPIMAGE")
        .and_then(|p| p.into_string().ok())
        .unwrap_or(path);
    let mut builder = AutoLaunchBuilder::new();
    builder
        .set_app_name("agentkeys")
        .set_app_path(&path)
        .set_args(&[crate::HIDDEN]);
    #[cfg(target_os = "macos")]
    builder.set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent);
    builder.build().map_err(|e| e.to_string())
}

/// Asked of the system once, then remembered: only this app changes it.
fn autostart_is_on(core: &Core) -> bool {
    let mut known = core.autostart.lock().expect("autostart lock poisoned");
    *known.get_or_insert_with(|| launcher().is_ok_and(|a| a.is_enabled().unwrap_or(false)))
}

pub(crate) fn autostart(core: &Core, on: bool) -> Done {
    // Turning it off when it was never on is an error on some systems.
    if autostart_is_on(core) == on {
        return Ok(());
    }
    let auto = launcher()?;
    let done = if on { auto.enable() } else { auto.disable() };
    // After a failure, ask the system again.
    *core.autostart.lock().expect("autostart lock poisoned") = done.is_ok().then_some(on);
    done.map_err(|e| e.to_string())
}

/// The error as the person should read it. mcp-warden's errors carry no
/// secret value.
fn say(e: WardenError) -> String {
    match e {
        WardenError::Validation(m) | WardenError::Config(m) => m,
        other => other.to_string(),
    }
}
