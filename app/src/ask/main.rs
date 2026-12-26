//! `agentkeys-ask`: the window for a question, drawn by Slint's software
//! renderer. Started by the core, which alone knows the questions and checks
//! every answer; see `channel.rs`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../shared/mod.rs"]
mod shared;

/// The window on Wayland compositors with a layer shell.
#[cfg(target_os = "linux")]
mod layer;
#[cfg(not(target_os = "linux"))]
mod layer {
    pub fn typing(_: bool) {}
    pub fn release_keyboard() {}
}
mod logic;
mod platform;
#[cfg(target_os = "linux")]
mod theme;

use agentkeys_channel::{Answer, Client, Event, Hidden, Pending, PendingKind, Window};
use chrono::Utc;
use logic::{Change, Queue};
use shared::gate::{self, Gate};
use shared::{text, wipe};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, SharedString, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

include!(env!("SLINT_ASK"));

#[global_allocator]
static MEMORY: wipe::Wiping = wipe::Wiping;

struct App {
    ui: slint::Weak<Ask>,
    core: Arc<Client>,
    queue: Queue,
    gate: Gate,
    /// The core wants the window shown.
    wanted: bool,
    visible: bool,
    /// An answer or a password is on its way.
    busy: bool,
    /// Counts the lists asked for: only the newest reply counts.
    asked: u64,
    ready: Rc<Timer>,
    clock: Rc<Timer>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app, unless it is at work already: showing a window can
/// call back in.
fn with(f: impl FnOnce(&mut App, Ask)) {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
            && let Some(ui) = app.ui.upgrade()
        {
            f(app, ui);
        }
    });
}

/// Call the core on a thread of its own, and bring what it said back.
fn call<T: Send + 'static>(
    core: &Arc<Client>,
    ask: impl FnOnce(&Client) -> T + Send + 'static,
    then: impl FnOnce(&mut App, Ask, T) + Send + 'static,
) {
    let core = core.clone();
    std::thread::spawn(move || {
        let said = ask(&core);
        let _ = slint::invoke_from_event_loop(move || with(|app, ui| then(app, ui, said)));
    });
}

impl App {
    fn refresh(&mut self) {
        self.asked += 1;
        let asked = self.asked;
        call(&self.core, Client::pending, move |app, ui, said| {
            if let Ok(pending) = said
                && asked == app.asked
            {
                app.take(&ui, pending);
            }
        });
    }

    fn take(&mut self, ui: &Ask, pending: Vec<Pending>) {
        let change = self.queue.take(pending);
        ui.set_more(self.queue.more as i32);
        match change {
            Change::Empty => {
                self.wanted = false;
                self.hide(ui);
                return;
            }
            Change::New => {
                self.busy = false;
                // Nothing of the last question counts as seen.
                self.gate = Gate::new(Instant::now());
                self.put(ui);
                ui.invoke_fresh();
                self.arm(ui);
            }
            Change::Same => self.put_changing(ui),
        }
        if self.wanted && !self.visible {
            self.show(ui);
        }
    }

