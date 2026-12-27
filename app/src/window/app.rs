//! What the main window does: it asks the core, shows what it said and sends
//! what the person pressed. It holds no data of its own beyond what is on
//! screen.

use crate::model::{self, Grant, Level, Offered, Overview, SERVICES, SendAs};
use crate::shared::gate::{self, ANSWER_DELAY, Gate};
use crate::shared::text::{self, block, line};
use crate::{
    Again, AlsoRow, ConnectForm, EventRow, Focus, GrantRow, Main, Notice, NoticeAction, NoticeKind,
};
use crate::{OpenKind, PanelKind, RoleForm, RoleRow, Screen, SessionRow, Tab, ToolbarAction};
use crate::{SecretForm, SecretRow, Ui};
use agentkeys_channel::{Answer, Auth, Command, Hidden, Pending, PendingKind, Scope};
use chrono::Utc;
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// What to do with what the core said.
pub(crate) type Then = Box<dyn FnOnce(&mut App, Result<Value, String>) + Send>;

/// Sends a command to the core; `Then` runs later on the window's thread.
pub(crate) type Backend = Box<dyn Fn(Command, Then)>;

/// The height of a list's headings and the line under them.
const HEADINGS: f32 = 40.0;

/// What a list says when it has no rows (title and text), and its height.
type Listed = ((&'static str, &'static str), f32);

/// The state of one open question on screen.
struct Question {
    gate: Gate,
    /// An answer is on its way.
    sent: bool,
    /// How far its text is scrolled.
    offset: f32,
}

pub(crate) struct App {
    ui: slint::Weak<Main>,
    backend: Backend,
    pub(crate) now: Box<dyn Fn() -> Instant>,
    /// The time of day, for the countdowns and the lock time.
    pub(crate) wall: Box<dyn Fn() -> chrono::DateTime<Utc>>,
    overview: Option<Overview>,
    events: Vec<model::Event>,
    /// Counts the lists asked for: only the newest reply counts.
    asked: u64,
    /// Draw even if the core says the same: a switch may have to go back.
    stale: bool,
    failure: String,
    /// Roles whose tokens were replaced or lost, and those that got a new one.
    reconnect: Vec<String>,
    reconnected: HashSet<String>,
    making_token: bool,
    questions: HashMap<String, Question>,
    notices: Rc<VecModel<Notice>>,
    again: Rc<VecModel<Again>>,
    secrets: Rc<VecModel<SecretRow>>,
    roles: Rc<VecModel<RoleRow>>,
    event_rows: Rc<VecModel<EventRow>>,
    grant_rows: Rc<VecModel<GrantRow>>,
    also_rows: Rc<VecModel<AlsoRow>>,
    session_rows: Rc<VecModel<SessionRow>>,
    /// The grants as chosen in the open role panel, by secret.
    grants: BTreeMap<String, Grant>,
    /// The secret or role of the open panel.
    target: String,
    /// The question a new secret answers, and the address the agent gave.
    wanted: Option<u64>,
    wanted_url: Option<String>,
    /// The known service it named.
    wanted_service: Option<usize>,
    /// A question the window was opened for, until its form is shown.
    asked_for: Option<u64>,
    ways: Vec<model::Way>,
    /// Counts panels, so that a late reply does not act on another one.
    panel_seq: u64,
    /// Where the keyboard goes back to when the panel closes.
    return_to: String,
    ready: Rc<Timer>,
    clock: Rc<Timer>,
    expiry: Rc<Timer>,
    /// How often something on screen was written; a test reads it.
    pub(crate) writes: u64,
}

thread_local! {
    pub(crate) static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app. A callback that comes while it is at work runs after.
pub(crate) fn with(f: impl FnOnce(&mut App, Main) + 'static) {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut() {
            if let Some(app) = app.as_mut()
                && let Some(ui) = app.ui.upgrade()
            {
                f(app, ui);
            }
        } else {
            Timer::single_shot(Duration::ZERO, move || with(f));
        }
    });
}

/// Makes `model` hold `new`, touching only what is different, so that rows
/// that stay keep their place, scroll position and focus.
fn sync<T: Clone + PartialEq + 'static>(
    model: &VecModel<T>,
    new: Vec<T>,
    key: impl Fn(&T) -> SharedString,
) -> u64 {
    let mut writes = 0;
    let keys: HashSet<SharedString> = new.iter().map(&key).collect();
    for i in (0..model.row_count()).rev() {
        if model
            .row_data(i)
            .is_some_and(|row| !keys.contains(&key(&row)))
        {
            model.remove(i);
            writes += 1;
        }
    }
    let len = new.len();
    for (i, item) in new.into_iter().enumerate() {
        match model.row_data(i) {
            Some(old) if key(&old) == key(&item) => {
                if old != item {
                    model.set_row_data(i, item);
                    writes += 1;
                }
            }
            _ => {
                let k = key(&item);
                let later = (i + 1..model.row_count())
                    .find(|&j| model.row_data(j).is_some_and(|row| key(&row) == k));
                if let Some(j) = later {
                    model.remove(j);
                }
                model.insert(i, item);
                writes += 1;
            }
        }
    }
    while model.row_count() > len {
        model.remove(model.row_count() - 1);
        writes += 1;
    }
    writes
}

fn strings(list: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    let list: Vec<SharedString> = list.into_iter().map(Into::into).collect();
    ModelRc::new(VecModel::from(list))
}

/// Writes only what is new, and counts it.
macro_rules! put {
    ($self:ident, $global:expr, $get:ident, $set:ident, $value:expr) => {{
        let value = $value;
        if $global.$get() != value {
            $self.writes += 1;
            $global.$set(value);
        }
    }};
}

/// The notice of a question about a call; `None` for any other question.
fn build_call_notice(
    q: &Pending,
    state: &Question,
    now: Instant,
    wall: &dyn Fn() -> chrono::DateTime<Utc>,
) -> Option<Notice> {
    let PendingKind::Call {
        secret,
        summary,
        data,
        data_cut,
        window_seconds,
        window_scope,
        expires_at,
        in_terminal,
    } = &q.kind
    else {
        return None;
    };
    let offered = window_seconds.filter(|s| *s > 0);
    Some(Notice {
        key: model::question_key(q).into(),
        kind: NoticeKind::Call,
        asker: model::asker(q).into(),
        secret: line(secret).into(),
        summary: block(summary).into(),
        data: block(data.as_deref().unwrap_or("")).into(),
        has_data: data.is_some(),
        data_cut: *data_cut,
        minutes: offered.map_or(0, |s| i32::try_from(text::minutes(s)).unwrap_or(i32::MAX)),
        scope_line: offered
            .map(|s| text::scope_line(s, *window_scope, secret))
            .unwrap_or_default()
            .into(),
        countdown: text::countdown(*expires_at, wall()).into(),
        in_terminal: *in_terminal,
        seen: state.gate.seen(),
        allow: !state.sent && state.gate.may_allow(now),
        sent: state.sent,
        ..Default::default()
    })
}

