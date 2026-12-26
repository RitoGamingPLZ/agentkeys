//! What the app's windows may ask for. A secret's value only ever comes in;
//! no command returns one. A role's token goes out once, when it is made.

use crate::{App, windows};
use agentkeys_broker::{
    Activity, Answer, Broker, Grant, Pending, PendingKind, SecretEntry, VaultState, server,
};
use chrono::{DateTime, Utc};
use mcp_warden_core::error::WardenError;
use mcp_warden_core::secret::Secret;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_autostart::ManagerExt;

type Done<T = ()> = Result<T, String>;

#[derive(Serialize)]
pub struct SecretView {
    #[serde(flatten)]
    entry: SecretEntry,
    /// `false`: the person has to enter the value again. `None`: the
    /// credential store did not say.
    has_value: Option<bool>,
}

#[derive(Serialize)]
pub struct RoleView {
    id: String,
    project: String,
    name: String,
    grants: BTreeMap<String, Grant>,
    terminal: bool,
}

#[derive(Serialize)]
pub struct Overview {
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
    /// Another program had the server's port, and the person has not
    /// dismissed that.
    port_warning: bool,
}

#[tauri::command(async)]
pub fn overview(app: AppHandle, state: State<'_, App>) -> Overview {
    let broker = state.broker().ok();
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
    let mut problem = state.problem.lock().unwrap().clone();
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
        autostart: autostart_is_on(&app),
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
            })
            .collect(),
        pending,
        port_warning: broker.as_ref().is_some_and(|b| b.port_warning()),
    }
}

/// The open questions, without those about calls while locked.
fn questions(broker: Option<&Arc<Broker>>, vault: VaultState) -> Vec<Pending> {
    let mut pending = broker.map(|b| b.approvals.list()).unwrap_or_default();
    pending
        .retain(|p| vault == VaultState::Unlocked || !matches!(p.kind, PendingKind::Call { .. }));
    pending
}

/// All the question window needs of [`overview`].
#[tauri::command(async)]
pub fn pending(state: State<'_, App>) -> Vec<Pending> {
    let broker = state.broker().ok();
    let vault = broker
        .as_ref()
        .map_or(VaultState::Locked, |b| b.vault_state());
    questions(broker.as_ref(), vault)
}

#[tauri::command(async)]
pub fn activity(state: State<'_, App>) -> Done<Vec<Activity>> {
    state.broker()?.recent_activity(200).map_err(say)
}

#[tauri::command(async)]
pub fn save_secret(
    state: State<'_, App>,
    entry: SecretEntry,
    value: Option<String>,
    is_new: bool,
) -> Done {
    let value = value.filter(|v| !v.is_empty()).map(Secret::new);
    state
        .broker()?
        .save_secret(entry, value, is_new)
        .map_err(say)
}

#[tauri::command(async)]
pub fn delete_secret(state: State<'_, App>, name: String) -> Done {
    state.broker()?.delete_secret(&name).map_err(say)
}

#[tauri::command(async)]
pub fn add_role(
    state: State<'_, App>,
    project: String,
    name: String,
    grants: BTreeMap<String, Grant>,
) -> Done<String> {
    state
        .broker()?
        .add_role(&project, &name, grants)
        .map_err(say)
}

#[tauri::command(async)]
pub fn set_grants(state: State<'_, App>, id: String, grants: BTreeMap<String, Grant>) -> Done {
    state.broker()?.set_grants(&id, grants).map_err(say)
}

#[tauri::command(async)]
pub fn new_role_token(state: State<'_, App>, id: String) -> Done<String> {
    state.broker()?.new_role_token(&id).map_err(say)
}

#[tauri::command(async)]
pub fn delete_role(state: State<'_, App>, id: String) -> Done {
    state.broker()?.delete_role(&id).map_err(say)
}

/// `false`: the question was no longer open, so nothing was approved.
#[tauri::command(async)]
pub fn answer(state: State<'_, App>, id: u64, answer: Answer) -> Done<bool> {
    state.broker()?.answer(id, answer).map_err(say)
}

#[tauri::command(async)]
pub fn set_paused(state: State<'_, App>, paused: bool) -> Done {
    state.broker()?.set_paused(paused).map_err(say)
}

#[tauri::command(async)]
pub fn set_autostart(app: AppHandle, state: State<'_, App>, on: bool) -> Done {
    let broker = state.broker()?;
    if broker.vault_state() != VaultState::Unlocked {
        return Err("Unlock agentkeys first".into());
    }
    autostart(&app, on)?;
    broker.notify();
    Ok(())
}

#[tauri::command(async)]
pub fn accept_outside_change(state: State<'_, App>) -> Done<Vec<String>> {
    state.broker()?.accept_outside_change().map_err(say)
}

#[tauri::command(async)]
pub fn dismiss_port_warning(state: State<'_, App>) -> Done {
    state.broker()?.dismiss_port_warning().map_err(say)
}

/// Try again to open the data, for example after unlocking the keychain.
#[tauri::command(async)]
pub fn retry(app: AppHandle) {
    crate::start(&app);
}

#[tauri::command(async)]
pub fn show_main(app: AppHandle) {
    windows::hide_ask(&app);
    windows::open_main(&app);
}

/// Set the first password. The vault is then open.
#[tauri::command(async)]
pub fn create_vault(state: State<'_, App>, password: String) -> Done {
    let password = Secret::new(password);
    state.broker()?.create_vault(&password).map_err(say)
}

#[tauri::command(async)]
pub fn unlock(state: State<'_, App>, password: String) -> Done {
    let password = Secret::new(password);
    state.broker()?.unlock(&password).map_err(say)
}

#[tauri::command(async)]
pub fn lock(state: State<'_, App>) -> Done {
    state.broker()?.lock();
    Ok(())
}

#[tauri::command(async)]
pub fn change_password(state: State<'_, App>, current: String, new: String) -> Done {
    let (current, new) = (Secret::new(current), Secret::new(new));
    state.broker()?.change_password(&current, &new).map_err(say)
}

#[tauri::command(async)]
pub fn set_unlock_minutes(state: State<'_, App>, minutes: u32) -> Done {
    state.broker()?.set_unlock_minutes(minutes).map_err(say)
}

/// Returns the roles whose agents must be connected again.
#[tauri::command(async)]
pub fn reset_vault(state: State<'_, App>) -> Done<Vec<String>> {
    state.broker()?.reset_vault().map_err(say)
}

#[tauri::command(async)]
pub fn set_role_terminal(state: State<'_, App>, id: String, on: bool) -> Done {
    state.broker()?.set_role_terminal(&id, on).map_err(say)
}

/// Asked of the system once, then remembered: only this app changes it.
fn autostart_is_on(app: &AppHandle) -> bool {
    let state = app.state::<App>();
    let mut known = state.autostart.lock().unwrap();
    *known.get_or_insert_with(|| app.autolaunch().is_enabled().unwrap_or(false))
}

pub fn autostart(app: &AppHandle, on: bool) -> Done {
    // Turning it off when it was never on is an error on some systems.
    if autostart_is_on(app) == on {
        return Ok(());
    }
    let auto = app.autolaunch();
    let done = if on { auto.enable() } else { auto.disable() };
    // After a failure, ask the system again.
    *app.state::<App>().autostart.lock().unwrap() = done.is_ok().then_some(on);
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