    /// Everything about a new question.
    fn put(&mut self, ui: &Ask) {
        let Some(q) = &self.queue.shown else { return };
        // First nothing: what was on screen is dropped, a typed password too.
        ui.set_kind("".into());
        ui.set_error("".into());
        ui.set_countdown("".into());
        ui.set_busy(false);
        ui.set_asker(text::asker(q).into());
        layer::typing(false);
        match &q.kind {
            PendingKind::Call {
                secret,
                summary,
                data,
                data_cut,
                window_seconds,
                window_scope,
                ..
            } => {
                ui.set_heading(format!("Use {}?", text::line(secret)).into());
                ui.set_summary(text::block(summary).into());
                ui.set_has_data(data.is_some());
                ui.set_payload(text::block(data.as_deref().unwrap_or("")).into());
                ui.set_data_cut(*data_cut);
                let offered = window_seconds.filter(|s| *s > 0);
                ui.set_minutes(offered.map_or(0, |s| text::minutes(s) as i32));
                ui.set_scope_line(
                    offered
                        .map_or(String::new(), |s| {
                            text::scope_line(s, *window_scope, secret)
                        })
                        .into(),
                );
                ui.set_kind("call".into());
            }
            PendingKind::Role {
                wanted,
                reason,
                grants,
                ..
            } => {
                let wanted = text::line(wanted);
                ui.set_heading(format!("{} asks for the role {wanted}", text::asker(q)).into());
                ui.set_wanted(wanted.into());
                ui.set_role(text::line(&q.role).into());
                ui.set_summary(text::gives(grants).into());
                ui.set_payload(text::block(reason).into());
                ui.set_kind("role".into());
            }
            PendingKind::Access {
                service,
                reason,
                url,
                ..
            } => {
                ui.set_heading(format!("Access to {}?", text::line(service)).into());
                ui.set_summary(text::block(url.as_deref().unwrap_or("")).into());
                ui.set_payload(text::block(reason).into());
                ui.set_kind("access".into());
            }
            PendingKind::Unlock { .. } => {
                ui.set_heading("Unlock agentkeys".into());
                ui.set_kind("unlock".into());
                layer::typing(true);
            }
        }
        self.put_changing(ui);
    }

    /// The lines that may change while a question is on screen.
    fn put_changing(&self, ui: &Ask) {
        let Some(q) = &self.queue.shown else { return };
        ui.set_asker(text::asker(q).into());
        match q.kind {
            PendingKind::Call { in_terminal, .. } => ui.set_in_terminal(in_terminal),
            PendingKind::Role { .. } => {}
            PendingKind::Access { .. } => {}
            PendingKind::Unlock { .. } => {}
        }
        self.tick(ui);
    }

    fn tick(&self, ui: &Ask) {
        let expires = match self.queue.shown.as_ref().map(|q| &q.kind) {
            Some(
                PendingKind::Call { expires_at, .. }
                | PendingKind::Role { expires_at, .. }
                | PendingKind::Unlock { expires_at },
            ) => Some(*expires_at),
            _ => None,
        };
        ui.set_countdown(
            expires
                .map_or(String::new(), |at| text::countdown(at, Utc::now()))
                .into(),
        );
    }

    fn show(&mut self, ui: &Ask) {
        self.visible = true;
        ui.set_shows(ui.get_shows() + 1);
        if ui.show().is_err() {
            std::process::exit(1);
        }
        self.clock
            .start(TimerMode::Repeated, Duration::from_secs(1), || {
                with(|app, ui| app.tick(&ui));
            });
        ui.invoke_fresh();
        self.arm(ui);
    }

    /// Away at once. The core ends this program a little later, unless there
    /// is another question.
    fn hide(&mut self, ui: &Ask) {
        if self.visible {
            self.visible = false;
            self.clock.stop();
            self.ready.stop();
            let _ = ui.hide();
        }
        // Drops the screen, and with it anything typed.
        ui.set_kind("".into());
        layer::typing(false);
        self.queue.shown = None;
    }

    /// Start the wait before an allow button works.
    fn arm(&mut self, ui: &Ask) {
        self.gate.arm(Instant::now());
        ui.set_allow_on(false);
        self.look(ui);
    }

    /// Ask the gate again, with what is on screen now.
    fn look(&mut self, ui: &Ask) {
        let now = Instant::now();
        if self.visible {
            self.gate.look(
                ui.get_tall(),
                ui.get_room(),
                ui.get_across(),
                ui.get_offset(),
            );
        }
        let wait = self.gate.wait(now);
        ui.set_seen(self.gate.seen());
        ui.set_allow_on(self.visible && !self.busy && self.gate.may_allow(now));
        if self.visible && !wait.is_zero() {
            self.ready.start(
                TimerMode::SingleShot,
                wait + Duration::from_millis(5),
                || {
                    with(|app, ui| app.look(&ui));
                },
            );
        }
    }