/// The notice of a question for another role; `None` for any other question.
fn build_role_notice(
    q: &Pending,
    state: &Question,
    now: Instant,
    wall: &dyn Fn() -> chrono::DateTime<Utc>,
) -> Option<Notice> {
    let PendingKind::Role {
        wanted,
        reason,
        grants,
        expires_at,
    } = &q.kind
    else {
        return None;
    };
    Some(Notice {
        key: model::question_key(q).into(),
        kind: NoticeKind::Role,
        asker: model::asker(q).into(),
        secret: line(wanted).into(),
        role: line(&q.role).into(),
        summary: text::gives(grants).into(),
        data: block(reason).into(),
        countdown: text::countdown(*expires_at, wall()).into(),
        seen: state.gate.seen(),
        allow: !state.sent && state.gate.may_allow(now),
        sent: state.sent,
        ..Default::default()
    })
}

/// The notice of a question for access; `None` for any other question.
fn build_access_notice(q: &Pending, o: &Overview) -> Option<Notice> {
    let PendingKind::Access {
        service, reason, ..
    } = &q.kind
    else {
        return None;
    };
    Some(Notice {
        key: model::question_key(q).into(),
        kind: NoticeKind::Access,
        asker: model::asker(q).into(),
        secret: line(service).into(),
        data: block(reason).into(),
        has_role: o.roles.iter().any(|r| r.id == q.role),
        ..Default::default()
    })
}

impl App {
    pub(crate) fn new(ui: &Main, backend: Backend) -> Self {
        let app = Self {
            ui: ui.as_weak(),
            backend,
            now: Box::new(Instant::now),
            wall: Box::new(Utc::now),
            overview: None,
            events: Vec::new(),
            asked: 0,
            stale: false,
            failure: String::new(),
            reconnect: Vec::new(),
            reconnected: HashSet::new(),
            making_token: false,
            questions: HashMap::new(),
            notices: Rc::default(),
            again: Rc::default(),
            secrets: Rc::default(),
            roles: Rc::default(),
            event_rows: Rc::default(),
            grant_rows: Rc::default(),
            also_rows: Rc::default(),
            session_rows: Rc::default(),
            grants: BTreeMap::new(),
            target: String::new(),
            wanted: None,
            wanted_url: None,
            wanted_service: None,
            asked_for: None,
            ways: Vec::new(),
            panel_seq: 0,
            return_to: String::new(),
            ready: Rc::default(),
            clock: Rc::default(),
            expiry: Rc::default(),
            writes: 0,
        };
        let state = ui.global::<Ui>();
        state.set_notices(app.notices.clone().into());
        state.set_again(app.again.clone().into());
        state.set_secrets(app.secrets.clone().into());
        state.set_roles(app.roles.clone().into());
        state.set_events(app.event_rows.clone().into());
        let role = ui.global::<RoleForm>();
        role.set_grants(app.grant_rows.clone().into());
        role.set_also(app.also_rows.clone().into());
        role.set_sessions(app.session_rows.clone().into());
        // Wired here, next to what they call.
        state.on_set_check_updates(|on| {
            with(move |app, _| app.run(Command::SetCheckUpdates { on }));
        });
        state.on_check_update(|| with(|app, _| app.run(Command::CheckUpdate {})));
        state.on_install_update(|| with(|app, _| app.run(Command::InstallUpdate {})));
        state.on_open_release_notes(|| with(|app, _| app.run(Command::OpenReleaseNotes {})));
        ui.global::<SecretForm>().set_services(strings(
            std::iter::once("Something else")
                .chain(SERVICES.iter().map(|s| s.label))
                .map(Into::into),
        ));
        app
    }

    fn call(
        &self,
        command: Command,
        then: impl FnOnce(&mut Self, Result<Value, String>) + Send + 'static,
    ) {
        (self.backend)(command, Box::new(then));
    }

    fn ui(&self) -> Option<Main> {
        self.ui.upgrade()
    }

    /// Ask what there is now.
    pub(crate) fn refresh(&mut self) {
        self.asked += 1;
        let asked = self.asked;
        self.call(Command::Overview {}, move |app, said| {
            if asked == app.asked
                && let Ok(said) = said
                && let Ok(overview) = serde_json::from_value::<Overview>(said)
            {
                app.take(overview);
            }
        });
    }

    fn open_vault(&self) -> Option<&Overview> {
        self.overview
            .as_ref()
            .filter(|o| o.ready && o.vault == "unlocked")
    }

    fn take(&mut self, overview: Overview) {
        let same = !self.stale && self.overview.as_ref() == Some(&overview);
        self.stale = false;
        self.expire_at(overview.unlocked_until);
        self.overview = Some(overview);
        if self.open_vault().is_some() {
            if !same {
                self.draw();
            }
            // The activity is not part of the overview.
            if self
                .ui()
                .is_some_and(|ui| ui.global::<Ui>().get_tab() == Tab::Activity)
            {
                self.fetch_events();
            }
        } else if !same {
            self.draw_locked();
        }
        self.open_asked();
    }

    /// The window was opened for an access request.
    pub(crate) fn open_for(&mut self, question: Option<u64>) {
        self.asked_for = question;
    }

    /// Open the form for the request the window was opened for, once there is
    /// something to show: after unlocking, if need be. An open panel stays as
    /// it is; the notice is there.
    fn open_asked(&mut self) {
        let Some(ui) = self.ui() else { return };
        let Some(o) = self.open_vault() else { return };
        let open = |id| {
            o.pending
                .iter()
                .any(|q| q.id == id && matches!(q.kind, PendingKind::Access { .. }))
        };
        let wanted = self.asked_for.filter(|id| open(*id));
        self.asked_for = None;
        if wanted.is_some() && ui.global::<Ui>().get_panel() == PanelKind::None {
            self.open_secret("", wanted, "cmd:add");
        }
    }

    /// Ask again when the vault locks itself.
    fn expire_at(&mut self, until: Option<chrono::DateTime<Utc>>) {
        self.expiry.stop();
        let Some(left) = until.and_then(|t| (t - (self.wall)()).to_std().ok()) else {
            return;
        };
        self.expiry.start(
            TimerMode::SingleShot,
            left + Duration::from_millis(500),
            || {
                with(|app, _| app.refresh());
            },
        );
    }

    /// A computer that slept may have passed the lock time, and a click that
    /// brings the window forward must not approve anything.
    pub(crate) fn came_forward(&mut self) {
        self.arm();
        let passed = self
            .overview
            .as_ref()
            .and_then(|o| o.unlocked_until)
            .is_some_and(|t| t <= (self.wall)());
        if passed {
            self.refresh();
        }
    }

    fn draw_locked(&mut self) {
        let Some(ui) = self.ui() else { return };
        let Some(o) = &self.overview else { return };
        let screen = match o.vault.as_str() {
            "new" if o.ready => Screen::New,
            "locked" if o.ready => Screen::Locked,
            _ => Screen::Problem,
        };
        let problem = SharedString::from(line(&model::problem_text(o)));
        let waiting = if o
            .pending
            .iter()
            .any(|q| matches!(q.kind, PendingKind::Unlock { .. }))
        {
            "An agent is waiting for you to unlock."
        } else {
            ""
        };
        let state = ui.global::<Ui>();
        put!(self, state, get_problem, set_problem, problem);
        put!(
            self,
            state,
            get_waiting,
            set_waiting,
            SharedString::from(waiting)
        );
        // A change elsewhere must not wipe what the person is typing, nor
        // leave the reset screens.
        let now = state.get_screen();
        let resetting = matches!(now, Screen::Reset1 | Screen::Reset2);
        if now != screen && !(screen == Screen::Locked && resetting) {
            self.writes += 1;
            self.clear();
            state.set_screen(screen);
        }
    }

