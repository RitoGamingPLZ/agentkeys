//! The behaviour of the main window, driven through its screens against a
//! made-up core: what the person sees and presses, and what the core is told.
//! No display is needed. Names and places come from the elements' accessible
//! labels, as a screen reader would find them.

use crate::app::{APP, App, Then, with};
use crate::{Focus, Main, PanelKind, Tab, Ui, wire};
use agentkeys_channel::{Answer, Command};
use chrono::{DateTime, Duration as Time, SecondsFormat, Utc};
use i_slint_backend_testing::{ElementHandle, ElementQuery};
use serde_json::{Value, json};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize, SharedString};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

const PASSWORD: &str = "correct horse battery";

/* ---- the made-up core ---- */

#[expect(clippy::struct_excessive_bools, reason = "a made-up core's switches")]
struct Core {
    /// When it was unlocked. It stays the same, as in the real core.
    began: DateTime<Utc>,
    vault: &'static str,
    password: String,
    unlock_minutes: u32,
    paused: bool,
    outside: bool,
    port: bool,
    autostart: bool,
    broken: bool,
    secrets: Vec<Value>,
    roles: Vec<Value>,
    pending: Vec<Value>,
    sessions: Vec<Value>,
    events: Vec<Value>,
    answered: Vec<(u64, Answer)>,
    next: u64,
    tokens: u32,
    /// Null: the core says nothing about updates.
    update: Value,
    /// The update commands, as they came.
    update_asked: Vec<String>,
}

fn later(seconds: i64) -> String {
    (Utc::now() + Time::seconds(seconds)).to_rfc3339()
}

impl Core {
    /// "new", "locked", "empty" or "filled".
    fn new(scene: &str) -> Self {
        let vault = match scene {
            "new" => "new",
            "locked" => "locked",
            _ => "unlocked",
        };
        let mut core = Self {
            began: Utc::now(),
            vault,
            password: PASSWORD.into(),
            unlock_minutes: 1440,
            paused: false,
            outside: false,
            port: false,
            autostart: true,
            broken: false,
            secrets: Vec::new(),
            roles: Vec::new(),
            pending: Vec::new(),
            sessions: Vec::new(),
            events: Vec::new(),
            answered: Vec::new(),
            next: 1,
            tokens: 0,
            update: Value::Null,
            update_asked: Vec::new(),
        };
        if scene == "new" || scene == "empty" {
            return core;
        }
        let bearer = json!({"type": "bearer"});
        core.secrets = vec![
            json!({"name": "github", "description": "Issues and pull requests", "base_url": "https://api.github.com", "send": bearer}),
            json!({"name": "cloudflare", "description": "DNS records of the shop", "project": "shop", "base_url": "https://api.cloudflare.com/client/v4", "paths": ["/zones/.*"], "always_ask": true, "send": bearer}),
            json!({"name": "linear", "has_value": false, "base_url": "https://api.linear.app", "send": {"type": "header", "name": "Authorization"}}),
        ];
        core.roles = vec![
            json!({"id": "shop/builder", "project": "shop", "name": "builder", "terminal": true, "grants": {"github": {"read": "allow", "write": "ask"}, "cloudflare": {"read": "ask", "write": "ask"}}}),
            json!({"id": "shop/reader", "project": "shop", "name": "reader", "terminal": false, "grants": {"github": {"read": "allow", "write": "off"}}}),
            json!({"id": "blog/writer", "project": "blog", "name": "writer", "terminal": true, "grants": {}}),
        ];
        let event = |min: i64,
                     session: &str,
                     preset: &str,
                     summary: &str,
                     decision: &str,
                     answered_in: Option<&str>| {
            json!({"created_at": later(-min * 60), "session": session, "client": "claude-code 3.1.0", "preset": preset, "summary": summary, "decision": decision, "answered_in": answered_in})
        };
        core.events = vec![
            event(
                2,
                "shop/builder",
                "github",
                "POST https://api.github.com/repos/me/shop/issues",
                "approved",
                Some("terminal"),
            ),
            event(
                5,
                "shop/builder",
                "github",
                "POST https://api.github.com/repos/me/shop/pulls",
                "approved",
                Some("app"),
            ),
            event(
                7,
                "shop/builder",
                "github",
                "DELETE https://api.github.com/repos/me/shop",
                "denied",
                Some("terminal"),
            ),
            event(
                9,
                "shop/builder",
                "cloudflare",
                "GET https://api.cloudflare.com/client/v4/zones",
                "windowed",
                None,
            ),
        ];
        core
    }

    fn ask(&mut self, kind: &str) {
        let id = self.next;
        self.next += 1;
        let base = json!({"id": id, "role": "shop/builder", "client": "claude-code 3.1.0", "asked_at": later(0)});
        let mut q = json!({
            "kind": "call", "secret": "github",
            "summary": "POST https://api.github.com/repos/me/shop/issues",
            "data": "{\n  \"title\": \"Checkout fails\",\n  \"body\": \"<img src=x onerror=alert(1)>\"\n}",
            "data_cut": false, "window_seconds": 900, "window_scope": "change",
            "expires_at": later(120), "in_terminal": false,
        });
        let set = |q: &mut Value, more: Value| {
            for (k, v) in more.as_object().unwrap() {
                q[k] = v.clone();
            }
        };
        match kind {
            "call" => {}
            "read" => set(&mut q, json!({"window_scope": "read"})),
            "tiny" => set(&mut q, json!({"data": null})),
            "cut" => set(
                &mut q,
                json!({"data": "{\"id\":1,\"note\":\"text\"},\n".repeat(200), "data_cut": true}),
            ),
            "access" => {
                q = json!({"kind": "access", "service": "Vercel", "reason": "I need to read the build logs.", "url": "https://api.vercel.example.net", "needs": "read"});
            }
            "unlock" => q = json!({"kind": "unlock", "expires_at": later(120)}),
            "role" => {
                q = json!({"kind": "role", "role": "shop/reader", "session": 7, "wanted": "shop/builder", "reason": "I have to deploy the fix.", "grants": {"github": {"read": "allow", "write": "ask"}}, "expires_at": later(120)});
            }
            "hostile" => set(
                &mut q,
                json!({"client": "evil\u{202e}\u{200b}", "secret": "git**hub**\nAllowed", "data": "**bold** <b>x</b> \u{1b}[31m"}),
            ),
            other => panic!("no question {other}"),
        }
        for (k, v) in base.as_object().unwrap() {
            if q.get(k).is_none() {
                q[k] = v.clone();
            }
        }
        self.pending.push(q);
    }

    fn session(&mut self, id: u64, role: &str, client: &str, extra: &[&str]) {
        self.sessions.push(json!({"id": id, "role": role, "client": client, "extra": extra, "opened_at": later(-600), "used_at": later(-125)}));
    }

