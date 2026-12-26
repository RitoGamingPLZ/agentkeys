//! What the app's windows may ask for. A secret's value only ever comes in;
//! no command returns one. A role's token goes out once, when it is made.

use crate::{App, CHANGED, sync_tray, windows};
use agentkeys_broker::{
    Activity, Answer, Grant, Pending, PendingKind, SecretEntry, VaultState, server,
};
use chrono::{DateTime, Utc};
use mcp_warden_core::error::WardenError;
use mcp_warden_core::secret::Secret;
use serde::Serialize;
use std::collections::BTreeMap;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_autostart::ManagerExt;

type Done<T = ()> = Result<T, String>;

#[derive(Serialize)]
pub struct SecretView {
    #[serde(flatten)]
    entry: SecretEntry,
    /// `false`: the person has to enter the value again.
    has_value: bool,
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
    let mut pending = broker
        .as_ref()
        .map(|b| b.approvals.list())
        .unwrap_or_default();
    pending.retain(|p| unlocked || !matches!(p.kind, PendingKind::Call { .. }));
    Overview {
        ready: broker.is_some(),
        problem: state.problem.lock().unwrap().clone(),
        paused: broker.as_ref().is_some_and(|b| b.paused()),
        changed_outside: broker.as_ref().is_some_and(|b| b.changed_outside()),
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        url: format!("http://127.0.0.1:{}/mcp", server::DEFAULT_PORT),
        folder: broker
            .as_ref()
            .map(|b| b.dir().display().to_string())
            .unwrap_or_default(),
        version: env!("CARGO_PKG_VERSION"),
        vault,
        unlocked_until: broker.as_ref().and_then(|b| b.unlocked_until()),
        unlock_minutes: broker.as_ref().map_or(1440, |b| b.unlock_minutes()),
        secrets: book
            .secret
            .into_iter()
            .map(|entry| SecretView {
                has_value: broker.as_ref().is_some_and(|b| b.has_value(&entry)),
                entry,
            })
            .collect(),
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

#[tauri::command(async)]
pub fn activity(state: State<'_, App>) -> Done<Vec<Activity>> {
    state.broker()?.recent_activity(200).map_err(say)
}

#[tauri::command(async)]
pub fn save_secret(
    app: AppHandle,
    state: State<'_, App>,
    entry: SecretEntry,
    value: Option<String>,
    is_new: bool,
) -> Done {
    let value = value.filter(|v| !v.is_empty()).map(Secret::new);
    state
        .broker()?
        .save_secret(entry, value, is_new)
        .map_err(say)?;
    changed(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn delete_secret(app: AppHandle, state: State<'_, App>, name: String) -> Done {
    state.broker()?.delete_secret(&name).map_err(say)?;
    changed(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn add_role(
    app: AppHandle,
    state: State<'_, App>,
    project: String,
    name: String,
    grants: BTreeMap<String, Grant>,
) -> Done<String> {
    let token = state
        .broker()?
        .add_role(&project, &name, grants)
        .map_err(say)?;
    changed(&app);
    Ok(token)
}

#[tauri::command(async)]
pub fn set_grants(
    app: AppHandle,
    state: State<'_, App>,
    id: String,
    grants: BTreeMap<String, Grant>,
) -> Done {
    state.broker()?.set_grants(&id, grants).map_err(say)?;
    changed(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn new_role_token(app: AppHandle, state: State<'_, App>, id: String) -> Done<String> {
    let token = state.broker()?.new_role_token(&id).map_err(say)?;
    changed(&app);
    Ok(token)
}

#[tauri::command(async)]
pub fn delete_role(app: AppHandle, state: State<'_, App>, id: String) -> Done {
    state.broker()?.delete_role(&id).map_err(say)?;
    changed(&app);
    Ok(())
}

/// `false`: the question was no longer open, so nothing was approved.
#[tauri::command(async)]
pub fn answer(state: State<'_, App>, id: u64, answer: Answer) -> Done<bool> {
    state.broker()?.answer(id, answer).map_err(say)
}

#[tauri::command(async)]
pub fn set_paused(app: AppHandle, state: State<'_, App>, paused: bool) -> Done {
    let done = state.broker()?.set_paused(paused).map_err(say);
    changed(&app);
    done
}

#[tauri::command(async)]
pub fn set_autostart(app: AppHandle, state: State<'_, App>, on: bool) -> Done {
    if state.broker()?.vault_state() != VaultState::Unlocked {
        return Err("Unlock agentkeys first".into());
    }
    autostart(&app, on)?;
    changed(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn accept_outside_change(app: AppHandle, state: State<'_, App>) -> Done<Vec<String>> {
    let reconnect = state.broker()?.accept_outside_change().map_err(say)?;
    changed(&app);
    Ok(reconnect)
}

#[tauri::command(async)]
pub fn dismiss_port_warning(app: AppHandle, state: State<'_, App>) -> Done {
    state.broker()?.dismiss_port_warning().map_err(say)?;
    changed(&app);
    Ok(())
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
pub fn create_vault(app: AppHandle, state: State<'_, App>, password: String) -> Done {
    let password = Secret::new(password);
    let done = state.broker()?.create_vault(&password).map_err(say);
    changed(&app);
    done
}

#[tauri::command(async)]
pub fn unlock(app: AppHandle, state: State<'_, App>, password: String) -> Done {
    let password = Secret::new(password);
    state.broker()?.unlock(&password).map_err(say)?;
    changed(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn lock(app: AppHandle, state: State<'_, App>) -> Done {
    state.broker()?.lock();
    changed(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn change_password(state: State<'_, App>, current: String, new: String) -> Done {
    let (current, new) = (Secret::new(current), Secret::new(new));
    state.broker()?.change_password(&current, &new).map_err(say)
}

#[tauri::command(async)]
pub fn set_unlock_minutes(app: AppHandle, state: State<'_, App>, minutes: u32) -> Done {
    state.broker()?.set_unlock_minutes(minutes).map_err(say)?;
    changed(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn reset_vault(app: AppHandle, state: State<'_, App>) -> Done {
    let done = state.broker()?.reset_vault().map_err(say);
    changed(&app);
    done
}

#[tauri::command(async)]
pub fn set_role_terminal(app: AppHandle, state: State<'_, App>, id: String, on: bool) -> Done {
    state.broker()?.set_role_terminal(&id, on).map_err(say)?;
    changed(&app);
    Ok(())
}

pub fn autostart(app: &AppHandle, on: bool) -> Done {
    let auto = app.autolaunch();
    // Turning it off when it was never on is an error on some systems.
    if auto.is_enabled().unwrap_or(false) == on {
        return Ok(());
    }
    if on { auto.enable() } else { auto.disable() }.map_err(|e| e.to_string())
}

fn changed(app: &AppHandle) {
    sync_tray(app);
    let _ = app.emit(CHANGED, ());
}

/// The error as the person should read it. mcp-warden's errors carry no
/// secret value.
fn say(e: WardenError) -> String {
    match e {
        WardenError::Validation(m) | WardenError::Config(m) => m,
        other => other.to_string(),
    }
}