    /// Nothing typed or listed stays in the window while it is locked.
    fn clear(&mut self) {
        let Some(ui) = self.ui() else { return };
        self.close_panel(false);
        let state = ui.global::<Ui>();
        state.set_lock_error("".into());
        state.set_lock_busy(false);
        state.set_password_message("".into());
        state.set_search("".into());
        self.failure.clear();
        self.events.clear();
        self.questions.clear();
        self.clock.stop();
        self.ready.stop();
        self.notices.set_vec(Vec::new());
        self.again.set_vec(Vec::new());
        self.secrets.set_vec(Vec::new());
        self.roles.set_vec(Vec::new());
        self.also_rows.set_vec(Vec::new());
        self.session_rows.set_vec(Vec::new());
        self.event_rows.set_vec(Vec::new());
    }

    /// Everything on the open screens.
    fn draw(&mut self) {
        let Some(ui) = self.ui() else { return };
        let Some(o) = self.open_vault().cloned() else {
            return;
        };
        let state = ui.global::<Ui>();
        if state.get_screen() != Screen::App {
            self.writes += 1;
            self.clear();
            state.set_screen(Screen::App);
        }
        put!(
            self,
            state,
            get_until,
            set_until,
            SharedString::from(model::until_text(o.unlocked_until, (self.wall)()))
        );
        put!(self, state, get_paused, set_paused, o.paused);
        put!(
            self,
            state,
            get_unlock_minutes,
            set_unlock_minutes,
            i32::try_from(o.unlock_minutes).unwrap_or(i32::MAX)
        );
        put!(self, state, get_autostart, set_autostart, o.autostart);
        put!(
            self,
            state,
            get_folder,
            set_folder,
            SharedString::from(line(&o.folder))
        );
        put!(
            self,
            state,
            get_address,
            set_address,
            SharedString::from(line(&o.url))
        );
        let version = format!("agentkeys {}, built on mcp-warden (Apache-2.0)", o.version);
        put!(
            self,
            state,
            get_version,
            set_version,
            SharedString::from(version)
        );
        self.draw_update(&o.update, &state);
        let focused = ui.global::<Focus>().get_has();
        self.draw_list();
        self.draw_notices();
        // Also under an open panel; what is chosen in its grants stays.
        if state.get_panel() == PanelKind::Role {
            self.draw_role_extras();
        }
        // The row under the keyboard may have moved.
        if state.get_panel() == PanelKind::None
            && (focused.starts_with("secret:") || focused.starts_with("role:"))
        {
            ui.global::<Focus>().set_want(focused);
        }
    }

    fn draw_update(&mut self, update: &model::UpdateView, state: &Ui<'_>) {
        put!(
            self,
            state,
            get_check_updates,
            set_check_updates,
            update.check_enabled
        );
        put!(
            self,
            state,
            get_update_status,
            set_update_status,
            SharedString::from(update.status_line())
        );
        put!(self, state, get_update_busy, set_update_busy, update.busy());
        put!(
            self,
            state,
            get_update_available,
            set_update_available,
            update.available()
        );
        put!(
            self,
            state,
            get_update_can_install,
            set_update_can_install,
            update.can_install
        );
        put!(
            self,
            state,
            get_update_hint,
            set_update_hint,
            SharedString::from(line(update.hint.as_deref().unwrap_or("")))
        );
    }