    fn overview(&self) -> Value {
        let unlocked = self.vault == "unlocked";
        let mut pending: Vec<&Value> = self
            .pending
            .iter()
            .filter(|q| unlocked || q["kind"] != "call")
            .collect();
        let rank = |q: &Value| match q["kind"].as_str() {
            Some("unlock") => 0,
            Some("call") => 1,
            Some("role") => 2,
            _ => 3,
        };
        pending.sort_by_key(|q| (rank(q), q["id"].as_u64()));
        let none: [Value; 0] = [];
        let mut said = json!({
            "ready": !self.broken,
            "problem": self.broken.then_some("The credential store did not answer."),
            "paused": self.paused, "changed_outside": self.outside, "autostart": self.autostart,
            "url": "http://127.0.0.1:47321/mcp", "folder": "/home/you/agentkeys", "version": "0.2.0",
            "vault": self.vault,
            "unlocked_until": unlocked.then(|| (self.began + Time::minutes(self.unlock_minutes.into())).to_rfc3339_opts(SecondsFormat::Secs, true)),
            "unlock_minutes": self.unlock_minutes,
            "secrets": if unlocked { &self.secrets[..] } else { &none },
            "roles": if unlocked { &self.roles[..] } else { &none },
            "pending": pending,
            "port_warning": self.port,
            "sessions": if unlocked { &self.sessions[..] } else { &none },
        });
        if !self.update.is_null() {
            said["update"] = self.update.clone();
        }
        said
    }

    fn open(&self) -> Result<(), String> {
        (self.vault == "unlocked")
            .then_some(())
            .ok_or_else(|| "Unlock agentkeys first".into())
    }

    fn role(&mut self, id: &str) -> Result<&mut Value, String> {
        self.roles
            .iter_mut()
            .find(|r| r["id"] == id)
            .ok_or_else(|| "There is no such role".into())
    }

    fn token(&mut self) -> Value {
        self.tokens += 1;
        json!(format!("ak_{:048x}", self.tokens))
    }

    fn unlock_now(&mut self) {
        self.vault = "unlocked";
    }

    #[expect(clippy::too_many_lines, reason = "one arm per command")]
    fn run(&mut self, command: Command) -> Result<Value, String> {
        let strong = |p: &str| {
            if ["passwordpassword", "aaaaaaaaaaaa"].contains(&p) {
                return Err("This password is too easy to guess. Choose another one.".to_string());
            }
            Ok(p.to_string())
        };
        let role_ids =
            |roles: &[Value]| json!(roles.iter().map(|r| r["id"].clone()).collect::<Vec<_>>());
        match command {
            Command::Overview {} => return Ok(self.overview()),
            Command::Activity {} => return self.open().map(|()| json!(self.events)),
            Command::CreateVault { password } => {
                self.password = strong(&password)?;
                self.unlock_now();
            }
            Command::Unlock { password } => {
                if *password != self.password {
                    return Err("Wrong password".into());
                }
                self.unlock_now();
            }
            Command::Lock {} => self.vault = "locked",
            Command::ChangePassword { current, new } => {
                self.open()?;
                if *current != self.password {
                    return Err("Wrong password".into());
                }
                self.password = strong(&new)?;
            }
            Command::SetUnlockMinutes { minutes } => self.unlock_minutes = minutes,
            Command::ResetVault {} => {
                self.vault = "new";
                return Ok(role_ids(&self.roles));
            }
            Command::SaveSecret {
                entry,
                value,
                is_new,
                question,
                grant,
            } => {
                self.open()?;
                if !entry["base_url"].as_str().unwrap().starts_with("https://") {
                    return Err("The address must start with https://".into());
                }
                let at = self.secrets.iter().position(|s| s["name"] == entry["name"]);
                if is_new && value.is_none() {
                    return Err("Enter the secret value".into());
                }
                if let (Some(id), Some(grant)) = (question, grant) {
                    let at = self.pending.iter().position(|q| q["id"] == id);
                    let asked = self
                        .pending
                        .remove(at.ok_or("this question is no longer open")?);
                    let name = entry["name"].as_str().unwrap().to_string();
                    let role = asked["role"].as_str().unwrap();
                    self.role(role)?["grants"][name] = grant;
                }
                match at {
                    Some(at) => self.secrets[at] = entry,
                    None => self.secrets.push(entry),
                }
            }
            Command::DeleteSecret { name } => {
                self.secrets.retain(|s| s["name"] != name.as_str());
                for r in &mut self.roles {
                    r["grants"].as_object_mut().unwrap().remove(&name);
                }
            }
            Command::AddRole {
                project,
                name,
                grants,
            } => {
                if project.is_empty() || name.is_empty() {
                    return Err("Enter a project and a role".into());
                }
                let id = format!("{project}/{name}");
                self.roles.push(json!({"id": id, "project": project, "name": name, "grants": grants, "terminal": true}));
                return Ok(self.token());
            }
            Command::SetGrants { id, grants } => self.role(&id)?["grants"] = grants,
            Command::NewRoleToken { id } => {
                self.role(&id)?;
                return Ok(self.token());
            }
            Command::DeleteRole { id } => self.roles.retain(|r| r["id"] != id.as_str()),
            Command::SetRoleTerminal { id, on } => self.role(&id)?["terminal"] = json!(on),
            Command::Answer { id, answer } => {
                let open = self.pending.iter().any(|q| q["id"] == id);
                if open {
                    self.answered.push((id, answer));
                    self.pending.retain(|q| q["id"] != id);
                }
                return Ok(json!(open));
            }
            Command::SetPaused { paused } => self.paused = paused,
            Command::SetAutostart { on } => self.autostart = on,
            Command::AcceptOutsideChange {} => {
                self.outside = false;
                return Ok(role_ids(&self.roles));
            }
            Command::DismissPortWarning {} => self.port = false,
            Command::Retry {} => self.broken = false,
            Command::SetSessionRoles { id, roles } => {
                self.open()?;
                let session = self.sessions.iter_mut().find(|s| s["id"] == id);
                session.ok_or("That session has ended")?["extra"] = json!(roles);
            }
            Command::SetRoleAlso { id, also } => {
                self.open()?;
                self.role(&id)?["also"] = json!(also);
            }
            Command::SetCheckUpdates { on } => {
                self.open()?;
                self.update_asked.push(format!("set_check_updates {on}"));
                self.update["check_enabled"] = json!(on);
            }
            Command::CheckUpdate {} => self.update_asked.push("check_update".into()),
            Command::InstallUpdate {} => self.update_asked.push("install_update".into()),
            Command::DismissUpdate { version } => {
                self.update_asked.push(format!("dismiss_update {version}"));
                self.update["dismissed"] = json!(true);
            }
            Command::OpenReleaseNotes {} => {
                self.update_asked.push("open_release_notes".into());
            }
            Command::Pending {} | Command::ShowMain { .. } => {}
        }
        Ok(Value::Null)
    }
}

/* ---- driving the window ---- */

/// The mocked time goes on: timers fire, changes are handled and what they
/// need is made.
fn mock_elapsed_time(ms: u64) {
    let tick = i_slint_core::animations::CURRENT_ANIMATION_DRIVER.with(|driver| {
        let tick = driver.current_tick() + Duration::from_millis(ms);
        driver.update_animations(tick);
        tick
    });
    i_slint_core::timers::TimerList::maybe_activate_timers(tick);
    i_slint_core::properties::ChangeTracker::run_change_handlers();
}

struct Window {
    ui: Main,
    core: Rc<RefCell<Core>>,
    sent: Rc<RefCell<VecDeque<(Command, Then)>>>,
    ahead: Rc<Cell<Duration>>,
}

