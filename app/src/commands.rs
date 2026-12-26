//! What the app's windows may ask for. A secret's value only ever comes in;
//! no command returns one. A role's token goes out once, when it is made.

use crate::{App, CHANGED, sync_tray, windows};
use agentkeys_broker::{Answer, Grant, Pending, SecretEntry, server};
use mcp_warden_core::audit::AuditEvent;
use mcp_warden_core::error::WardenError;
use mcp_warden_core::secret::Secret;
use serde::Serialize;
use std::collections::BTreeMap;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_autostart::ManagerExt;

type Done<T = ()> = Result<T, String>;

#[derive(Serialize)]
pub struct RoleView {
    id: String,
    project: String,
    name: String,
    grants: BTreeMap<String, Grant>,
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
    secrets: Vec<SecretEntry>,
    roles: Vec<RoleView>,
    pending: Vec<Pending>,
}

#[tauri::command(async)]
pub fn overview(app: AppHandle, state: State<'_, App>) -> Overview {
    let broker = state.broker().ok();
    let book = broker.as_ref().map(|b| b.book()).unwrap_or_default();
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
        secrets: book.secret,
        // Without the token's hash: the window has no use for it.
        roles: book
            .role
            .into_iter()
            .map(|r| RoleView {
                id: r.id(),
                project: r.project,
                name: r.name,
                grants: r.grants,
            })
            .collect(),
        pending: broker.map(|b| b.approvals.list()).unwrap_or_default(),
    }
}

#[tauri::command(async)]
pub fn activity(state: State<'_, App>) -> Done<Vec<AuditEvent>> {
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
    Ok(state.broker()?.approvals.answer(id, answer))
}

#[tauri::command(async)]
pub fn set_paused(app: AppHandle, state: State<'_, App>, paused: bool) -> Done {
    let done = state.broker()?.set_paused(paused).map_err(say);
    changed(&app);
    done
}

#[tauri::command(async)]
pub fn set_autostart(app: AppHandle, on: bool) -> Done {
    autostart(&app, on)?;
    changed(&app);
    Ok(())
}

#[tauri::command(async)]
pub fn accept_outside_change(app: AppHandle, state: State<'_, App>) -> Done {
    state.broker()?.accept_outside_change().map_err(say)?;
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
    windows::open_main(&app);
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