    /// The list of the tab on screen.
    #[expect(
        clippy::float_cmp,
        reason = "the list's height is written only when it is another"
    )]
    fn draw_list(&mut self) {
        let Some(ui) = self.ui() else { return };
        let Some(o) = self.open_vault().cloned() else {
            return;
        };
        let state = ui.global::<Ui>();
        let search = state.get_search().to_string();
        let (empty, height) = match state.get_tab() {
            Tab::Secrets => self.draw_secrets_list(&o, &search),
            Tab::Roles => self.draw_roles_list(&o, &search),
            Tab::Activity => self.draw_events_list(),
            Tab::Settings => (("", ""), HEADINGS),
        };
        put!(self, state, get_list_height, set_list_height, height);
        put!(
            self,
            state,
            get_empty_title,
            set_empty_title,
            SharedString::from(empty.0)
        );
        put!(
            self,
            state,
            get_empty_text,
            set_empty_text,
            SharedString::from(empty.1)
        );
    }

    fn draw_secrets_list(&mut self, o: &Overview, search: &str) -> Listed {
        let mut empty = ("", "");
        let rows: Vec<SecretRow> = model::found_secrets(o, search)
            .into_iter()
            .map(|s| {
                let used = model::used_by(&o.roles, &s.name);
                SecretRow {
                    name: line(&s.name).into(),
                    description: line(&s.description).into(),
                    no_value: s.has_value == Some(false),
                    always_ask: s.always_ask,
                    scope: line(s.project.as_deref().unwrap_or("Global")).into(),
                    address: line(&s.base_url).into(),
                    used_by: if used.is_empty() {
                        "No role yet".into()
                    } else {
                        line(&used.join(", ")).into()
                    },
                }
            })
            .collect();
        if o.secrets.is_empty() {
            empty = (
                "No secrets yet",
                "Start here: add a key with \"Add secret\". Then make a role in Roles and connect your agent to it.",
            );
        } else if rows.is_empty() {
            empty = ("Nothing found", "No secret matches your search.");
        }
        let height = HEADINGS
            + rows
                .iter()
                .map(|r| {
                    let sub = r.no_value || r.always_ask || !r.description.is_empty();
                    if sub { 54.0 } else { 37.0 }
                })
                .sum::<f32>();
        self.writes += sync(&self.secrets, rows, |r| r.name.clone());
        (empty, height)
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "far fewer rows than an f32 counts exactly"
    )]
    fn draw_roles_list(&mut self, o: &Overview, search: &str) -> Listed {
        let mut empty = ("", "");
        let now = (self.wall)();
        let rows: Vec<RoleRow> = model::found_roles(o, search)
            .into_iter()
            .map(|r| RoleRow {
                id: line(&r.id).into(),
                name: line(&r.name).into(),
                project: line(&r.project).into(),
                access: line(&model::role_access(r)).into(),
                terminal: r.terminal,
                connected: model::connected_line(&model::sessions_of(o, &r.id), now).into(),
            })
            .collect();
        if o.roles.is_empty() {
            empty = (
                "No roles yet",
                "A role says which keys an agent may use. Example: project shop, role builder.",
            );
        } else if rows.is_empty() {
            empty = ("Nothing found", "No role matches your search.");
        }
        let height = HEADINGS + 54.0 * rows.len() as f32;
        self.writes += sync(&self.roles, rows, |r| r.id.clone());
        (empty, height)
    }

    fn draw_events_list(&mut self) -> Listed {
        let mut empty = ("", "");
        let rows: Vec<EventRow> = self
            .events
            .iter()
            .map(|e| {
                let [time, role, client, secret, call, decision] =
                    model::event_row(e).map(SharedString::from);
                EventRow {
                    time,
                    role,
                    client,
                    secret,
                    call,
                    decision,
                }
            })
            .collect();
        if rows.is_empty() {
            empty = ("Nothing yet", "No agent has used a secret.");
        }
        if self.event_rows.row_count() != rows.len()
            || self.event_rows.iter().zip(&rows).any(|(a, b)| a != *b)
        {
            self.writes += 1;
            self.event_rows.set_vec(rows);
        }
        (empty, HEADINGS)
    }

    fn fetch_events(&mut self) {
        let asked = self.asked;
        self.call(Command::Activity {}, move |app, said| {
            if asked != app.asked || app.open_vault().is_none() {
                return;
            }
            let events = said
                .ok()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            app.events = events;
            app.draw_list();
        });
    }

    fn draw_notices(&mut self) {
        if self.ui().is_none() {
            return;
        }
        let Some(o) = self.open_vault().cloned() else {
            return;
        };
        let mut out: Vec<Notice> = Vec::new();
        self.push_system_banners(&o, &mut out);

        let now = (self.now)();
        let open: HashSet<String> = model::questions(&o).map(model::question_key).collect();
        self.questions.retain(|k, _| open.contains(k));
        let mut counting = false;
        for q in model::questions(&o) {
            let state = self
                .questions
                .entry(model::question_key(q))
                .or_insert_with(|| Question {
                    gate: Gate::new(now),
                    sent: false,
                    offset: 0.0,
                });
            match &q.kind {
                PendingKind::Call { .. } => {
                    if let Some(notice) = build_call_notice(q, state, now, &self.wall) {
                        counting = true;
                        out.push(notice);
                    }
                }
                PendingKind::Role { .. } => {
                    if let Some(notice) = build_role_notice(q, state, now, &self.wall) {
                        counting = true;
                        out.push(notice);
                    }
                }
                PendingKind::Access { .. } => {
                    if let Some(notice) = build_access_notice(q, &o) {
                        out.push(notice);
                    }
                }
                PendingKind::Unlock { .. } => {}
            }
        }
        let keys = |m: &VecModel<Notice>| m.iter().map(|n| n.key).collect::<Vec<_>>();
        let before = keys(&self.notices);
        self.writes += sync(&self.notices, out, |n| n.key.clone());
        // Answers may have moved under the pointer: make them wait again.
        if before != keys(&self.notices) {
            self.arm();
        }
        if !counting {
            self.clock.stop();
        } else if !self.clock.running() {
            self.clock
                .start(TimerMode::Repeated, Duration::from_secs(1), || {
                    with(|app, _| app.tick());
                });
        }
    }

    /// The banners above the questions, and the roles to connect again.
    fn push_system_banners(&mut self, o: &Overview, out: &mut Vec<Notice>) {
        let banner = |kind: NoticeKind, key: &str, text: &str| Notice {
            key: key.into(),
            kind,
            text: text.into(),
            ..Default::default()
        };
        if !self.failure.is_empty() {
            out.push(banner(NoticeKind::Failure, "failure", &line(&self.failure)));
        }
        if let Some(problem) = &o.problem {
            out.push(banner(NoticeKind::Problem, "problem", &line(problem)));
        }
        if o.paused {
            out.push(banner(
                NoticeKind::Paused,
                "paused",
                "All agents are paused. They get nothing until you resume.",
            ));
        }
        if o.port_warning {
            out.push(banner(NoticeKind::Port, "port", ""));
        }
        if o.changed_outside {
            out.push(banner(NoticeKind::Outside, "outside", ""));
        }
        if let Some(text) = o.update.banner() {
            out.push(banner(NoticeKind::Update, "update", &text));
        }
        let again: Vec<Again> = self
            .reconnect
            .iter()
            .filter(|id| o.roles.iter().any(|r| r.id == **id))
            .map(|id| Again {
                id: line(id).into(),
                done: self.reconnected.contains(id),
            })
            .collect();
        if !again.is_empty() {
            out.push(banner(NoticeKind::Reconnect, "reconnect", ""));
        }
        self.writes += sync(&self.again, again, |a| a.id.clone());
    }

    /// The countdowns.
    fn tick(&mut self) {
        let Some(o) = self.overview.as_ref() else {
            return;
        };
        for i in 0..self.notices.row_count() {
            let Some(mut n) = self.notices.row_data(i) else {
                continue;
            };
            let expires = model::questions(o).find_map(|q| match &q.kind {
                PendingKind::Call { expires_at, .. } | PendingKind::Role { expires_at, .. }
                    if model::question_key(q) == n.key.as_str() =>
                {
                    Some(*expires_at)
                }
                _ => None,
            });
            if let Some(expires) = expires {
                let text = SharedString::from(text::countdown(expires, (self.wall)()));
                if n.countdown != text {
                    n.countdown = text;
                    self.notices.set_row_data(i, n);
                }
            }
        }
    }

    /// Start the wait before an allow button works, for every question.
    fn arm(&mut self) {
        let now = (self.now)();
        for q in self.questions.values_mut() {
            q.gate.arm(now);
        }
        self.show_gates();
        if self.questions.is_empty() {
            return;
        }
        self.ready.start(
            TimerMode::SingleShot,
            ANSWER_DELAY + Duration::from_millis(5),
            || {
                with(|app, ui| {
                    let state = ui.global::<Ui>();
                    state.set_look(state.get_look() + 1);
                    app.show_gates();
                });
            },
        );
    }

    /// Put on the buttons what the gates say now.
    fn show_gates(&mut self) {
        let now = (self.now)();
        for i in 0..self.notices.row_count() {
            let Some(mut n) = self.notices.row_data(i) else {
                continue;
            };
            let Some(q) = self.questions.get(n.key.as_str()) else {
                continue;
            };
            if !matches!(n.kind, NoticeKind::Call | NoticeKind::Role) {
                continue;
            }
            let (seen, allow) = (q.gate.seen(), !q.sent && q.gate.may_allow(now));
            if (n.seen, n.allow, n.sent) != (seen, allow, q.sent) {
                (n.seen, n.allow, n.sent) = (seen, allow, q.sent);
                self.notices.set_row_data(i, n);
                self.writes += 1;
            }
        }
    }

    pub(crate) fn looked(&mut self, key: &str, tall: f32, room: f32, across: f32, offset: f32) {
        if let Some(q) = self.questions.get_mut(key) {
            q.gate.look(tall, room, across, offset);
            q.offset = offset;
            self.show_gates();
        }
    }

    /// Run a command from a button: say what went wrong, then draw anew.
    fn run(&mut self, command: Command) {
        self.failure.clear();
        self.call(command, |app, said| app.ran(said.err()));
    }

    fn ran(&mut self, failure: Option<String>) {
        if let Some(why) = failure {
            self.failure = why;
        }
        self.stale = true;
        self.refresh();
    }

    pub(crate) fn show_tab(&mut self, tab: Tab) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<Ui>();
        if state.get_tab() == tab {
            return;
        }
        state.set_search("".into());
        state.set_password_message("".into());
        self.failure.clear();
        state.set_tab(tab);
        self.draw_list();
        self.draw_notices();
        if tab == Tab::Activity {
            self.fetch_events();
        }
    }

    pub(crate) fn command(&mut self, command: ToolbarAction) {
        let Some(ui) = self.ui() else { return };
        match command {
            ToolbarAction::Add if ui.global::<Ui>().get_tab() == Tab::Roles => self.open_add_role(),
            ToolbarAction::Add => self.open_secret("", None, "cmd:add"),
            ToolbarAction::Refresh => self.ran(None),
            ToolbarAction::Pause => {
                let paused = self.overview.as_ref().is_some_and(|o| o.paused);
                self.run(Command::SetPaused { paused: !paused });
            }
            ToolbarAction::Lock => self.run(Command::Lock {}),
        }
    }

    pub(crate) fn searched(&mut self) {
        self.draw_list();
    }

    /* ---- the screens while the vault is not open ---- */

    pub(crate) fn retry(&mut self) {
        self.call(Command::Retry {}, |app, _| app.ran(None));
    }

    /// `true`: sent, and the fields are to be emptied.
    pub(crate) fn create(&mut self, first: &str, again: &str) -> bool {
        let Some(ui) = self.ui() else { return false };
        let state = ui.global::<Ui>();
        if let Some(why) = model::password_problem(first, again, true) {
            state.set_lock_error(why.into());
            return false;
        }
        state.set_lock_error("".into());
        state.set_lock_busy(true);
        let password = Hidden::new(first.to_owned());
        self.call(Command::CreateVault { password }, |app, said| {
            app.locked_reply(said);
        });
        true
    }

    pub(crate) fn unlock(&mut self, password: &str) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<Ui>();
        state.set_lock_error("".into());
        state.set_lock_busy(true);
        let password = Hidden::new(password.to_owned());
        self.call(Command::Unlock { password }, |app, said| {
            app.locked_reply(said);
        });
    }

    fn locked_reply(&mut self, said: Result<Value, String>) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<Ui>();
        state.set_lock_busy(false);
        match said {
            Ok(_) => self.refresh(),
            Err(why) => state.set_lock_error(line(&why).into()),
        }
    }

    pub(crate) fn reset(&mut self) {
        let Some(ui) = self.ui() else { return };
        ui.global::<Ui>().set_lock_busy(true);
        self.call(Command::ResetVault {}, |app, said| {
            // Listed for connecting again once there is a password.
            if let Ok(ids) = &said {
                app.reconnected.clear();
                app.reconnect = serde_json::from_value(ids.clone()).unwrap_or_default();
            }
            app.locked_reply(said);
        });
    }

    /* ---- notices ---- */

    pub(crate) fn notice(&mut self, key: &str, action: NoticeAction) {
        match action {
            NoticeAction::Once => self.answer(key, Answer::Once),
            NoticeAction::Window => self.answer(key, Answer::Window),
            NoticeAction::Always => self.answer(key, Answer::Always),
            NoticeAction::Deny => self.answer(key, Answer::Deny),
            NoticeAction::Done => {
                if let Some(id) = self.pending_id(key) {
                    // Not a refusal: the waiting agent hears "done".
                    self.run(Command::Answer {
                        id,
                        answer: Answer::Once,
                    });
                }
            }
            NoticeAction::Add => {
                if let Some(id) = self.pending_id(key) {
                    self.open_secret("", Some(id), &format!("want:{key}"));
                }
            }
            NoticeAction::Change => {
                let role = self.overview.as_ref().and_then(|o| {
                    o.pending
                        .iter()
                        .find(|q| model::question_key(q) == key)
                        .map(|q| q.role.clone())
                });
                if let Some(role) = role {
                    self.open_role(&role, &format!("change:{key}"));
                }
            }
            NoticeAction::Accept => {
                self.failure.clear();
                self.call(Command::AcceptOutsideChange {}, |app, said| {
                    if let Ok(ids) = &said {
                        app.reconnected.clear();
                        app.reconnect = serde_json::from_value(ids.clone()).unwrap_or_default();
                    }
                    app.ran(said.err());
                });
            }
            NoticeAction::Dismiss => self.run(Command::DismissPortWarning {}),
            NoticeAction::InstallUpdate => self.run(Command::InstallUpdate {}),
            NoticeAction::ReleaseNotes => self.run(Command::OpenReleaseNotes {}),
            NoticeAction::DismissUpdate => {
                let latest = self.overview.as_ref().and_then(|o| o.update.latest.clone());
                if let Some(version) = latest {
                    self.run(Command::DismissUpdate { version });
                }
            }
            NoticeAction::NewTokens => self.show_tab(Tab::Roles),
            NoticeAction::CloseList => {
                self.reconnect.clear();
                self.draw_notices();
            }
        }
    }

    fn pending_id(&self, key: &str) -> Option<u64> {
        self.overview
            .as_ref()?
            .pending
            .iter()
            .find(|q| model::question_key(q) == key)
            .map(|q| q.id)
    }

    fn answer(&mut self, key: &str, answer: Answer) {
        let Some(o) = &self.overview else { return };
        let Some(q) = model::questions(o).find(|q| model::question_key(q) == key) else {
            return;
        };
        let (id, kind) = (q.id, q.kind.clone());
        let now = (self.now)();
        let Some(state) = self.questions.get_mut(key) else {
            return;
        };
        // The last word is the gate's, with what was on screen last.
        if state.sent || !gate::may_answer(&kind, answer, &state.gate, now) {
            return;
        }
        state.sent = true;
        self.show_gates();
        self.call(Command::Answer { id, answer }, |app, _| app.ran(None));
    }

    pub(crate) fn connect_again(&mut self, id: String) {
        // A second token would stop the first: ask before that.
        if self.reconnected.contains(&id) {
            return self.open_token(&id, &format!("connect:{id}"));
        }
        if self.making_token {
            return;
        }
        self.making_token = true;
        self.call(
            Command::NewRoleToken { id: id.clone() },
            move |app, said| {
                app.making_token = false;
                match said {
                    Ok(Value::String(token)) => {
                        let token = Hidden::new(token);
                        app.reconnected.insert(id.clone());
                        app.draw_notices();
                        app.return_to = format!("connect:{id}");
                        app.open_connect(&id, token, "");
                    }
                    Ok(_) => {}
                    Err(why) => {
                        app.failure = why;
                        app.draw_notices();
                    }
                }
            },
        );
    }

    /* ---- the side panel ---- */

    fn panel(&mut self, kind: PanelKind, title: &str, from: &str) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<Ui>();
        if state.get_panel() == PanelKind::None {
            self.return_to = from.to_string();
        }
        self.panel_seq += 1;
        state.set_panel_error("".into());
        state.set_panel_busy(false);
        state.set_confirm(false);
        state.set_panel_title(line(title).into());
        // The panel is built anew, also from one of the same kind.
        state.set_panel(kind);
    }

    pub(crate) fn close_panel(&mut self, give_back: bool) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<Ui>();
        if state.get_panel() == PanelKind::None {
            return;
        }
        self.panel_seq += 1;
        state.set_panel(PanelKind::None);
        state.set_confirm(false);
        state.set_panel_error("".into());
        // Nothing typed or shown in a panel stays behind.
        let secret = ui.global::<SecretForm>();
        secret.set_value("".into());
        let connect = ui.global::<ConnectForm>();
        connect.set_code("".into());
        connect.set_warning("".into());
        connect.set_env_line("".into());
        self.ways.clear();
        if give_back && !self.return_to.is_empty() {
            ui.global::<Focus>()
                .set_want(self.return_to.as_str().into());
        }
    }

    /// A row or link: open its panel.
    pub(crate) fn open(&mut self, what: OpenKind, name: &str) {
        match what {
            OpenKind::Secret => self.open_secret(name, None, &format!("secret:{name}")),
            OpenKind::Role => self.open_role(name, &format!("role:{name}")),
            OpenKind::SecretOfRole => self.open_role(name, ""),
        }
    }

    /// The panel of a secret; `name` empty for a new one.
    fn open_secret(&mut self, name: &str, wanted: Option<u64>, from: &str) {
        let Some(ui) = self.ui() else { return };
        let Some(o) = self.open_vault().cloned() else {
            return;
        };
        let secret = o.secrets.iter().find(|s| line(&s.name) == name);
        if !name.is_empty() && secret.is_none() {
            return;
        }
        let f = ui.global::<SecretForm>();
        let is_new = secret.is_none();
        self.target = secret.map(|s| s.name.clone()).unwrap_or_default();
        self.wanted = None;
        self.wanted_url = None;
        self.wanted_service = None;
        f.set_is_new(is_new);
        f.set_service(0);
        f.set_name(self.target.as_str().into());
        f.set_project(
            secret
                .and_then(|s| s.project.as_deref())
                .unwrap_or("")
                .into(),
        );
        f.set_projects(strings(model::projects(&o)));
        f.set_value("".into());
        f.set_value_missing(secret.is_some_and(|s| s.has_value == Some(false)));
        f.set_address(secret.map_or("", |s| &s.base_url).into());
        f.set_description(secret.map_or("", |s| &s.description).into());
        f.set_paths(
            secret
                .map(|s| s.paths.join("\n"))
                .unwrap_or_default()
                .into(),
        );
        f.set_always_ask(secret.is_some_and(|s| s.always_ask));
        f.set_more(false);
        let (how, how_name, prefix) = match secret.map(|s| &s.send) {
            None | Some(SendAs::Bearer) => (0, "", ""),
            Some(SendAs::Header { name, prefix }) => {
                (1, name.as_str(), prefix.as_deref().unwrap_or(""))
            }
            Some(SendAs::Basic { username }) => (2, username.as_str(), ""),
            Some(SendAs::Query { name }) => (3, name.as_str(), ""),
        };
        f.set_how(how);
        f.set_how_name(how_name.into());
        f.set_prefix(prefix.into());
        let headers = secret
            .map(|s| model::header_lines(&s.headers))
            .unwrap_or_default();
        let form = secret.is_some_and(|s| s.form);
        f.set_advanced(!headers.is_empty() || form);
        f.set_headers(headers.into());
        f.set_form_data(form);
        f.set_used_by(strings(
            model::used_by(&o.roles, &self.target).into_iter().map(line),
        ));
        f.set_wanted("".into());
        f.set_wanted_address("".into());
        f.set_access_role("".into());
        f.set_focus_value(false);
        let question = wanted.and_then(|id| o.pending.iter().find(|q| q.id == id));
        if let Some(q) = question {
            self.fill_wanted(&o, q);
        }
        self.show_offer();
        let title = if is_new {
            "Add secret".to_string()
        } else {
            self.target.clone()
        };
        self.panel(PanelKind::Secret, &title, from);
    }

    /// The new secret an agent asks for: all but the value, and never the
    /// address it gave.
    fn fill_wanted(&mut self, o: &Overview, q: &Pending) {
        let Some(ui) = self.ui() else { return };
        let PendingKind::Access {
            service,
            url,
            name,
            needs,
            auth,
            auth_name,
            ..
        } = &q.kind
        else {
            return;
        };
        let f = ui.global::<SecretForm>();
        self.wanted = Some(q.id);
        self.wanted_url.clone_from(url);
        f.set_wanted(format!("{} asks for {}.", model::asker(q), line(service)).into());
        // Shown to be checked, filled in only when the person says so.
        f.set_wanted_address(block(url.as_deref().unwrap_or("")).into());
        let project = q.role.split_once('/').map_or("", |(project, _)| project);
        f.set_project(line(project).into());
        self.wanted_service = model::guess_service(service);
        if let Some(i) = self.wanted_service.and_then(|i| i32::try_from(i + 1).ok()) {
            f.set_service(i);
            self.picked_service(i);
        } else {
            if let Some(name) = name {
                f.set_name(model::free_name(&o.secrets, &line(name)).into());
            }
            let how = match auth {
                None | Some(Auth::Bearer) => 0,
                Some(Auth::Header) => 1,
                Some(Auth::Basic) => 2,
                Some(Auth::Query) => 3,
            };
            f.set_how(how);
            if how != 0 {
                f.set_how_name(line(auth_name.as_deref().unwrap_or("")).into());
                f.set_more(true);
            }
        }
        f.set_access_role(line(&q.role).into());
        f.set_access_client(match q.client.as_str() {
            "" => "the agent that asks".into(),
            client => line(client).into(),
        });
        f.set_access_read(Level::Ask as i32);
        let change = *needs == Scope::Change;
        f.set_access_write(if change { Level::Ask } else { Level::Off } as i32);
        f.set_focus_value(!f.get_address().is_empty());
    }

    /// Whether the agent's address may be taken over, or is not the one of
    /// the service chosen.
    fn show_offer(&self) {
        let Some(ui) = self.ui() else { return };
        let f = ui.global::<SecretForm>();
        // The one chosen, else the one the agent named: choosing "Something
        // else" does not take the warning away.
        let known = usize::try_from(f.get_service() - 1)
            .ok()
            .or(self.wanted_service)
            .and_then(|i| SERVICES.get(i));
        let offered = self
            .wanted_url
            .as_deref()
            .map(|url| model::offered_address(url, known));
        f.set_use_address(offered == Some(Offered::Use));
        f.set_foreign(match offered {
            Some(Offered::Foreign(service)) => service.into(),
            _ => "".into(),
        });
    }

    /// The person clicked "Use this address".
    pub(crate) fn use_wanted_address(&mut self) {
        if let (Some(ui), Some(url)) = (self.ui(), &self.wanted_url) {
            ui.global::<SecretForm>().set_address(url.into());
        }
    }

    pub(crate) fn picked_service(&mut self, index: i32) {
        let Some(ui) = self.ui() else { return };
        self.show_offer();
        let Some(o) = &self.overview else { return };
        let Some(service) = usize::try_from(index - 1)
            .ok()
            .and_then(|i| SERVICES.get(i))
        else {
            return;
        };
        let f = ui.global::<SecretForm>();
        if f.get_name().is_empty() {
            f.set_name(model::free_name(&o.secrets, service.name).into());
        }
        f.set_address(service.address.into());
        f.set_how(i32::from(service.header.is_some()));
        f.set_how_name(service.header.unwrap_or("").into());
        let fixed = service
            .fixed
            .map(|(n, v)| format!("{n}: {v}"))
            .unwrap_or_default();
        f.set_advanced(!fixed.is_empty() || service.form);
        f.set_headers(fixed.into());
        f.set_form_data(service.form);
        f.set_prefix("".into());
    }

    fn open_role(&mut self, id: &str, from: &str) {
        let Some(ui) = self.ui() else { return };
        let Some(o) = self.open_vault() else { return };
        let Some(role) = o
            .roles
            .iter()
            .find(|r| line(&r.id) == id || r.id == id)
            .cloned()
        else {
            return;
        };
        let (project, terminal) = (role.project, role.terminal);
        self.target = role.id;
        self.grants = role.grants;
        let f = ui.global::<RoleForm>();
        f.set_id(line(&self.target).into());
        f.set_terminal(terminal);
        f.set_status("".into());
        self.draw_grants(&project);
        f.set_extra_status("".into());
        self.draw_role_extras();
        let title = self.target.clone();
        self.panel(PanelKind::Role, &title, from);
    }

    /// "Also gets" and "Connected now" of the role panel.
    fn draw_role_extras(&mut self) {
        let Some(o) = &self.overview else { return };
        let Some(role) = o.roles.iter().find(|r| r.id == self.target) else {
            return;
        };
        let others = model::siblings(o, role);
        let also: Vec<AlsoRow> = others
            .iter()
            .map(|r| AlsoRow {
                name: line(&r.name).into(),
                on: role.also.contains(&r.name),
            })
            .collect();
        let now = (self.wall)();
        let mut rows = Vec::new();
        for s in model::sessions_of(o, &role.id) {
            let session = s.id.to_string();
            let client = model::client_of(s);
            let opened = model::when(s.opened_at, &now.with_timezone(&chrono::Local));
            rows.push(SessionRow {
                key: session.as_str().into(),
                session: session.as_str().into(),
                text: client.as_str().into(),
                times: format!("Opened {opened}, used {}", model::ago(s.used_at, now)).into(),
                ..Default::default()
            });
            for r in &others {
                let always = role.also.contains(&r.name);
                let name = line(&r.name);
                rows.push(SessionRow {
                    key: format!("{session}/{name}").into(),
                    session: session.as_str().into(),
                    role: name.as_str().into(),
                    text: name.as_str().into(),
                    label: format!("{name} for {client}, opened {opened}").into(),
                    on: always || s.extra.contains(&r.id),
                    always,
                    ..Default::default()
                });
            }
        }
        self.writes += sync(&self.also_rows, also, |r| r.name.clone());
        self.writes += sync(&self.session_rows, rows, |r| r.key.clone());
    }

    /// Every session of the panel's role gets `name`, or no longer.
    pub(crate) fn set_also(&mut self, name: &str, on: bool) {
        let Some(o) = &mut self.overview else { return };
        let Some(i) = o.roles.iter().position(|r| r.id == self.target) else {
            return;
        };
        let Some(name) = model::siblings(o, &o.roles[i])
            .iter()
            .find(|r| line(&r.name) == name)
            .map(|r| r.name.clone())
        else {
            return;
        };
        let also = &mut o.roles[i].also;
        also.retain(|n| *n != name);
        if on {
            also.push(name);
        }
        let also = also.clone();
        let id = self.target.clone();
        self.set_extra(Command::SetRoleAlso { id, also });
    }

    /// Give one session the role `name`, or take it away.
    pub(crate) fn set_session_role(&mut self, session: &str, name: &str, on: bool) {
        let Some(o) = &mut self.overview else { return };
        let Some(role) = o.roles.iter().find(|r| r.id == self.target) else {
            return;
        };
        let Some(wanted) = model::siblings(o, role)
            .iter()
            .find(|r| line(&r.name) == name)
            .map(|r| r.id.clone())
        else {
            return;
        };
        let Some(s) = o
            .sessions
            .iter_mut()
            .find(|s| s.role == self.target && s.id.to_string() == session)
        else {
            return;
        };
        s.extra.retain(|id| *id != wanted);
        if on {
            s.extra.push(wanted);
        }
        let (id, roles) = (s.id, s.extra.clone());
        self.set_extra(Command::SetSessionRoles { id, roles });
    }

    /// Send a change of extra roles. It is on screen already, so that the
    /// next one builds on it; the core's answer has the last word.
    fn set_extra(&mut self, command: Command) {
        self.draw_role_extras();
        let seq = self.panel_seq;
        self.call(command, move |app, said| {
            if let Some(ui) = app.ui()
                && seq == app.panel_seq
            {
                ui.global::<RoleForm>().set_extra_status(match said {
                    Ok(_) => "Saved.".into(),
                    Err(why) => line(&why).into(),
                });
            }
            app.stale = true;
            app.refresh();
        });
    }

    fn open_add_role(&mut self) {
        let Some(ui) = self.ui() else { return };
        let Some(o) = self.open_vault() else { return };
        let projects = model::projects(o);
        self.target.clear();
        self.grants.clear();
        let f = ui.global::<RoleForm>();
        f.set_project("".into());
        f.set_name("".into());
        f.set_projects(strings(projects));
        f.set_terminal(true);
        f.set_status("".into());
        self.draw_grants("");
        self.panel(PanelKind::AddRole, "Add role", "cmd:add");
    }

    fn draw_grants(&mut self, project: &str) {
        let Some(o) = &self.overview else { return };
        let secrets = model::grantable(&o.secrets, project);
        self.grants
            .retain(|name, _| secrets.iter().any(|s| s.name == *name));
        let rows: Vec<GrantRow> = secrets
            .iter()
            .map(|s| {
                let g = self.grants.get(&s.name).copied().unwrap_or_default();
                GrantRow {
                    name: line(&s.name).into(),
                    always_ask: s.always_ask,
                    read: g.read as i32,
                    write: g.write as i32,
                }
            })
            .collect();
        sync(&self.grant_rows, rows, |r| r.name.clone());
    }

    /// The project typed for a new role decides which secrets it can have.
    pub(crate) fn project_edited(&mut self) {
        let Some(ui) = self.ui() else { return };
        let project = ui.global::<RoleForm>().get_project();
        self.draw_grants(project.trim());
    }

    pub(crate) fn set_grant(&mut self, row: i32, write: bool, level: i32) {
        let Ok(at) = usize::try_from(row) else {
            return;
        };
        let Some(mut row_data) = self.grant_rows.row_data(at) else {
            return;
        };
        let g = self.grants.entry(row_data.name.to_string()).or_default();
        if write {
            g.write = model::level_of(level);
            row_data.write = level;
        } else {
            g.read = model::level_of(level);
            row_data.read = level;
        }
        self.grant_rows.set_row_data(at, row_data);
    }

    pub(crate) fn set_all(&mut self, kind: i32) {
        let Some(&(read, write)) = usize::try_from(kind).ok().and_then(|i| model::KINDS.get(i))
        else {
            return;
        };
        for i in 0..self.grant_rows.row_count() {
            let Some(mut row) = self.grant_rows.row_data(i) else {
                continue;
            };
            self.grants
                .insert(row.name.to_string(), Grant { read, write });
            (row.read, row.write) = (read as i32, write as i32);
            self.grant_rows.set_row_data(i, row);
        }
    }

    pub(crate) fn set_terminal(&mut self, on: bool) {
        let seq = self.panel_seq;
        let id = self.target.clone();
        self.call(Command::SetRoleTerminal { id, on }, move |app, said| {
            if let Some(ui) = app.ui()
                && seq == app.panel_seq
            {
                let f = ui.global::<RoleForm>();
                match said {
                    Ok(_) => f.set_status("Saved.".into()),
                    Err(why) => {
                        f.set_terminal(!on);
                        f.set_status(line(&why).into());
                    }
                }
            }
            app.refresh();
        });
    }

    fn open_token(&mut self, id: &str, from: &str) {
        self.target = id.to_string();
        self.panel(PanelKind::Token, &format!("Connect an agent as {id}"), from);
    }

    /// "Connect an agent" in a role's panel.
    pub(crate) fn connect_role(&mut self) {
        let id = self.target.clone();
        self.open_token(&id, "");
    }

    fn open_connect(&mut self, id: &str, token: Hidden, warning: &str) {
        let Some(ui) = self.ui() else { return };
        let url = self
            .overview
            .as_ref()
            .map(|o| o.url.clone())
            .unwrap_or_default();
        self.ways = model::connect_ways(&url, &token);
        drop(token);
        let f = ui.global::<ConnectForm>();
        f.set_agents(strings(self.ways.iter().map(|w| w.label.to_string())));
        f.set_agent(0);
        f.set_warning(line(warning).into());
        self.picked_agent();
        let from = self.return_to.clone();
        self.panel(
            PanelKind::Connect,
            &format!("Connect an agent as {id}"),
            &from,
        );
    }

    pub(crate) fn picked_agent(&mut self) {
        let Some(ui) = self.ui() else { return };
        let f = ui.global::<ConnectForm>();
        let Some(way) = usize::try_from(f.get_agent())
            .ok()
            .and_then(|i| self.ways.get(i))
        else {
            return;
        };
        f.set_hint(way.hint.into());
        f.set_code(way.code.as_str().into());
        f.set_ignore_file(way.ignore_file);
        let (file, env_line) = way.env.as_ref().map_or(("", ""), |(f, l)| (f, l.as_str()));
        f.set_env_file(file.into());
        f.set_env_line(env_line.into());
        f.set_copied(false);
        f.set_line_copied(false);
    }

    /// The main button of the panel.
    pub(crate) fn save(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<Ui>();
        if state.get_panel_busy() || state.get_confirm() {
            return;
        }
        let kind = state.get_panel();
        let command = match kind {
            PanelKind::Secret => {
                let f = ui.global::<SecretForm>();
                let input = model::SecretInput {
                    name: f.get_name().into(),
                    project: f.get_project().into(),
                    value: Hidden::new(f.get_value().as_str().to_owned()),
                    address: f.get_address().into(),
                    description: f.get_description().into(),
                    paths: f.get_paths().into(),
                    always_ask: f.get_always_ask(),
                    how: f.get_how(),
                    how_name: f.get_how_name().into(),
                    prefix: f.get_prefix().into(),
                    headers: f.get_headers().into(),
                    form: f.get_form_data(),
                };
                let (entry, value) = match model::secret_entry(input) {
                    Ok(made) => made,
                    Err(why) => return state.set_panel_error(why.into()),
                };
                let mut grant = None;
                if self.wanted.is_some() {
                    let given = Grant {
                        read: model::level_of(f.get_access_read()),
                        write: model::level_of(f.get_access_write()),
                    };
                    if given == Grant::default() {
                        let why = "Let the role read or change with it: choose \"Ask me\" or \
                                   \"Yes\".";
                        return state.set_panel_error(why.into());
                    }
                    grant = Some(json!(given));
                }
                Command::SaveSecret {
                    entry,
                    value,
                    is_new: f.get_is_new(),
                    question: self.wanted,
                    grant,
                }
            }
            PanelKind::Role => Command::SetGrants {
                id: self.target.clone(),
                grants: model::grants_value(&self.grants),
            },
            PanelKind::AddRole => return self.add_role(),
            PanelKind::Token => {
                let id = self.target.clone();
                let seq = self.begin();
                return self.call(
                    Command::NewRoleToken { id: id.clone() },
                    move |app, said| match said {
                        Ok(Value::String(token)) if seq == app.panel_seq => {
                            let token = Hidden::new(token);
                            app.refresh();
                            app.open_connect(&id, token, "");
                        }
                        said => app.saved(seq, said),
                    },
                );
            }
            _ => return,
        };
        let seq = self.begin();
        self.call(command, move |app, said| app.saved(seq, said));
    }

    /// The panel waits for the core; returns which panel that is.
    fn begin(&mut self) -> u64 {
        if let Some(ui) = self.ui() {
            let state = ui.global::<Ui>();
            state.set_panel_busy(true);
            state.set_panel_error("".into());
        }
        self.panel_seq
    }

    /// The core has done, or refused, what the panel `seq` asked.
    fn saved(&mut self, seq: u64, said: Result<Value, String>) {
        let Some(ui) = self.ui() else { return };
        if seq != self.panel_seq {
            return self.refresh();
        }
        let state = ui.global::<Ui>();
        state.set_panel_busy(false);
        match said {
            Ok(_) => {
                // The value is stored: it leaves the field.
                ui.global::<SecretForm>().set_value("".into());
                self.close_panel(true);
                self.refresh();
            }
            Err(why) => state.set_panel_error(line(&why).into()),
        }
    }

    fn add_role(&mut self) {
        let Some(ui) = self.ui() else { return };
        let f = ui.global::<RoleForm>();
        let project = f.get_project().trim().to_string();
        let name = f.get_name().trim().to_string();
        let terminal = f.get_terminal();
        let id = format!("{project}/{name}");
        let seq = self.begin();
        let command = Command::AddRole {
            project,
            name,
            grants: model::grants_value(&self.grants),
        };
        self.call(command, move |app, said| match said {
            Ok(Value::String(token)) => {
                let held = Hidden::new(token);
                if terminal {
                    return app.added(&id, held, "");
                }
                // The token is shown only once, so it must appear whatever
                // happens here.
                let off = Command::SetRoleTerminal {
                    id: id.clone(),
                    on: false,
                };
                app.call(off, move |app, said| {
                    let warning = said
                        .err()
                        .map(|e| format!("Terminal answers are still on: {e}"))
                        .unwrap_or_default();
                    app.added(&id, held, &warning);
                });
            }
            said => app.saved(seq, said),
        });
    }

    fn added(&mut self, id: &str, token: Hidden, warning: &str) {
        self.refresh();
        // Shown whatever was pressed meanwhile: it cannot be had again.
        self.open_connect(id, token, warning);
    }

    /// "Delete it now".
    pub(crate) fn delete(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<Ui>();
        let command = match state.get_panel() {
            PanelKind::Secret => Command::DeleteSecret {
                name: self.target.clone(),
            },
            PanelKind::Role => Command::DeleteRole {
                id: self.target.clone(),
            },
            _ => return,
        };
        // What was opened is gone then.
        self.return_to = "cmd:add".into();
        let seq = self.begin();
        self.call(command, move |app, said| app.saved(seq, said));
    }

    /* ---- settings ---- */

    pub(crate) fn stay(&mut self, minutes: i32) {
        if let Ok(minutes) = u32::try_from(minutes) {
            self.run(Command::SetUnlockMinutes { minutes });
        }
    }

    pub(crate) fn set_autostart(&mut self, on: bool) {
        self.run(Command::SetAutostart { on });
    }

    /// `true`: sent, and the fields are to be emptied.
    pub(crate) fn change_password(&mut self, current: &str, new: &str, again: &str) -> bool {
        let Some(ui) = self.ui() else { return false };
        let state = ui.global::<Ui>();
        let say = |text: &str, bad: bool| {
            state.set_password_bad(bad);
            state.set_password_message(line(text).into());
        };
        if let Some(why) = model::password_problem(new, again, false) {
            say(why, true);
            return false;
        }
        say("Changing...", false);
        state.set_password_busy(true);
        let command = Command::ChangePassword {
            current: Hidden::new(current.to_owned()),
            new: Hidden::new(new.to_owned()),
        };
        self.call(command, |app, said| {
            let Some(ui) = app.ui() else { return };
            let state = ui.global::<Ui>();
            state.set_password_busy(false);
            state.set_password_bad(said.is_err());
            state.set_password_message(match said {
                Ok(_) => "Password changed.".into(),
                Err(why) => line(&why).into(),
            });
        });
        true
    }
}

#[cfg(test)]
impl App {
    /// How far the text of question `key` is scrolled.
    pub(crate) fn offset(&self, key: &str) -> Option<f32> {
        self.questions.get(key).map(|q| q.offset)
    }
}