fn start(core: Core) -> Window {
    i_slint_backend_testing::init_no_event_loop();
    let ui = Main::new().unwrap();
    wire(&ui);
    let sent: Rc<RefCell<VecDeque<(Command, Then)>>> = Rc::default();
    let queue = sent.clone();
    let mut app = App::new(
        &ui,
        Box::new(move |c, then| queue.borrow_mut().push_back((c, then))),
    );
    let ahead: Rc<Cell<Duration>> = Rc::default();
    let (clock, began) = (ahead.clone(), Instant::now());
    app.now = Box::new(move || began + clock.get());
    // Both clocks move only with `delay`, however slow the computer is.
    let (clock, began) = (ahead.clone(), core.began);
    app.wall = Box::new(move || began + clock.get());
    APP.set(Some(app));
    ui.window().set_size(LogicalSize::new(980.0, 680.0));
    ui.show().unwrap();
    let window = Window {
        ui,
        core: Rc::new(RefCell::new(core)),
        sent,
        ahead,
    };
    window.emit();
    window
}

impl Window {
    /// Time passes, and everything on its way arrives.
    fn settle(&self) {
        let mut quiet = 0;
        let mut rounds = 0;
        while quiet < 3 {
            rounds += 1;
            assert!(rounds < 500, "the window never comes to rest");
            mock_elapsed_time(5);
            // Rows and boxes are only made when something looks at them.
            self.elements();
            let next = self.sent.borrow_mut().pop_front();
            match next {
                None => quiet += 1,
                Some((command, then)) => {
                    quiet = 0;
                    let may_change =
                        !matches!(command, Command::Overview {} | Command::Activity {});
                    let said = self.core.borrow_mut().run(command);
                    let changed = may_change && said.is_ok();
                    with(move |app, _| then(app, said));
                    if changed {
                        with(|app, _| app.refresh());
                    }
                }
            }
        }
    }

    /// The core says that something changed.
    fn emit(&self) {
        with(|app, _| app.refresh());
        self.settle();
    }

    fn change(&self, f: impl FnOnce(&mut Core)) {
        f(&mut self.core.borrow_mut());
        self.emit();
    }

    /// Longer than the delay before an allow button works.
    fn delay(&self) {
        self.ahead
            .set(self.ahead.get() + Duration::from_millis(1100));
        mock_elapsed_time(1100);
        self.settle();
    }

    fn elements(&self) -> Vec<ElementHandle> {
        ElementQuery::from_root(&self.ui)
            .match_predicate(|e| e.accessible_label().is_some() || e.accessible_value().is_some())
            .find_all()
    }

    /// Everything written on the window, fields' contents included.
    fn text(&self) -> String {
        let mut out = String::new();
        for e in self.elements() {
            for part in [e.accessible_label(), e.accessible_value()]
                .into_iter()
                .flatten()
            {
                out.push_str(&part);
                out.push('\n');
            }
        }
        out
    }

    fn all(&self, label: &str) -> Vec<ElementHandle> {
        use i_slint_backend_testing::AccessibleRole as Role;
        self.elements()
            .into_iter()
            .filter(|e| e.accessible_label().as_deref() == Some(label))
            .filter(|e| e.accessible_role() != Some(Role::Text))
            .collect()
    }

    fn find(&self, label: &str) -> ElementHandle {
        self.all(label)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("nothing called \"{label}\" in:\n{}", self.text()))
    }

    fn press(&self, label: &str) {
        self.find(label).invoke_accessible_default_action();
        self.settle();
    }

    /// A click where the element is, as with a pointer.
    fn click(&self, element: &ElementHandle) {
        element.mock_single_click(PointerEventButton::Left);
        mock_elapsed_time(500);
        self.settle();
    }

    fn field(&self, label: &str) -> ElementHandle {
        self.all(label)
            .into_iter()
            .find(|e| e.accessible_value().is_some() || e.accessible_read_only().is_some())
            .unwrap_or_else(|| panic!("no field \"{label}\" in:\n{}", self.text()))
    }

    fn type_into(&self, label: &str, value: &str) {
        self.field(label).set_accessible_value(value);
        self.settle();
    }

    fn value(&self, label: &str) -> String {
        self.field(label)
            .accessible_value()
            .unwrap_or_default()
            .into()
    }

    /// What the password fields hold.
    fn passwords(&self) -> Vec<String> {
        [
            "Password",
            "Type it again",
            "Current password",
            "New password",
            "Type the new password again",
            "Secret value",
        ]
        .iter()
        .flat_map(|label| self.all(label))
        .filter_map(|e| e.accessible_value())
        .map(Into::into)
        .collect()
    }

    /// Choose in a list of choices by keyboard: `steps` down, up if negative.
    fn choose(&self, label: &str, steps: i32) {
        self.click(&self.find(label));
        self.settle();
        for _ in 0..steps.abs() {
            self.key(if steps > 0 {
                Key::DownArrow
            } else {
                Key::UpArrow
            });
        }
        self.key(Key::Return);
    }

    fn key(&self, key: Key) {
        self.key_text(SharedString::from(key).as_str());
    }

    fn key_text(&self, text: &str) {
        let text = SharedString::from(text);
        self.ui
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.ui
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        self.settle();
    }

    fn focus(&self, name: &str) {
        self.ui.global::<Focus>().set_want(name.into());
        self.settle();
    }

    fn focused(&self) -> String {
        self.ui.global::<Focus>().get_has().into()
    }

    fn panel(&self) -> PanelKind {
        self.ui.global::<Ui>().get_panel()
    }

    fn enabled(&self, label: &str) -> bool {
        self.find(label).accessible_enabled().unwrap_or(true)
    }

    /// Whether both allow buttons wait, and the hint.
    fn held(&self) -> bool {
        !self.enabled("Allow once") && !self.enabled("Allow for 15 min")
    }

    fn answered(&self) -> usize {
        self.core.borrow().answered.len()
    }

    #[expect(clippy::unused_self, reason = "reads as a question to the window")]
    fn writes(&self) -> u64 {
        APP.with(|a| a.borrow().as_ref().unwrap().writes)
    }

    #[expect(clippy::unused_self, reason = "reads as a question to the window")]
    fn offset(&self, key: &str) -> f32 {
        APP.with(|a| a.borrow().as_ref().unwrap().offset(key).unwrap())
    }

    fn create_password(&self, first: &str, again: &str) {
        self.type_into("Password", first);
        self.type_into("Type it again", again);
        self.press("Create password");
    }

    fn unlock(&self, password: &str) {
        self.type_into("Password", password);
        self.press("Unlock");
    }

    fn token_on_screen(&self) -> bool {
        self.text().contains("ak_000000")
    }
}

/* ---- the checks ---- */

#[test]
fn create_password_refuses_short_different_and_easy_ones() {
    let w = start(Core::new("new"));
    w.create_password("short", "short");
    assert!(w.text().contains("at least 10 characters."));
    w.create_password(PASSWORD, &format!("{PASSWORD}x"));
    assert!(w.text().contains("not the same"));
    w.create_password("passwordpassword", "passwordpassword");
    assert!(w.text().contains("too easy to guess"));
    assert_eq!(w.passwords(), ["", ""]);
}

