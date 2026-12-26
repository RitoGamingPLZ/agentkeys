//! `agentkeys-window`: the main window, drawn by Slint's software renderer.
//! It holds no data of its own: every question goes to the core, which
//! started this program and ends it; see `channel.rs`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod model;
#[path = "../shared/mod.rs"]
mod shared;
#[cfg(test)]
mod tests;

use agentkeys_channel::{Client, Command, Event, Window};
use app::{APP, App, Then, with};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{CloseRequestResponse, ComponentHandle};
use std::sync::Arc;

include!(env!("SLINT_MAIN"));

#[global_allocator]
static MEMORY: shared::wipe::Wiping = shared::wipe::Wiping;

/// Calls the core on a thread of its own and brings the answer back.
fn backend(core: Arc<Client>) -> app::Backend {
    Box::new(move |command: Command, then: Then| {
        let core = core.clone();
        std::thread::spawn(move || {
            let said = core.call(&command);
            let _ = slint::invoke_from_event_loop(move || with(move |app, _| then(app, said)));
        });
    })
}

/// What the screens call.
fn wire(ui: &Main) {
    let state = ui.global::<Ui>();
    state.on_retry(|| with(|app, _| app.retry()));
    state.on_create(|first, again| ask(move |app| app.create(&first, &again)));
    state.on_unlock(|password| with(move |app, _| app.unlock(&password)));
    state.on_reset(|| with(|app, _| app.reset()));
    state.on_show_tab(|tab| with(move |app, _| app.show_tab(&tab)));
    state.on_command(|name| with(move |app, _| app.command(&name)));
    state.on_looked(|key, tall, room, across, offset| {
        with(move |app, _| app.looked(&key, tall, room, across, offset))
    });
    state.on_notice(|key, action| with(move |app, _| app.notice(&key, &action)));
    state.on_searched(|| with(|app, _| app.searched()));
    state.on_open(|what, name| with(move |app, _| app.open(&what, &name)));
    state.on_stay(|minutes| with(move |app, _| app.stay(minutes)));
    state.on_set_autostart(|on| with(move |app, _| app.set_autostart(on)));
    state.on_change_password(|current, new, again| {
        ask(move |app| app.change_password(&current, &new, &again))
    });
    state.on_close_panel(|| with(|app, _| app.close_panel(true)));
    state.on_save(|| with(|app, _| app.save()));
    state.on_delete(|| with(|app, _| app.delete()));
    let secret = ui.global::<SecretForm>();
    secret.on_picked(|i| with(move |app, _| app.picked_service(i)));
    secret.on_use_wanted_address(|| with(|app, _| app.use_wanted_address()));
    let role = ui.global::<RoleForm>();
    role.on_project_edited(|| with(|app, _| app.project_edited()));
    role.on_set_terminal(|on| with(move |app, _| app.set_terminal(on)));
    role.on_set_grant(|row, write, level| with(move |app, _| app.set_grant(row, write, level)));
    role.on_set_all(|kind| with(move |app, _| app.set_all(kind)));
    role.on_connect(|| with(|app, _| app.connect_role()));
    role.on_set_also(|name, on| with(move |app, _| app.set_also(&name, on)));
    role.on_set_session_role(|id, name, on| {
        with(move |app, _| app.set_session_role(&id, &name, on))
    });
    ui.global::<ConnectForm>()
        .on_picked(|| with(|app, _| app.picked_agent()));
}

/// A callback that wants an answer: only the person's click calls these, so
/// the app is free.
fn ask(f: impl FnOnce(&mut App) -> bool) -> bool {
    APP.with(|app| {
        app.try_borrow_mut()
            .ok()
            .and_then(|mut app| app.as_mut().map(f))
            .unwrap_or(false)
    })
}

/// macOS: no Dock icon, as before.
fn event_loop(builder: slint::BackendSelector) -> slint::BackendSelector {
    #[cfg(target_os = "macos")]
    let builder = {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        let mut events = winit::event_loop::EventLoop::with_user_event();
        events.with_activation_policy(ActivationPolicy::Accessory);
        builder.with_winit_event_loop_builder(events)
    };
    builder
}

fn center(window: &winit::window::Window) {
    let Some(monitor) = window
        .current_monitor()
        .or_else(|| window.available_monitors().next())
    else {
        return;
    };
    let (screen, at, size) = (monitor.size(), monitor.position(), window.outer_size());
    window.set_outer_position(winit::dpi::PhysicalPosition::new(
        at.x + (screen.width.saturating_sub(size.width) / 2) as i32,
        at.y + (screen.height.saturating_sub(size.height) / 2) as i32,
    ));
}

/// Show the window, or bring it forward.
fn open(ui: &Main, focus: bool) {
    let shown = ui.window().is_visible();
    if !shown && ui.show().is_err() {
        std::process::exit(1);
    }
    ui.window().with_winit_window(|w| {
        if !shown {
            center(w);
        }
        w.set_minimized(false);
        if focus {
            w.focus_window();
        }
    });
}

fn told(app: &mut App, ui: Main, event: Event) {
    match event {
        Event::Changed => app.refresh(),
        Event::Open {
            window: Window::Main,
            focus,
            question,
        } => {
            open(&ui, focus);
            if question.is_some() {
                app.open_for(question);
            }
            app.refresh();
        }
        Event::Close {
            window: Window::Main,
        } => {
            let _ = slint::quit_event_loop();
        }
        _ => {}
    }
}

fn main() {
    // As in the core: give memory back.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: plain settings of the allocator, before any other thread.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
    let core = match Client::connect() {
        Ok(core) => core,
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1);
        }
    };
    if let Err(e) = run(core) {
        eprintln!("agentkeys could not open its window: {e}");
        std::process::exit(1);
    }
}

fn run(core: Arc<Client>) -> Result<(), slint::PlatformError> {
    event_loop(
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name("software".into()),
    )
    .select()?;
    // The name the desktop file has (`StartupWMClass`).
    slint::set_xdg_app_id("agentkeys")?;
    let ui = Main::new()?;
    ui.global::<Look>().set_mono(shared::mono_family().into());
    // macOS keeps its own font.
    if cfg!(target_os = "macos") {
        ui.global::<Ui>().set_font("".into());
    }
    // For pictures of both; the system's setting otherwise.
    for arg in std::env::args() {
        match arg.as_str() {
            "--theme=dark" => ui.invoke_force_theme(true),
            "--theme=light" => ui.invoke_force_theme(false),
            _ => {}
        }
    }
    wire(&ui);
    ui.window().on_winit_window_event(|_, event| {
        use winit::event::WindowEvent;
        if matches!(
            event,
            WindowEvent::Focused(true) | WindowEvent::Occluded(false)
        ) {
            with(|app, _| app.came_forward());
        }
        EventResult::Propagate
    });
    // Closing the window ends the program.
    ui.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        CloseRequestResponse::HideWindow
    });
    APP.set(Some(App::new(&ui, backend(core.clone()))));
    core.listen(|event| {
        let _ = slint::invoke_from_event_loop(move || with(move |app, ui| told(app, ui, event)));
    });
    slint::run_event_loop_until_quit()
}
