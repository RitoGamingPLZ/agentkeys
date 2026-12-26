//! The tray app: where the person manages secrets and roles and answers
//! agents' questions. Agents reach only the broker's local server; every
//! command here is callable from the app's own two windows and nowhere else.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod guard;
mod windows;

use agentkeys_broker::keychain::AppKeychain;
use agentkeys_broker::{Broker, VaultState, server};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, Wry};

/// Passed by auto start: begin in the tray, without a window.
const HIDDEN: &str = "--hidden";

/// Told to the windows whenever anything they show may have changed.
const CHANGED: &str = "changed";

#[derive(Default)]
struct App {
    /// `None` until the data and the credential store could be opened.
    broker: RwLock<Option<Arc<Broker>>>,
    /// Held while the data is being opened.
    opening: Mutex<()>,
    /// Why there is no broker, or why agents cannot connect.
    problem: Mutex<Option<String>>,
    pause_item: Mutex<Option<CheckMenuItem<Wry>>>,
    lock_item: Mutex<Option<MenuItem<Wry>>>,
    /// Whether the app starts at login, once it was asked for: the screens
    /// want it on every change.
    autostart: Mutex<Option<bool>>,
}

impl App {
    fn broker(&self) -> Result<Arc<Broker>, String> {
        self.broker
            .read()
            .unwrap()
            .clone()
            .ok_or_else(|| "agentkeys could not open its data yet".to_string())
    }
}

/// Make glibc give memory back. By default it keeps a heap for each thread,
/// and after one large block was freed it stops returning blocks of that size.
fn keep_memory_small() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: plain settings of the allocator, before any other thread.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
}

fn main() {
    keep_memory_small();
    guard::scrub_environment();
    tauri::Builder::default()
        // First, so that a second start ends before it does anything.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            windows::open_main(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![HIDDEN]),
        ))
        .manage(App::default())
        .invoke_handler(tauri::generate_handler![
            commands::overview,
            commands::pending,
            commands::activity,
            commands::save_secret,
            commands::delete_secret,
            commands::add_role,
            commands::set_grants,
            commands::new_role_token,
            commands::delete_role,
            commands::answer,
            commands::set_paused,
            commands::set_autostart,
            commands::accept_outside_change,
            commands::retry,
            commands::show_main,
            commands::create_vault,
            commands::unlock,
            commands::lock,
            commands::change_password,
            commands::set_unlock_minutes,
            commands::reset_vault,
            commands::set_role_terminal,
            commands::dismiss_port_warning,
        ])
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            tray(app.handle())?;
            let handle = app.handle().clone();
            // Off the main thread: a locked credential store waits for the
            // person to unlock it.
            std::thread::spawn(move || start(&handle));
            if let Some(why) = guard::blocked() {
                let _ = app.tray_by_id("tray").map(|t| t.set_tooltip(Some(why)));
                guard::tell(why);
            } else if !std::env::args().any(|a| a == HIDDEN) {
                windows::open_main(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("agentkeys could not start")
        .run(|_, event| {
            // Closing the last window leaves the tray and the server.
            if let RunEvent::ExitRequested {
                api, code: None, ..
            } = event
            {
                api.prevent_exit();
            }
        });
}

/// Open the data and serve agents. Does nothing if that already happened.
fn start(app: &AppHandle) {
    let state = app.state::<App>();
    let mut first_start = false;
    let opened = fill(&state.broker, &state.opening, || {
        let dir = data_dir().ok_or_else(|| "this account has no home folder".to_string())?;
        first_start = !dir.exists();
        agentkeys_broker::log::init(&dir);
        let opened = AppKeychain::open()
            .and_then(|kc| Broker::open(&dir, Arc::new(kc)))
            .map_err(|e| e.to_string());
        if let Err(e) = &opened {
            // The first line: a parse error goes on to quote the file.
            tracing::error!(
                "could not open the data: {}",
                e.lines().next().unwrap_or("")
            );
        }
        Ok(Arc::new(opened?))
    });
    match opened {
        None => return,
        Some(Ok(broker)) => {
            *state.problem.lock().unwrap() = None;
            // On from the start; the person can turn it off in Settings.
            if first_start && !cfg!(debug_assertions) {
                let _ = commands::autostart(app, true);
            }
            sync_tray(app);
            tauri::async_runtime::spawn(serve(app.clone(), broker.clone()));
            tauri::async_runtime::spawn(broker.clone().watch_expiry());
            tauri::async_runtime::spawn(windows::follow_questions(app.clone(), broker));
        }
        Some(Err(e)) => *state.problem.lock().unwrap() = Some(e),
    }
    let _ = app.emit(CHANGED, ());
}

/// Put what `open` makes into `slot`, unless it is filled already (`None`).
/// The slot is not locked while `open` runs: a credential store waits for
/// the person, and the tray and the windows read the slot meanwhile.
fn fill<T: Clone>(
    slot: &RwLock<Option<T>>,
    opening: &Mutex<()>,
    open: impl FnOnce() -> Result<T, String>,
) -> Option<Result<T, String>> {
    let _opening = opening.lock().unwrap();
    if slot.read().unwrap().is_some() {
        return None;
    }
    let opened = open();
    if let Ok(value) = &opened {
        *slot.write().unwrap() = Some(value.clone());
    }
    Some(opened)
}

/// A copy of what is in `item`, which is not locked afterwards: a menu item
/// waits for the main thread, and the main thread may want the lock.
fn held<T: Clone>(item: &Mutex<Option<T>>) -> Option<T> {
    item.lock().unwrap().clone()
}

/// Serve agents. A port that is taken is tried again until it is free.
async fn serve(app: AppHandle, broker: Arc<Broker>) {
    loop {
        let ended = match server::bind(&broker, server::DEFAULT_PORT).await {
            Ok(listener) => {
                set_problem(&app, None);
                server::serve(broker.clone(), listener).await
            }
            Err(e) => Err(e),
        };
        let why = ended
            .err()
            .map_or("it stopped".to_string(), |e| e.to_string());
        set_problem(
            &app,
            Some(format!(
                "Agents cannot connect: port {} of this computer is not available ({why}).",
                server::DEFAULT_PORT
            )),
        );
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

fn set_problem(app: &AppHandle, problem: Option<String>) {
    let state = app.state::<App>();
    let mut current = state.problem.lock().unwrap();
    if *current != problem {
        if let Some(problem) = &problem {
            tracing::warn!("{problem}");
        }
        *current = problem;
        drop(current);
        let _ = app.emit(CHANGED, ());
    }
}

/// The account's own config folder, from the OS and not from environment
/// variables, which whoever starts the app chooses.
fn data_dir() -> Option<PathBuf> {
    let warden = mcp_warden::osenv::account_config_dir()?;
    // Windows: `<Roaming>\mcp-warden\mcp-warden\config`.
    let up = if cfg!(windows) { 3 } else { 1 };
    Some(warden.ancestors().nth(up)?.join("agentkeys"))
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open agentkeys", true, None::<&str>)?;
    let pause =
        CheckMenuItem::with_id(app, "pause", "Pause all agents", true, false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit (agents lose access)", true, None::<&str>)?;
    let lock = MenuItem::with_id(app, "lock", "Lock now", false, None::<&str>)?;
    let line = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &lock, &pause, &line, &quit])?;
    TrayIconBuilder::with_id("tray")
        .icon(tauri::include_image!("icons/32x32.png"))
        .tooltip("agentkeys")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => windows::open_main(app),
            "lock" => {
                if let Ok(broker) = app.state::<App>().broker() {
                    broker.lock();
                }
            }
            "pause" => {
                if let Ok(broker) = app.state::<App>().broker()
                    && let Err(e) = broker.set_paused(!broker.paused())
                {
                    tracing::warn!("could not pause or resume from the tray: {e}");
                }
                // A click flips the check mark, also when nothing changed.
                sync_tray(app);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                windows::open_main(tray.app_handle());
            }
        })
        .build(app)?;
    *app.state::<App>().pause_item.lock().unwrap() = Some(pause);
    *app.state::<App>().lock_item.lock().unwrap() = Some(lock);
    Ok(())
}