#[test]
fn create_password_opens_the_app_and_the_fields_leave() {
    let w = start(Core::new("new"));
    w.create_password(PASSWORD, PASSWORD);
    assert!(w.text().contains("No secrets yet"));
    assert_eq!(w.passwords(), [] as [String; 0]);
}

#[test]
fn a_secret_is_added() {
    let w = start(Core::new("empty"));
    w.press("Add secret");
    // "Something else", Anthropic, Cloudflare, DigitalOcean, GitHub.
    w.choose("Service", 4);
    assert_eq!(w.value("API address"), "https://api.github.com");
    w.type_into("Secret value", "ghp_test_value");
    w.press("Save");
    assert_eq!(
        w.core.borrow().secrets[0]["base_url"],
        "https://api.github.com"
    );
    assert!(w.text().contains("github"));
    assert_eq!(w.panel(), PanelKind::None);
    assert!(!w.text().contains("ghp_test_value"));
}

#[test]
fn a_panel_takes_the_focus_closes_with_escape_and_gives_it_back() {
    let w = start(Core::new("filled"));
    w.focus("secret:github");
    assert_eq!(w.focused(), "secret:github");
    w.key(Key::Return);
    assert_eq!(w.panel(), PanelKind::Secret);
    assert_ne!(w.focused(), "secret:github");
    w.type_into("Secret value", "typed");
    w.key(Key::Escape);
    assert_eq!(w.panel(), PanelKind::None);
    assert_eq!(w.focused(), "secret:github");
    assert_eq!(w.passwords(), [] as [String; 0]);
    w.press("github");
    assert_eq!(w.value("Secret value"), "");
}

#[test]
fn a_new_role_shows_its_token_once() {
    let w = start(Core::new("filled"));
    w.press("Roles");
    w.press("Add role");
    w.type_into("Project", "shop");
    w.type_into("Role", "ci");
    w.press("Builder");
    let save = w.all("Add role").pop().unwrap();
    save.invoke_accessible_default_action();
    w.settle();
    assert_eq!(w.panel(), PanelKind::Connect);
    let token = format!("Authorization: Bearer ak_{:048x}", 1);
    assert!(w.value("Instructions").contains(&token), "{}", w.text());
}

fn new_token(w: &Window) {
    w.press("Roles");
    w.press("shop/builder");
    w.press("Connect an agent");
    w.press("Make a new token");
}

#[test]
fn instructions_are_copied_and_the_token_is_dropped_with_the_panel() {
    let w = start(Core::new("filled"));
    new_token(&w);
    w.press("Copy");
    assert!(w.text().contains("Copied"));
    let clipboard = i_slint_core::context::with_global_context(
        || unreachable!(),
        |ctx| {
            ctx.platform()
                .clipboard_text(slint::platform::Clipboard::DefaultClipboard)
        },
    )
    .unwrap();
    let copied = clipboard.expect("no clipboard");
    assert_eq!(copied, w.value("Instructions"));
    // Codex is the second.
    w.choose("Agent", 1);
    assert!(w.value("Instructions").contains("mcp_servers.agentkeys"));
    assert!(w.text().contains(".gitignore"));
    w.press("Done");
    assert!(!w.token_on_screen(), "{}", w.text());
}

#[test]
fn access_and_the_terminal_switch_are_changed() {
    let w = start(Core::new("filled"));
    w.press("Roles");
    w.press("shop/builder");
    // "Ask me" to "Yes".
    w.choose("github: change", 1);
    w.press("Answer in the agent's terminal");
    assert_eq!(w.core.borrow().roles[0]["terminal"], false);
    w.press("Save access");
    assert_eq!(
        w.core.borrow().roles[0]["grants"]["github"],
        json!({"read": "allow", "write": "allow"})
    );
    let text = w.text();
    assert!(text.contains("change yes"), "{text}");
    assert!(text.contains("Off"));
}

#[test]
fn settings_stay_time_password_and_autostart() {
    let w = start(Core::new("filled"));
    w.press("Settings");
    // Tall enough for every section.
    w.ui.window().set_size(LogicalSize::new(980.0, 1400.0));
    w.settle();
    w.press("5 days");
    assert_eq!(w.core.borrow().unlock_minutes, 7200);
    let change = |current: &str, next: &str| {
        w.type_into("Current password", current);
        w.type_into("New password", next);
        w.type_into("Type the new password again", next);
        w.press("Change password");
    };
    change("wrong password here", "another long one");
    assert!(w.text().contains("Wrong password"));
    assert_eq!(w.passwords(), ["", "", ""]);
    change(PASSWORD, "aaaaaaaaaaaa");
    assert!(w.text().contains("too easy to guess"));
    change(PASSWORD, "another long one");
    assert!(w.text().contains("Password changed"));
    w.press("Start agentkeys when I log in");
    assert!(!w.core.borrow().autostart);
}

#[test]
fn locking_removes_the_lists_until_the_right_password() {
    let w = start(Core::new("filled"));
    w.press("Lock now");
    assert!(w.text().contains("agentkeys is locked"));
    let text = w.text();
    assert!(
        !text.contains("github") && !text.contains("builder"),
        "{text}"
    );
    w.unlock("not the password");
    assert!(w.text().contains("Wrong password"));
    assert_eq!(w.passwords(), [""]);
    w.unlock(PASSWORD);
    assert!(w.text().contains("Lock now"));
}

#[test]
fn locking_closes_an_open_panel() {
    let w = start(Core::new("filled"));
    w.press("github");
    w.type_into("Secret value", "typed");
    w.change(|c| c.vault = "locked");
    assert_eq!(w.panel(), PanelKind::None);
    assert!(!w.text().contains("typed"));
}

