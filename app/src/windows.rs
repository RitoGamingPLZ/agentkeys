//! The two windows. Both exist only while they are needed: with none open,
//! no web view runs.

use crate::CHANGED;
use agentkeys_broker::Broker;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, UserAttentionType, WebviewUrl, WebviewWindowBuilder};

const MAIN: &str = "main";
const ASK: &str = "ask";

/// How long the empty question window is kept, hidden, for the next one.
const KEEP_ASK: Duration = Duration::from_secs(60);

pub fn open_main(app: &AppHandle) {
    let app = app.clone();
    // Never on the main thread's event handler: on Windows, building a web
    // view there waits for itself.
    std::thread::spawn(move || {
        if let Some(w) = app.get_webview_window(MAIN) {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            return;
        }
        let _ = WebviewWindowBuilder::new(&app, MAIN, WebviewUrl::App("index.html".into()))
            .title("agentkeys")
            .inner_size(980.0, 680.0)
            .min_inner_size(720.0, 480.0)
            .center()
            .build();
    });
}

/// Show each new question, and put the window away when none is left.
pub async fn follow_questions(app: AppHandle, broker: Arc<Broker>) {
    let mut changed = broker.approvals.subscribe();
    let mut newest = 0;
    loop {
        let open = broker.approvals.list();
        crate::sync_tray(&app);
        let _ = app.emit(CHANGED, ());
        let last = open.iter().map(|p| p.id).max().unwrap_or(0);
        if last > newest {
            // If it could not be shown, the next change tries again; the
            // main window lists the question either way.
            if show_ask(&app) {
                newest = last;
            }
        } else if open.is_empty()
            && let Some(w) = app.get_webview_window(ASK)
        {
            let _ = w.hide();
        }
        match tokio::time::timeout(KEEP_ASK, changed.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return,
            Err(_) => {
                if broker.approvals.list().is_empty()
                    && let Some(w) = app.get_webview_window(ASK)
                {
                    let _ = w.destroy();
                }
            }
        }
    }
}

/// Above other windows, but without taking the keyboard: what the person is
/// typing elsewhere must not answer a question.
fn show_ask(app: &AppHandle) -> bool {
    let window = match app.get_webview_window(ASK) {
        Some(w) => {
            let shown = w.show();
            // Some window managers forget both while it is hidden.
            let _ = w.set_always_on_top(true);
            let _ = w.center();
            shown.map(|()| w)
        }
        None => WebviewWindowBuilder::new(app, ASK, WebviewUrl::App("ask.html".into()))
            .title("agentkeys: an agent asks")
            .inner_size(460.0, 400.0)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .always_on_top(true)
            .visible_on_all_workspaces(true)
            .focused(false)
            .center()
            .build(),
    };
    match window {
        Ok(w) => {
            let _ = w.request_user_attention(Some(UserAttentionType::Informational));
            true
        }
        Err(_) => false,
    }
}
