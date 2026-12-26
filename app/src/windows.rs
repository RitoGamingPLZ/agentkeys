//! The two windows. Both exist only while they are needed: with none open,
//! no web view runs.

use crate::{CHANGED, guard};
use agentkeys_broker::Broker;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, UserAttentionType, WebviewUrl, WebviewWindowBuilder};

const MAIN: &str = "main";
const ASK: &str = "ask";

/// How long the empty question window is kept, hidden, for the next one.
const KEEP_ASK: Duration = Duration::from_secs(60);

/// The changes of one action come within this, and are told once.
const SETTLE: Duration = Duration::from_millis(20);

pub fn open_main(app: &AppHandle) {
    if let Some(why) = guard::blocked() {
        guard::tell(why);
        return;
    }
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

/// Put the question window away, so that it does not cover the main window
/// the person asked for from it. The question stays open and listed there.
pub fn hide_ask(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(ASK) {
        let _ = w.hide();
    }
}

/// The one place that tells the tray and the windows of a change, and that
/// shows the window for each question that wants it and puts it away when
/// none does. A question the agent's terminal is asking does not want it
/// until the terminal turns out unable to answer. With no change it sleeps.
pub async fn follow_questions(app: AppHandle, broker: Arc<Broker>) {
    let mut changed = broker.approvals.subscribe();
    // What the window was last shown for.
    let mut shown: Vec<(u64, u32)> = Vec::new();
    loop {
        let wanted = broker.approvals.popups();
        crate::sync_tray(&app);
        let _ = app.emit(CHANGED, ());
        if wanted.iter().any(|w| !shown.contains(w)) {
            // If it could not be shown, the next change tries again; the
            // main window lists the question either way.
            if show_ask(&app) {
                shown.clone_from(&wanted);
            }
        } else if wanted.is_empty()
            && let Some(w) = app.get_webview_window(ASK)
        {
            let _ = w.hide();
        }
        // Only an unused question window gives a reason to wake by the clock.
        let unused = wanted.is_empty() && app.get_webview_window(ASK).is_some();
        let next = match unused {
            true => tokio::time::timeout(KEEP_ASK, changed.changed()).await.ok(),
            false => None,
        };
        let next = match next {
            Some(next) => next,
            None => {
                if unused && let Some(w) = app.get_webview_window(ASK) {
                    let _ = w.destroy();
                }
                changed.changed().await
            }
        };
        if next.is_err() {
            return;
        }
        tokio::time::sleep(SETTLE).await;
        changed.borrow_and_update();
    }
}

/// Above other windows, but without taking the keyboard: what the person is
/// typing elsewhere must not answer a question.
fn show_ask(app: &AppHandle) -> bool {
    if guard::blocked().is_some() {
        return false;
    }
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
            .inner_size(460.0, 560.0)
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