    fn answer(&mut self, ui: &Ask, answer: Answer) {
        // The last word is the gate's, with what is on screen at this moment.
        self.look(ui);
        let Some(q) = &self.queue.shown else { return };
        if self.busy || !gate::may_answer(&q.kind, answer, &self.gate, Instant::now()) {
            return;
        }
        let id = q.id;
        self.busy = true;
        ui.set_busy(true);
        ui.set_allow_on(false);
        let unlock = matches!(q.kind, PendingKind::Unlock { .. });
        call(
            &self.core,
            move |core| core.answer(id, answer),
            move |app, ui, said| {
                if unlock {
                    app.busy = false;
                    ui.set_busy(false);
                    if let Err(why) = said {
                        ui.set_error(text::line(&why).into());
                        return;
                    }
                }
                app.refresh();
            },
        );
    }

    fn unlock(&mut self, ui: &Ask, password: SharedString) {
        if self.busy || password.is_empty() {
            return;
        }
        let password = Hidden::new(password.as_str().to_owned());
        self.busy = true;
        ui.set_busy(true);
        ui.set_error("".into());
        call(
            &self.core,
            move |core| core.unlock(password),
            |app, ui, said| {
                app.busy = false;
                ui.set_busy(false);
                match said {
                    Ok(()) => app.refresh(),
                    Err(why) => {
                        ui.set_error(text::line(&why).into());
                        ui.invoke_focus_password();
                    }
                }
            },
        );
    }

    fn event(&mut self, ui: &Ask, event: Event) {
        match event {
            Event::Hello => {}
            Event::Changed => self.refresh(),
            Event::Open {
                window: Window::Ask,
                ..
            } => {
                self.wanted = true;
                self.refresh();
            }
            Event::Close {
                window: Window::Ask,
            } => {
                self.wanted = false;
                self.asked += 1;
                self.hide(ui);
            }
            Event::Open { .. } | Event::Close { .. } => {}
        }
    }
}

/// On the layer surface there is no window frame and no winit: the screen has
/// a close button of its own, and the portal is asked for light or dark here.
#[cfg(target_os = "linux")]
fn bare(ui: &Ask) {
    ui.set_bare(true);
    ui.on_dismiss(|| {
        let _ = slint::quit_event_loop();
    });
    let weak = ui.as_weak();
    layer::on_note(move |note| match note {
        // A click that was already on its way when it appeared must not
        // approve.
        layer::Note::Shown => with(|app, ui| app.arm(&ui)),
        layer::Note::Height(height) => {
            if let Some(ui) = weak.upgrade() {
                ui.set_window_height(height);
            }
        }
        layer::Note::Keyboard => {
            if let Some(ui) = weak.upgrade() {
                ui.invoke_focus_password();
            }
        }
    });
    let weak = ui.as_weak();
    theme::watch(
        move |dark| {
            let _ = weak.upgrade_in_event_loop(move |ui| ui.invoke_force_theme(dark));
        },
        |dark| ui.invoke_force_theme(dark),
    );
}

/// Each time the window is made anew, its hooks are to run once more.
fn hooks(ui: &Ask) {
    let weak = ui.as_weak();
    let prepared = Cell::new(None);
    // Slint has no call between making and showing a window. Its first
    // drawing comes between the two, and asks this.
    ui.on_first_draw(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.window().with_winit_window(|w| {
                if prepared.replace(Some(w.id())) != Some(w.id()) {
                    platform::before_shown(w);
                    center(w);
                }
            });
        }
        false
    });

    let weak = ui.as_weak();
    let up = Cell::new(None);
    ui.window().on_winit_window_event(move |window, event| {
        use winit::event::WindowEvent;
        match event {
            WindowEvent::RedrawRequested => {
                window.with_winit_window(|w| {
                    if up.replace(Some(w.id())) != Some(w.id()) {
                        platform::shown(w);
                        fit(&weak, w);
                    }
                });
            }
            // A click that brings the window forward must not approve
            // anything.
            WindowEvent::Focused(true) | WindowEvent::Occluded(false) => {
                with(|app, ui| app.arm(&ui));
            }
            _ => {}
        }
        EventResult::Propagate
    });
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