#[test]
fn a_role_question_is_answered_each_way_after_the_delay() {
    let w = start(Core::new("filled"));
    for (button, answer) in [
        ("This session only", Answer::Once),
        ("Always for shop/reader", Answer::Always),
    ] {
        w.change(|c| c.ask("role"));
        let text = w.text();
        for part in [
            "shop/reader (claude-code 3.1.0) asks for the role shop/builder.",
            "I have to deploy the fix.",
            "github: read yes, change ask me",
            "Always: every session with this role's token gets it.",
            "if you do not answer.",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(!w.enabled("This session only"));
        assert!(!w.enabled("Always for shop/reader"));
        let before = w.answered();
        w.press(button);
        assert_eq!(w.answered(), before, "the gate holds");
        w.delay();
        w.press(button);
        assert_eq!(w.core.borrow().answered.last().unwrap().1, answer);
    }
    w.change(|c| c.ask("role"));
    w.press("Deny");
    assert_eq!(w.core.borrow().answered.last(), Some(&(3, Answer::Deny)));
}

#[test]
fn a_role_that_gives_nothing_says_so() {
    let w = start(Core::new("filled"));
    w.change(|c| {
        c.ask("role");
        c.pending[0]["grants"] = json!({});
    });
    assert!(
        w.text()
            .contains("This role gives no access to any secret.")
    );
}

#[test]
fn each_role_says_who_is_connected() {
    let w = start(Core::new("filled"));
    w.press("Roles");
    assert_eq!(w.text().matches("No agent connected").count(), 3);
    w.change(|c| c.session(1, "shop/reader", "claude-code 3.1.0", &[]));
    assert!(w.text().contains("claude-code 3.1.0, used 2 min ago\n"));
    w.change(|c| c.sessions[0]["extra"] = json!(["shop/builder"]));
    assert!(
        w.text()
            .contains("claude-code 3.1.0, used 2 min ago, + builder")
    );
    w.change(|c| {
        c.session(2, "shop/reader", "codex", &[]);
        c.session(3, "shop/reader", "", &[]);
    });
    assert!(w.text().contains("3 agents connected"));
}

/// A role's panel in a window tall enough for all of it: what is scrolled out
/// of sight is not listed.
fn open_tall(w: &Window, role: &str) {
    w.ui.window().set_size(LogicalSize::new(980.0, 1400.0));
    w.settle();
    w.press(role);
}

#[test]
fn a_session_gets_a_role_and_loses_it_at_once() {
    let w = start(Core::new("filled"));
    w.change(|c| c.session(7, "shop/reader", "claude-code 3.1.0", &[]));
    w.press("Roles");
    open_tall(&w, "shop/reader");
    assert!(w.text().contains("used 2 min ago"));
    assert!(
        w.text()
            .contains("Ends when the agent disconnects or you lock agentkeys.")
    );
    let boxed = |w: &Window| {
        let label = "builder for claude-code 3.1.0";
        let found = w.elements().into_iter().find(|e| {
            e.accessible_label()
                .is_some_and(|l| l.starts_with(label) && e.accessible_checked().is_some())
        });
        found.unwrap_or_else(|| panic!("no box in:\n{}", w.text()))
    };
    for (checked, extra) in [(true, json!(["shop/builder"])), (false, json!([]))] {
        boxed(&w).invoke_accessible_default_action();
        w.settle();
        assert_eq!(w.core.borrow().sessions[0]["extra"], extra);
        assert_eq!(boxed(&w).accessible_checked(), Some(checked));
        assert!(w.text().contains("Saved."));
    }
    // A refused change goes back.
    w.core.borrow_mut().sessions[0]["id"] = json!(8);
    boxed(&w).invoke_accessible_default_action();
    w.settle();
    assert!(w.text().contains("That session has ended"), "{}", w.text());
}

#[test]
fn also_roles_are_saved_and_every_session_has_them() {
    let w = start(Core::new("filled"));
    w.change(|c| c.session(7, "shop/reader", "codex", &[]));
    w.press("Roles");
    open_tall(&w, "shop/reader");
    w.press("Also gets builder");
    assert_eq!(w.core.borrow().roles[1]["also"], json!(["builder"]));
    assert_eq!(w.find("Also gets builder").accessible_checked(), Some(true));
    let of_session = w.elements().into_iter().find(|e| {
        e.accessible_label()
            .is_some_and(|l| l.starts_with("builder for codex"))
            && e.accessible_checked().is_some()
    });
    let of_session = of_session.expect("the session's box");
    assert_eq!(of_session.accessible_checked(), Some(true));
    assert_eq!(of_session.accessible_enabled(), Some(false));
    w.press("Also gets builder");
    assert_eq!(w.core.borrow().roles[1]["also"], json!([]));
    w.press("Close");
    open_tall(&w, "blog/writer");
    assert!(w.text().contains("There is no other role in this project."));
    assert!(w.text().contains("No agent connected."));
}

#[test]
fn new_sessions_leave_the_chosen_grants_alone() {
    let w = start(Core::new("filled"));
    w.press("Roles");
    open_tall(&w, "shop/reader");
    w.choose("github: change", 2);
    w.change(|c| c.session(7, "shop/reader", "codex", &[]));
    assert!(w.text().contains("codex"));
    w.press("Also gets builder");
    w.press("Save access");
    assert_eq!(
        w.core.borrow().roles[1]["grants"]["github"],
        json!({"read": "allow", "write": "allow"})
    );
}

#[test]
fn what_an_agent_calls_itself_stays_plain_in_the_role_screens() {
    let w = start(Core::new("filled"));
    let hostile = "evil\u{202e}\n**x**";
    w.change(|c| {
        c.session(7, "shop/reader", hostile, &[]);
        c.ask("role");
        c.pending[0]["client"] = json!(hostile);
        c.pending[0]["reason"] = json!("<b>y</b>\u{200b}");
    });
    let shown = "evil[U+202E] **x**";
    assert!(w.text().contains(shown), "{}", w.text());
    assert!(w.text().contains("<b>y</b>[U+200B]"));
    w.press("Roles");
    assert!(w.text().contains(&format!("{shown}, used")));
    open_tall(&w, "shop/reader");
    assert!(w.text().contains(&format!("builder for {shown}")));
    assert!(!w.text().contains('\u{202e}'));
}

#[test]
fn a_click_before_the_delay_does_nothing() {
    let w = start(Core::new("filled"));
    w.change(|c| c.ask("tiny"));
    let once = w.find("Allow once");
    w.click(&once);
    assert_eq!(w.answered(), 0);
    w.delay();
    let once = w.find("Allow once");
    w.click(&once);
    assert_eq!(w.core.borrow().answered, [(1, Answer::Once)]);
}

#[test]
fn another_question_makes_every_answer_wait_again() {
    let w = start(Core::new("filled"));
    w.change(|c| c.ask("tiny"));
    w.delay();
    assert!(w.enabled("Allow once"));
    w.change(|c| c.ask("tiny"));
    for button in w.all("Allow once") {
        assert_eq!(button.accessible_enabled(), Some(false));
    }
    w.press("Deny");
    w.press("Deny");
    assert_eq!(
        w.core.borrow().answered,
        [(1, Answer::Deny), (2, Answer::Deny)]
    );
}

#[test]
fn deleting_a_role_and_a_secret_asks_once_more() {
    let w = start(Core::new("filled"));
    w.press("Roles");
    w.press("shop/builder");
    w.press("Delete role");
    assert_eq!(w.core.borrow().roles.len(), 3);
    w.press("Delete it now");
    assert_eq!(w.core.borrow().roles.len(), 2);
    assert_eq!(w.focused(), "cmd:add");
    w.press("Secrets");
    w.press("github");
    w.press("Delete secret");
    w.press("Delete it now");
    assert_eq!(w.core.borrow().secrets.len(), 2);
}

#[test]
fn reset_takes_two_steps() {
    let w = start(Core::new("locked"));
    w.press("Forgot password?");
    w.press("Continue");
    assert!(!w.enabled("Delete and reset"));
    w.press("Delete and reset");
    assert_eq!(w.core.borrow().vault, "locked");
    w.press("I understand that all stored key values\nare deleted");
    w.press("Delete and reset");
    assert!(w.text().contains("Create your password"));
}

#[test]
fn a_secret_without_a_value_says_so_in_the_list() {
    let w = start(Core::new("filled"));
    assert!(w.text().contains("Enter value again"));
}

/// A request for access: `more` over one for reading.
fn wants(w: &Window, service: &str, more: &Value) -> u64 {
    // Tall enough for the whole form.
    w.ui.window().set_size(LogicalSize::new(980.0, 1400.0));
    let mut q = json!({"kind": "access", "service": service, "reason": "r", "url": null,
        "needs": "read"});
    for (k, v) in more.as_object().unwrap() {
        q[k] = v.clone();
    }
    w.change(|c| {
        c.ask("access");
        let asked = c.pending.last_mut().unwrap();
        for (k, v) in q.as_object().unwrap() {
            asked[k] = v.clone();
        }
    });
    w.core.borrow().pending.last().unwrap()["id"]
        .as_u64()
        .unwrap()
}

fn open_for(w: &Window, id: u64) {
    with(move |app, _| app.open_for(Some(id)));
    w.emit();
}

/// Where typing goes: the field that has the value `x` after an `x`.
fn typed_into(w: &Window, field: &str) -> bool {
    w.key_text("x");
    w.value(field).contains('x')
}

#[test]
fn the_form_of_a_known_service_needs_only_the_value() {
    let w = start(Core::new("filled"));
    let id = wants(
        &w,
        "Stripe (test)",
        &json!({"name": "payments", "auth": "query"}),
    );
    open_for(&w, id);
    assert_eq!(w.panel(), PanelKind::Secret);
    assert_eq!(w.value("Name"), "stripe");
    assert_eq!(w.value("Project"), "shop");
    assert_eq!(w.value("API address"), "https://api.stripe.com");
    assert_eq!(w.value("What it is for"), "");
    let text = w.text();
    assert!(text.contains("Access for shop/builder"), "{text}");
    assert!(text.contains("The role of claude-code 3.1.0."), "{text}");
    assert!(!text.contains("Use this address"));
    assert!(typed_into(&w, "Secret value"));
    w.press("Save");
    assert_eq!(w.panel(), PanelKind::None);
    let core = w.core.borrow();
    let secret = core.secrets.last().unwrap();
    // Our own list says how it is sent, not the agent.
    assert_eq!(secret["send"], json!({"type": "bearer"}));
    assert_eq!(secret["form"], true);
    assert_eq!(secret["project"], "shop");
    assert_eq!(
        core.roles[0]["grants"]["stripe"],
        json!({"read": "ask", "write": "off"})
    );
    assert_eq!(core.pending, [] as [Value; 0]);
    drop(core);
    assert!(!w.text().contains("asks for access"));
}

#[test]
fn an_unknown_service_takes_what_the_agent_says_but_not_the_address() {
    let w = start(Core::new("filled"));
    let url = "https://api.acme.example/v1";
    let id = wants(
        &w,
        "Acme",
        &json!({"url": url, "name": "github", "needs": "change", "auth": "header",
            "auth_name": "x-acme-key"}),
    );
    w.press("Add a secret");
    assert_eq!(w.value("Name"), "github-2");
    assert_eq!(w.value("API address"), "");
    assert_eq!(w.value("Header name"), "x-acme-key");
    assert!(!w.text().contains("not the address agentkeys knows"));
    assert!(!typed_into(&w, "Secret value"));
    w.press("Use this address");
    assert_eq!(w.value("API address"), url);
    w.type_into("Secret value", "k");
    w.press("Save");
    let core = w.core.borrow();
    assert_eq!(
        core.secrets.last().unwrap()["send"],
        json!({"type": "header", "name": "x-acme-key", "prefix": null})
    );
    assert_eq!(
        core.roles[0]["grants"]["github-2"],
        json!({"read": "ask", "write": "ask"})
    );
    assert!(core.pending.iter().all(|q| q["id"] != id));
}

#[test]
fn another_host_than_the_known_one_is_said_and_not_offered() {
    let w = start(Core::new("filled"));
    let id = wants(
        &w,
        "Vercel",
        &json!({"url": "https://api.vercel.example.net"}),
    );
    open_for(&w, id);
    assert_eq!(w.value("API address"), "https://api.vercel.com");
    let text = w.text();
    // Shown to be checked.
    assert!(text.contains("https://api.vercel.example.net"), "{text}");
    assert!(text.contains("This is not the address agentkeys knows for Vercel."));
    assert!(w.all("Use this address").is_empty());
    // Also when the person looks for another service.
    w.choose("Service", -16);
    assert!(w.all("Use this address").is_empty());
}

#[test]
fn a_secret_for_a_request_must_give_access() {
    let w = start(Core::new("filled"));
    let id = wants(&w, "Stripe", &json!({}));
    open_for(&w, id);
    w.type_into("Secret value", "k");
    w.choose("Access: read", -1);
    w.press("Save");
    assert!(w.text().contains("Let the role read or change with it"));
    assert_eq!(w.panel(), PanelKind::Secret);
    assert_eq!(w.core.borrow().secrets.len(), 3);
    w.choose("Access: change", 2);
    w.press("Save");
    assert_eq!(
        w.core.borrow().roles[0]["grants"]["stripe"],
        json!({"read": "off", "write": "allow"})
    );
}

#[test]
fn a_form_asked_for_while_locked_opens_after_unlocking() {
    let w = start(Core::new("locked"));
    let id = wants(&w, "Stripe", &json!({}));
    open_for(&w, id);
    assert_eq!(w.panel(), PanelKind::None);
    w.unlock(PASSWORD);
    assert_eq!(w.panel(), PanelKind::Secret);
    assert_eq!(w.value("Name"), "stripe");
}

#[test]
fn an_open_panel_is_not_touched_and_done_is_no_refusal() {
    let w = start(Core::new("filled"));
    w.press("github");
    w.type_into("Secret value", "typed");
    let id = wants(&w, "Stripe", &json!({}));
    open_for(&w, id);
    assert_eq!(w.value("Name"), "github");
    assert_eq!(w.value("Secret value"), "typed");
    // Nor is it opened later.
    w.press("Close");
    w.emit();
    assert_eq!(w.panel(), PanelKind::None);
    w.press("Done");
    assert_eq!(w.core.borrow().answered, [(id, Answer::Once)]);
    // The button of the header opens a form that answers nothing.
    w.press("Add secret");
    assert!(!w.text().contains("Access for"));
}

#[test]
fn a_long_question_must_be_scrolled_to_the_end_also_after_a_resize() {
    let w = start(Core::new("filled"));
    w.change(|c| c.ask("cut"));
    w.delay();
    assert!(w.held());
    assert!(w.text().contains("Scroll to the end to allow."));
    w.focus("scroll:q1");
    w.key(Key::End);
    assert!(!w.held(), "{}", w.text());
    w.ui.window().set_size(LogicalSize::new(800.0, 520.0));
    w.settle();
    w.delay();
    assert!(w.held());
}

#[test]
fn a_short_question_needs_no_scrolling() {
    let w = start(Core::new("filled"));
    w.change(|c| c.ask("tiny"));
    w.delay();
    assert!(!w.held(), "{}", w.text());
    assert!(!w.text().contains("More below"));
}

fn covers(kind: &str, line: &str) {
    let w = start(Core::new("filled"));
    w.change(|c| c.ask(kind));
    w.find("Allow for 15 min");
    assert!(w.text().contains(line), "{}", w.text());
}

#[test]
fn the_window_button_says_what_it_covers_reading() {
    covers(
        "read",
        "15 min covers reading with github, in this agent session only.",
    );
}

#[test]
fn the_window_button_says_what_it_covers_changing() {
    covers(
        "call",
        "15 min covers changing with github, in this agent session only.",
    );
}

#[test]
fn activity_says_where_an_answer_came_from() {
    let w = start(Core::new("filled"));
    w.press("Activity");
    let text = w.text();
    for line in [
        "You allowed it in the terminal",
        "You allowed it in the app",
        "You denied it in the terminal",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

const EVERY_ROLE: [&str; 3] = [
    "Connect shop/builder",
    "Connect shop/reader",
    "Connect blog/writer",
];

#[test]
fn after_a_reset_every_role_is_listed_to_connect_again() {
    let w = start(Core::new("locked"));
    w.press("Forgot password?");
    assert!(w.text().contains("their old tokens stop working"));
    w.press("Continue");
    w.press("I understand that all stored key values\nare deleted");
    w.press("Delete and reset");
    w.create_password(PASSWORD, PASSWORD);
    for role in EVERY_ROLE {
        w.find(role);
    }
}

#[test]
fn accepting_an_outside_change_lists_the_roles_to_connect_again() {
    let mut core = Core::new("filled");
    core.outside = true;
    let w = start(core);
    assert!(w.text().contains("every agent must be connected again"));
    w.press("I made this change, accept it");
    for role in EVERY_ROLE {
        w.find(role);
    }
    w.press("Connect shop/builder");
    assert!(w.value("Instructions").contains("Bearer ak_"));
    w.press("Done");
    assert_eq!(w.focused(), "connect:shop/builder");
    assert!(w.text().contains("shop/builder (new token made)"));
    // A second token would stop the first: it asks before that.
    w.press("Connect shop/builder");
    assert_eq!(w.panel(), PanelKind::Token);
    assert!(w.all("Instructions").is_empty());
    assert!(w.text().contains("old token stops working"));
    w.press("Cancel");
    w.press("Close this list");
    assert!(w.all("Connect shop/builder").is_empty());
}

#[test]
fn a_port_warning_leads_to_new_tokens_and_can_be_dismissed() {
    let mut core = Core::new("filled");
    core.port = true;
    let w = start(core);
    let said = "Another program used agentkeys' address. If you did not expect this, make new tokens for your roles.";
    assert!(w.text().contains(said));
    w.press("Make new tokens");
    assert_eq!(w.ui.global::<Ui>().get_tab(), Tab::Roles);
    assert!(w.text().contains(said));
    w.press("Dismiss");
    assert!(!w.core.borrow().port);
    assert!(!w.text().contains("Another program"));
}

#[test]
fn the_countdown_goes_on() {
    let mut core = Core::new("filled");
    core.ask("call");
    let w = start(core);
    assert!(w.text().contains("Denied in 120 s"));
    w.delay();
    assert!(w.text().contains("Denied in 119 s"));
}

#[test]
fn nothing_is_drawn_again_when_nothing_changed() {
    let mut core = Core::new("filled");
    core.port = true;
    core.ask("cut");
    core.ask("access");
    let w = start(core);
    w.delay();
    for tab in ["Secrets", "Roles", "Activity", "Settings"] {
        w.press(tab);
        w.delay();
        let before = w.writes();
        for _ in 0..3 {
            w.emit();
        }
        assert_eq!(w.writes(), before, "{tab}");
    }
}

#[test]
fn nothing_is_drawn_again_on_the_lock_screen() {
    let mut core = Core::new("locked");
    core.ask("unlock");
    let w = start(core);
    assert!(w.text().contains("An agent is waiting for you to unlock."));
    w.type_into("Password", "half typed");
    let before = w.writes();
    for _ in 0..3 {
        w.emit();
    }
    assert_eq!(w.writes(), before);
    assert_eq!(w.value("Password"), "half typed");
}

#[test]
fn new_data_keeps_the_panel_scroll_search_and_focus() {
    let mut core = Core::new("filled");
    for i in 0..30 {
        let mut s = core.secrets[0].clone();
        s["name"] = json!(format!("more-{i:02}"));
        core.secrets.push(s);
    }
    let w = start(core);
    w.type_into("Search secrets", "more");
    let add = |name: &str| {
        w.change(|c| {
            let mut s = c.secrets[0].clone();
            s["name"] = json!(name);
            c.secrets.push(s);
        });
    };
    // Scroll the list and take a row.
    w.ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 400.0),
        delta_x: 0.0,
        delta_y: -400.0,
    });
    mock_elapsed_time(1000);
    w.settle();
    let row = |name: &str| w.find(name).absolute_position().y;
    let name = "more-12";
    w.focus("secret:more-12");
    let at = row(name);
    add("more-99");
    assert_eq!(row(name), at);
    assert_eq!(w.value("Search secrets"), "more");
    assert_eq!(w.focused(), "secret:more-12");
    w.key(Key::Return);
    w.type_into("What it is for", "half typed");
    add("more-98");
    assert_eq!(w.panel(), PanelKind::Secret);
    assert_eq!(w.value("What it is for"), "half typed");
    w.key(Key::Escape);
    assert_eq!(row(name), at);
    assert_eq!(w.focused(), "secret:more-12");
    // Data changes on the activity page are not part of the overview.
    w.press("Activity");
    w.change(|c| {
        c.events.insert(0, json!({"created_at": later(0), "session": "new/event", "preset": "github", "summary": "GET x", "decision": "auto"}));
    });
    assert!(w.text().contains("new/event"));
}

