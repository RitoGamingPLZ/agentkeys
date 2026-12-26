//! The main window of agentkeys, a web view. It holds no data of its own:
//! every question goes to the core, which started this program and ends it.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../guard.rs"]
mod guard;

use agentkeys_channel::{Client, Event, Window};
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

const MAIN: &str = "main";

/// The screens' one command. The core checks all of it.
#[tauri::command(async)]
fn call(client: State<'_, Arc<Client>>, cmd: String, args: Option<Value>) -> Result<Value, String> {
    client.call_raw(&cmd, &args.unwrap_or(Value::Null))
}

fn main() {
    // As in the core: give memory back.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: plain settings of the allocator, before any other thread.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
    guard::scrub_environment();
    if let Some(why) = guard::blocked() {
        eprintln!("{why}");
        std::process::exit(1);
    }
    let client = match Client::connect() {
        Ok(client) => client,
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1);
        }
    };
    // Closing the last window ends the program.
    tauri::Builder::default()
        .manage(client)
        .invoke_handler(tauri::generate_handler![call])
        .setup(|app| {
            // No dock icon, as before.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let handle = app.handle().clone();
            app.state::<Arc<Client>>()
                .listen(move |event| told(&handle, event));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("agentkeys could not open its window");
}

fn told(app: &AppHandle, event: Event) {
    match event {
        Event::Changed => {
            let _ = app.emit("changed", ());
        }
        Event::Open {
            window: Window::Main,
            focus,
        } => open(app, focus),
        Event::Close {
            window: Window::Main,
        } => {
            if let Some(w) = app.get_webview_window(MAIN) {
                let _ = w.destroy();
            }
        }
        _ => {}
    }
}

fn open(app: &AppHandle, focus: bool) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        if focus {
            let _ = w.set_focus();
        }
        return;
    }
    let window = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
        .title("agentkeys")
        .inner_size(980.0, 680.0)
        .min_inner_size(720.0, 480.0)
        .focused(focus)
        .center()
        // Nothing the screens show is kept on disk.
        .incognito(true);
    // One renderer and no GPU process are enough for these screens. The
    // first three features are what Tauri switches off by default.
    #[cfg(windows)]
    let window = window.additional_browser_args(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
         --renderer-process-limit=1 --disable-gpu --disable-extensions",
    );
    if let Err(e) = window.build() {
        eprintln!("agentkeys could not open its window: {e}");
        std::process::exit(1);
    }
}