/// A low screen at a large scale: the window gets lower, the text scrolls.
fn fit(ui: &slint::Weak<Ask>, window: &winit::window::Window) {
    let Some(monitor) = window.current_monitor() else {
        return;
    };
    let room = monitor.size().height as f64 / window.scale_factor() - 100.0;
    if let Some(ui) = ui.upgrade() {
        ui.set_window_height(room.clamp(440.0, 560.0) as f32);
    }
}

fn main() {
    let core = match Client::connect() {
        Ok(core) => core,
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1);
        }
    };
    if let Err(e) = run(core) {
        eprintln!("agentkeys could not show its question window: {e}");
        std::process::exit(1);
    }
}

fn run(core: Arc<Client>) -> Result<(), slint::PlatformError> {
    // A hidden window is destroyed, so that each question's window is new and
    // appears without taking the keyboard. Wayland does this anyway.
    // SAFETY: no other thread of this program reads the environment yet; the
    // channel's only reads its pipe.
    unsafe { std::env::set_var("SLINT_DESTROY_WINDOW_ON_HIDE", "1") };
    #[cfg(target_os = "linux")]
    let layer_shell = layer::start();
    #[cfg(not(target_os = "linux"))]
    let layer_shell = false;
    if !layer_shell {
        platform::event_loop(
            slint::BackendSelector::new()
                .backend_name("winit".into())
                .renderer_name("software".into()),
        )
        .with_winit_window_attributes_hook(platform::attributes)
        .select()?;
    }
    let ui = Ask::new()?;
    ui.set_mono(shared::mono_family().into());
    #[cfg(target_os = "linux")]
    if layer_shell {
        bare(&ui);
    }
    // For pictures of both; the system's setting otherwise.
    for arg in std::env::args() {
        match arg.as_str() {
            "--theme=dark" => ui.invoke_force_theme(true),
            "--theme=light" => ui.invoke_force_theme(false),
            _ => {}
        }
    }
    if !layer_shell {
        hooks(&ui);
    }

    ui.on_looked(|| with(|app, ui| app.look(&ui)));
    ui.on_answer(|answer| {
        let answer = match answer.as_str() {
            "once" => Answer::Once,
            "window" => Answer::Window,
            "always" => Answer::Always,
            _ => Answer::Deny,
        };
        with(|app, ui| app.answer(&ui, answer));
    });
    ui.on_unlock_with(|password| with(|app, ui| app.unlock(&ui, password)));
    ui.on_show_main(|| {
        layer::release_keyboard();
        with(|app, _| {
            // For an access request the main window opens its form.
            let question = app
                .queue
                .shown
                .as_ref()
                .and_then(|q| matches!(q.kind, PendingKind::Access { .. }).then_some(q.id));
            call(
                &app.core,
                move |core| core.show_main(question),
                |_, _, _| {},
            )
        });
    });
    // Closing answers nothing: the question stays open in the app.
    ui.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });

    APP.set(Some(App {
        ui: ui.as_weak(),
        core: core.clone(),
        queue: Queue::default(),
        gate: Gate::new(Instant::now()),
        wanted: false,
        visible: false,
        busy: false,
        asked: 0,
        ready: Rc::default(),
        clock: Rc::default(),
    }));
    core.listen(|event| {
        let _ = slint::invoke_from_event_loop(move || with(|app, ui| app.event(&ui, event)));
    });
    slint::run_event_loop_until_quit()
}