#[test]
fn another_question_keeps_the_scroll_position_and_focus_of_the_first() {
    let mut core = Core::new("filled");
    core.ask("cut");
    let w = start(core);
    w.focus("scroll:q1");
    w.key(Key::DownArrow);
    assert_eq!(w.offset("q1"), 40.0);
    w.change(|c| c.ask("access"));
    w.change(|c| c.paused = true);
    assert_eq!(w.offset("q1"), 40.0);
    assert_eq!(w.focused(), "scroll:q1");
    w.key(Key::DownArrow);
    assert_eq!(w.offset("q1"), 80.0);
}

#[test]
fn headers_and_form_data_are_set_by_a_preset_and_kept_by_an_edit() {
    let w = start(Core::new("filled"));
    w.press("Add secret");
    // Anthropic is the first known service.
    w.choose("Service", 1);
    w.type_into("Secret value", "sk-test");
    w.press("Save");
    let saved = |name: &str| {
        let core = w.core.borrow();
        core.secrets
            .iter()
            .find(|s| s["name"] == name)
            .cloned()
            .unwrap()
    };
    let headers = json!({"anthropic-version": "2026-10-21"});
    assert_eq!(saved("anthropic")["headers"], headers);
    assert_eq!(saved("anthropic")["form"], false);
    w.change(|c| {
        let s = c
            .secrets
            .iter_mut()
            .find(|s| s["name"] == "anthropic")
            .unwrap();
        s["form"] = json!(true);
    });
    w.press("anthropic");
    w.press("Save");
    assert_eq!(w.panel(), PanelKind::None);
    assert_eq!(saved("anthropic")["headers"], headers);
    assert_eq!(saved("anthropic")["form"], true);
}