/// Make the tray say what is true now.
fn sync_tray(app: &AppHandle) {
    let state = app.state::<App>();
    let Ok(broker) = state.broker() else { return };
    let paused = broker.paused();
    if let Some(item) = held(&state.pause_item) {
        let _ = item.set_checked(paused);
    }
    let vault = broker.vault_state();
    if let Some(item) = held(&state.lock_item) {
        let _ = item.set_enabled(vault == VaultState::Unlocked);
    }
    let waiting = broker.approvals.list().len();
    let locked = vault == VaultState::Locked;
    let tip = match (paused, locked, waiting) {
        (true, ..) => "agentkeys: paused".to_string(),
        (false, true, 0) => "agentkeys: locked".to_string(),
        (false, true, n) => format!("agentkeys: locked, {n} waiting for you"),
        (false, false, 0) => "agentkeys".to_string(),
        (false, false, n) => format!("agentkeys: {n} waiting for you"),
    };
    let tip = guard::blocked().map_or(tip, str::to_string);
    if let Some(tray) = app.tray_by_id("tray") {
        let _ = tray.set_tooltip(Some(tip));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_is_opened_without_holding_up_its_readers() {
        let (slot, opening) = (RwLock::new(None), Mutex::new(()));
        let opened = fill(&slot, &opening, || {
            let seen = slot.try_read().expect("readers are not held up");
            assert!(seen.is_none());
            Ok(1)
        });
        assert_eq!(opened, Some(Ok(1)));
        assert_eq!(fill(&slot, &opening, || Ok(2)), None);
        assert_eq!(*slot.read().unwrap(), Some(1));
    }

    #[test]
    fn a_menu_item_is_used_without_its_lock() {
        let item = Mutex::new(Some("pause"));
        let copy = held(&item);
        assert!(item.try_lock().is_ok());
        assert_eq!(copy, Some("pause"));
    }
}