#[test]
fn a_header_without_a_colon_is_refused() {
    let w = start(Core::new("filled"));
    w.ui.window().set_size(LogicalSize::new(980.0, 1400.0));
    w.press("github");
    w.press("Advanced");
    // Typed, as a person does.
    w.click(&w.field("Extra headers"));
    for c in "nonsense".chars() {
        let text = SharedString::from(c);
        w.ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        w.ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    }
    w.settle();
    w.press("Save");
    assert!(
        w.text().contains("Write each header as Name: value"),
        "{}",
        w.text()
    );
    assert_eq!(w.panel(), PanelKind::Secret);
}

#[test]
fn an_agent_that_reads_the_token_from_a_file_gets_the_line_for_it() {
    let w = start(Core::new("filled"));
    w.ui.window().set_size(LogicalSize::new(980.0, 1400.0));
    new_token(&w);
    assert!(w.all("Token line").is_empty());
    // Continue is the fifth.
    w.choose("Agent", 4);
    assert!(!w.value("Instructions").contains("ak_000000"));
    assert!(w.value("Token line").starts_with("AGENTKEYS_TOKEN=ak_"));
    assert!(w.text().contains(".continue/.env"));
    w.press("Done");
    assert!(!w.token_on_screen(), "{}", w.text());
}

/* ---- more than the 28 ---- */

#[test]
fn text_from_an_agent_stays_plain_and_shows_what_is_hidden() {
    let w = start(Core::new("filled"));
    w.ui.window().set_size(LogicalSize::new(980.0, 1400.0));
    w.change(|c| c.ask("hostile"));
    let text = w.text();
    assert!(text.contains("**bold** <b>x</b> [U+001B][31m"), "{text}");
    assert!(text.contains("evil[U+202E][U+200B]"), "{text}");
    assert!(text.contains("git**hub** Allowed"), "{text}");
    assert!(!text.contains('\u{202e}'));
}

#[test]
fn a_long_list_draws_only_the_rows_on_screen() {
    let mut core = Core::new("filled");
    for i in 0..500 {
        let mut s = core.secrets[0].clone();
        s["name"] = json!(format!("more-{i:03}"));
        core.secrets.push(s);
    }
    let w = start(core);
    let drawn = w.text().matches("more-").count();
    assert!((1..60).contains(&drawn), "{drawn} rows");
}

#[test]
fn arrow_keys_move_between_rows() {
    let w = start(Core::new("filled"));
    w.focus("secret:cloudflare");
    w.key(Key::DownArrow);
    assert_eq!(w.focused(), "secret:github");
    w.key(Key::UpArrow);
    assert_eq!(w.focused(), "secret:cloudflare");
}

#[test]
fn a_problem_offers_to_try_again() {
    let mut core = Core::new("filled");
    core.broken = true;
    let w = start(core);
    assert!(w.text().contains("agentkeys cannot start"));
    w.press("Try again");
    assert!(w.text().contains("Lock now"));
}

#[test]
fn nothing_is_cut_off_at_the_smallest_size() {
    let w = start(Core::new("filled"));
    for wide in [720.0, 880.0, 980.0] {
        w.ui.window().set_size(LogicalSize::new(wide, 480.0));
        w.settle();
        for name in ["Add secret", "Lock now", "Search secrets"] {
            let e = w.find(name);
            let right = e.absolute_position().x + e.size().width;
            assert!(right <= wide, "{name} ends at {right} of {wide}");
        }
    }
}

#[test]
fn a_choice_behind_a_panel_is_off_and_does_nothing() {
    let w = start(Core::new("filled"));
    w.press("Settings");
    w.ui.window().set_size(LogicalSize::new(980.0, 1400.0));
    w.settle();
    assert!(w.enabled("5 days"));
    w.ui.global::<Ui>().set_panel(PanelKind::Token);
    w.settle();
    assert_eq!(w.find("5 days").accessible_enabled(), Some(false));
    w.press("5 days");
    assert_eq!(w.core.borrow().unlock_minutes, 1440);
}

#[test]
fn the_question_box_has_a_name_for_a_screen_reader() {
    let w = start(Core::new("filled"));
    w.change(|c| c.ask("tiny"));
    w.find("Question from shop/builder (claude-code 3.1.0)");
}

fn newer_release(can_install: bool) -> Core {
    let mut core = Core::new("filled");
    core.update = json!({
        "check_enabled": true, "status": "available", "latest": "9.0.0",
        "notes_url": "https://github.com/RitoGamingPLZ/agentkeys/releases/tag/app-v9.0.0",
        "can_install": can_install,
        "hint": (!can_install).then_some("Run: scoop update agentkeys"),
        "error": null, "dismissed": false,
    });
    core
}

#[test]
fn a_newer_release_is_said_and_can_be_dismissed() {
    let w = start(newer_release(true));
    let said = "agentkeys 9.0.0 is available.";
    assert!(w.text().contains(said));
    w.press("Release notes");
    w.press("Update now");
    w.press("Dismiss");
    assert_eq!(
        w.core.borrow().update_asked,
        [
            "open_release_notes",
            "install_update",
            "dismiss_update 9.0.0"
        ]
    );
    assert!(!w.text().contains(said));
    assert!(w.all("Update now").is_empty());
}

#[test]
fn a_download_is_said_and_cannot_be_dismissed_and_a_failure_is_said() {
    let w = start(newer_release(true));
    w.change(|c| {
        c.update["status"] = json!("downloading");
        c.update["dismissed"] = json!(true);
    });
    assert!(w.text().contains("Downloading agentkeys 9.0.0..."));
    assert!(!w.enabled("Update now"));
    assert!(!w.enabled("Dismiss"));
    w.change(|c| {
        c.update["status"] = json!("error");
        c.update["error"] = json!("the download does not match its checksum");
        c.update["dismissed"] = json!(false);
    });
    assert!(
        w.text()
            .contains("Could not update: the download does not match")
    );
    assert!(w.enabled("Update now"));
}

#[test]
fn the_banner_of_a_managed_copy_says_how_to_update_it() {
    let w = start(newer_release(false));
    assert!(
        w.text()
            .contains("agentkeys 9.0.0 is available. Run: scoop update agentkeys")
    );
    w.change(|c| c.update["hint"] = json!("Run: brew upgrade --cask agentkeys"));
    assert!(
        w.text()
            .contains("agentkeys 9.0.0 is available. Run: brew upgrade --cask agentkeys")
    );
    assert!(w.all("Update now").is_empty());
}

#[test]
fn settings_check_for_updates_and_name_the_package_manager() {
    let w = start(newer_release(false));
    w.press("Dismiss");
    w.press("Settings");
    w.ui.window().set_size(LogicalSize::new(980.0, 1800.0));
    w.settle();
    assert!(w.text().contains("Run: scoop update agentkeys"));
    assert!(w.all("Update now").is_empty());
    w.press("Release notes");
    w.press("Check now");
    w.press("Check for updates automatically");
    w.press("Check for updates automatically");
    assert_eq!(
        w.core.borrow().update_asked[1..],
        [
            "open_release_notes",
            "check_update",
            "set_check_updates false",
            "set_check_updates true"
        ]
    );
    w.change(|c| c.update["can_install"] = json!(true));
    w.press("Update now");
    assert_eq!(
        w.core.borrow().update_asked.last().map(String::as_str),
        Some("install_update")
    );
}

#[test]
fn a_core_that_says_nothing_of_updates_shows_no_banner() {
    let w = start(Core::new("filled"));
    assert!(w.all("Release notes").is_empty());
    w.press("Settings");
    w.ui.window().set_size(LogicalSize::new(980.0, 1800.0));
    w.settle();
    assert!(w.text().contains("Not checked since agentkeys started."));
    assert!(w.all("Update now").is_empty());
}
