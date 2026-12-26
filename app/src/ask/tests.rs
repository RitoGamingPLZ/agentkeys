//! The question window, driven through its screen against a made-up core.
//! No display is needed. Names come from the elements' accessible labels, as a
//! screen reader would find them.

use crate::{APP, App, Ask, AskKind, Then, wire, with};
use agentkeys_channel::{Answer, Command, Event, Window};
use chrono::{Duration as Time, Utc};
use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery};
use serde_json::{Value, json};
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, LogicalSize, SharedString};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

const PASSWORD: &str = "correct horse battery";
const ADDRESS: &str = "Address the agent gave";

/* ---- the made-up core ---- */

#[derive(Default)]
struct Core {
    pending: Vec<Value>,
    answered: Vec<(u64, Answer)>,
    passwords: Vec<String>,
    shown_main: u32,
    /// The access request each `show_main` named.
    shown_for: Vec<Option<u64>>,
}

impl Core {
    fn run(&mut self, command: Command) -> Result<Value, String> {
        match command {
            Command::Pending {} => return Ok(json!(self.pending)),
            Command::Answer { id, answer } => {
                self.answered.push((id, answer));
                self.pending.retain(|q| q["id"] != id);
                return Ok(json!(true));
            }
            Command::Unlock { password } => {
                self.passwords.push(password.to_string());
                if *password != PASSWORD {
                    return Err("Wrong password".into());
                }
                self.pending.retain(|q| q["kind"] != "unlock");
            }
            Command::ShowMain { question } => {
                self.shown_main += 1;
                self.shown_for.push(question);
            }
            other => panic!("the question window sent {}", other.name()),
        }
        Ok(Value::Null)
    }
}

fn question(id: u64, more: &Value) -> Value {
    let mut q = json!({
        "id": id, "role": "shop/builder", "client": "claude-code",
        "session": 1, "asked_at": Utc::now().to_rfc3339(),
    });
    for (k, v) in more.as_object().unwrap() {
        q[k] = v.clone();
    }
    q
}

fn call(id: u64, data: &str) -> Value {
    question(
        id,
        &json!({
            "kind": "call", "secret": "github",
            "summary": "POST https://api.github.com/repos/me/shop/issues",
            "data": data, "data_cut": false,
            "window_seconds": 900, "window_scope": "change",
            "expires_at": (Utc::now() + Time::seconds(120)).to_rfc3339(),
            "in_terminal": false,
        }),
    )
}

fn long_call(id: u64) -> Value {
    call(id, &"one line of the data\n".repeat(100))
}

fn access(id: u64) -> Value {
    question(
        id,
        &json!({
            "kind": "access", "service": "Vercel",
            "reason": "I need to read the build logs.",
            "url": "https://api.vercel.example.net/**x**",
            "name": "vercel", "needs": "read", "auth": "bearer", "auth_name": null,
        }),
    )
}

fn role(id: u64, reason: &str) -> Value {
    question(
        id,
        &json!({
            "kind": "role", "role": "shop/reader", "wanted": "shop/builder",
            "reason": reason,
            "grants": {"github": {"read": "allow", "write": "ask"}},
            "expires_at": (Utc::now() + Time::seconds(120)).to_rfc3339(),
        }),
    )
}

fn unlock(id: u64) -> Value {
    question(
        id,
        &json!({"kind": "unlock", "expires_at": (Utc::now() + Time::seconds(120)).to_rfc3339()}),
    )
}

/* ---- driving the window ---- */

/// The mocked time goes on: timers fire and changes are handled.
fn mock_elapsed_time(ms: u64) {
    let tick = i_slint_core::animations::CURRENT_ANIMATION_DRIVER.with(|driver| {
        let tick = driver.current_tick() + Duration::from_millis(ms);
        driver.update_animations(tick);
        tick
    });
    i_slint_core::timers::TimerList::maybe_activate_timers(tick);
    i_slint_core::properties::ChangeTracker::run_change_handlers();
}

struct Screen {
    ui: Ask,
    core: Rc<RefCell<Core>>,
    sent: Rc<RefCell<VecDeque<(Command, Then)>>>,
    ahead: Rc<Cell<Duration>>,
}

fn start(pending: Vec<Value>) -> Screen {
    i_slint_backend_testing::init_no_event_loop();
    let ui = Ask::new().unwrap();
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
    APP.set(Some(app));
    ui.window().set_size(LogicalSize::new(460.0, 560.0));
    let screen = Screen {
        ui,
        core: Rc::new(RefCell::new(Core {
            pending,
            ..Core::default()
        })),
        sent,
        ahead,
    };
    with(|app, ui| {
        app.event(
            &ui,
            Event::Open {
                window: Window::Ask,
                focus: false,
                question: None,
            },
        );
    });
    screen.settle();
    screen
}

impl Screen {
    /// Time passes, and everything on its way arrives.
    fn settle(&self) {
        let mut quiet = 0;
        let mut rounds = 0;
        while quiet < 3 {
            rounds += 1;
            assert!(rounds < 500, "the window never comes to rest");
            mock_elapsed_time(5);
            // Boxes are only made when something looks at them.
            self.elements();
            let next = self.sent.borrow_mut().pop_front();
            match next {
                None => quiet += 1,
                Some((command, then)) => {
                    quiet = 0;
                    let said = self.core.borrow_mut().run(command);
                    with(move |app, ui| then(app, ui, said));
                }
            }
        }
    }

    /// The core has another list of questions.
    fn change(&self, pending: Vec<Value>) {
        self.core.borrow_mut().pending = pending;
        with(|app, ui| app.event(&ui, Event::Changed));
        self.settle();
    }

    /// Another list and the event that tells of it. Unlike `change`, nothing
    /// is drawn or looked at on the way.
    fn deliver(&self, pending: Vec<Value>, event: Event) {
        self.core.borrow_mut().pending = pending;
        with(move |app, ui| app.event(&ui, event));
        loop {
            let next = self.sent.borrow_mut().pop_front();
            let Some((command, then)) = next else { break };
            let said = self.core.borrow_mut().run(command);
            with(move |app, ui| then(app, ui, said));
        }
    }

    /// Longer than the delay before an allow button works.
    fn delay(&self) {
        self.ahead
            .set(self.ahead.get() + Duration::from_millis(1100));
        mock_elapsed_time(1100);
        self.settle();
    }

    fn key(&self, key: Key) {
        let text = SharedString::from(key);
        self.ui
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.ui
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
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

    /// The control called `label`, not a text that says the same.
    fn find(&self, label: &str) -> ElementHandle {
        self.elements()
            .into_iter()
            .find(|e| {
                e.accessible_label().as_deref() == Some(label)
                    && e.accessible_role() != Some(AccessibleRole::Text)
            })
            .unwrap_or_else(|| panic!("nothing called \"{label}\" in:\n{}", self.text()))
    }

    /// Press, before the core has heard anything.
    fn invoke(&self, label: &str) {
        self.find(label).invoke_accessible_default_action();
    }

    fn press(&self, label: &str) {
        self.invoke(label);
        self.settle();
    }

    fn value(&self, label: &str) -> String {
        self.find(label)
            .accessible_value()
            .unwrap_or_default()
            .into()
    }

    fn type_password(&self, value: &str) {
        self.find("Password").set_accessible_value(value);
        self.settle();
        assert_eq!(self.value("Password"), value);
    }

    fn enabled(&self, label: &str) -> bool {
        self.find(label).accessible_enabled().unwrap_or(true)
    }

    /// Whether both allow buttons wait.
    fn held(&self) -> bool {
        !self.enabled("Allow once") && !self.enabled("Allow for 15 min")
    }
}

/* ---- the checks ---- */

#[test]
fn a_half_typed_password_is_gone_when_the_next_prompt_comes_before_a_draw() {
    let w = start(vec![unlock(1)]);
    w.type_password("half typed");

    // Nothing may look at the elements in between: the field's box would be
    // dropped and made anew.
    w.deliver(Vec::new(), Event::Changed);
    assert!(!w.ui.window().is_visible());
    w.deliver(
        vec![unlock(2)],
        Event::Open {
            window: Window::Ask,
            focus: false,
            question: None,
        },
    );
    assert!(w.ui.window().is_visible());

    assert_eq!(w.value("Password"), "");
}

#[test]
fn the_end_of_a_question_of_the_same_size_has_to_be_seen_again() {
    let w = start(vec![long_call(1)]);
    w.key(Key::End);
    w.delay();
    assert!(!w.held());

    // The same `in_terminal`, so the reading area keeps its size.
    let room = w.ui.get_room();
    w.change(vec![long_call(2)]);
    assert_eq!(w.ui.get_room(), room);
    w.delay();
    assert!(!w.ui.get_allow_on());
    assert!(!w.enabled("Allow once"));
    w.key(Key::End);
    assert!(w.ui.get_allow_on());
    assert!(w.enabled("Allow once"));
}

#[test]
fn text_from_an_agent_stays_plain_and_shows_what_is_hidden() {
    let mut q = call(1, "**bold** <b>x</b> \u{1b}[31m");
    q["client"] = json!("evil\u{202e}\u{200b}");
    q["secret"] = json!("git**hub**\nAllowed");
    q["summary"] = json!("GET https://example.com/\u{202e}txt");
    let w = start(vec![q]);
    assert!(w.ui.window().is_visible());
    let text = w.text();
    for shown in [
        "**bold** <b>x</b> [U+001B][31m",
        "shop/builder (evil[U+202E][U+200B])",
        "Use git**hub** Allowed?",
        "GET https://example.com/[U+202E]txt",
    ] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
    for raw in ['\u{202e}', '\u{200b}', '\u{1b}'] {
        assert!(!text.contains(raw), "{raw:?}");
    }
    assert_eq!(w.value("Data being sent"), "**bold** <b>x</b> [U+001B][31m");
}

#[test]
fn allow_waits_for_the_end_and_the_delay_and_deny_does_not() {
    let w = start(vec![long_call(1)]);
    assert!(w.held());
    assert!(
        w.text()
            .contains("15 min covers changing with github, in this agent session only.")
    );
    w.delay();
    assert!(w.held(), "the end was not on screen");
    w.key(Key::End);
    assert!(!w.held(), "{}", w.text());

    // Seen first, but too soon.
    w.change(vec![long_call(2)]);
    w.key(Key::End);
    assert!(w.held());
    w.press("Allow once");
    assert_eq!(w.core.borrow().answered, [] as [(u64, Answer); 0]);
    w.delay();
    assert!(!w.held());

    w.change(vec![long_call(3)]);
    assert!(w.held());
    w.press("Deny");
    assert_eq!(w.core.borrow().answered, [(3, Answer::Deny)]);
}

#[test]
fn an_access_request_shows_the_address_and_is_dismissed_or_opened() {
    let w = start(vec![access(1)]);
    assert_eq!(w.value(ADDRESS), "https://api.vercel.example.net/**x**");
    assert_eq!(
        w.value("The agent says why"),
        "I need to read the build logs."
    );
    w.press("Add secret");
    assert_eq!(w.core.borrow().shown_main, 1);
    assert_eq!(w.core.borrow().shown_for, [Some(1)]);
    assert_eq!(w.core.borrow().answered, [] as [(u64, Answer); 0]);
    w.press("Dismiss");
    assert_eq!(w.core.borrow().answered, [(1, Answer::Deny)]);
}

#[test]
fn a_role_is_given_only_after_the_end_and_the_delay() {
    let always = "Always for shop/reader";
    let once = "This session only";
    let long = "a line of the reason\n".repeat(100);
    let w = start(vec![role(1, &long), role(2, &long)]);
    assert_eq!(w.value("The agent says why"), long);
    assert!(
        w.text()
            .contains("shop/reader (claude-code) asks for the role shop/builder")
    );
    w.delay();
    assert!(
        !w.enabled(always) && !w.enabled(once),
        "the end was not on screen"
    );
    w.press(always);
    assert_eq!(w.core.borrow().answered, [] as [(u64, Answer); 0]);
    w.key(Key::End);
    // What the role gives is below the reason.
    let text = w.text();
    for shown in [
        "What shop/builder may do",
        "github: read yes, change ask me",
    ] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
    w.press(always);
    assert_eq!(w.core.borrow().answered, [(1, Answer::Always)]);

    // The next one starts over.
    assert!(!w.enabled(always) && !w.enabled(once));
    w.key(Key::End);
    assert!(!w.enabled(once), "too soon");
    w.delay();
    w.press(once);
    assert_eq!(
        w.core.borrow().answered,
        [(1, Answer::Always), (2, Answer::Once)]
    );
}

#[test]
fn a_typed_password_leaves_the_field_on_every_way_out() {
    let w = start(vec![unlock(1)]);
    w.type_password("not the password");
    w.invoke("Unlock");
    assert_eq!(w.value("Password"), "");
    w.settle();
    assert_eq!(w.core.borrow().passwords, ["not the password"]);
    assert!(w.text().contains("Wrong password"));
    assert_eq!(w.value("Password"), "");

    w.type_password("half typed");
    w.invoke("Forgot password?");
    assert_eq!(w.value("Password"), "");
    w.settle();
    assert_eq!(w.core.borrow().shown_main, 1);

    w.type_password("half typed");
    w.invoke("Deny");
    assert_eq!(w.value("Password"), "");
    w.settle();
    assert_eq!(w.core.borrow().answered, [(1, Answer::Deny)]);
    assert_eq!(w.core.borrow().passwords.len(), 1);

    w.change(vec![unlock(2)]);
    with(|app, ui| {
        app.event(
            &ui,
            Event::Open {
                window: Window::Ask,
                focus: false,
                question: None,
            },
        );
    });
    w.settle();
    w.type_password(PASSWORD);
    w.press("Unlock");
    assert_eq!(w.core.borrow().passwords, ["not the password", PASSWORD]);
    assert_eq!(w.ui.get_kind(), AskKind::None);
    assert!(!w.ui.window().is_visible());
}

#[test]
fn the_same_question_stays_and_a_new_one_starts_over() {
    let w = start(vec![long_call(1), long_call(2)]);
    assert!(w.text().contains("1 more waiting"));
    w.key(Key::End);
    w.delay();
    assert!(!w.held());
    let offset = w.ui.get_offset();
    assert!(offset > 0.0);

    w.change(vec![long_call(1), long_call(2), long_call(3)]);
    assert!(w.text().contains("2 more waiting"));
    assert_eq!(w.ui.get_offset(), offset);
    assert!(!w.held());

    let mut same = long_call(1);
    same["in_terminal"] = json!(true);
    w.change(vec![same, long_call(2)]);
    assert!(w.text().contains("1 more waiting"));
    assert!(
        w.text()
            .contains("You can also answer this in the agent's terminal.")
    );
    assert_eq!(w.ui.get_offset(), offset);
    // The line under the text made its view smaller, so the new end has to
    // be seen. The delay does not start again.
    assert!(w.held());
    w.key(Key::End);
    assert!(!w.held());

    // A new question starts at the top, and its end has to be seen.
    w.change(vec![long_call(2)]);
    assert_eq!(w.ui.get_offset(), 0.0);
    w.delay();
    assert!(w.held(), "{}", w.text());

    w.change(vec![unlock(4)]);
    w.type_password("not the password");
    w.press("Unlock");
    assert_eq!(w.ui.get_error(), "Wrong password");
    w.change(vec![call(5, "one")]);
    assert_eq!(w.ui.get_error(), "");
    assert_eq!(w.ui.get_kind(), AskKind::Call);

    w.change(Vec::new());
    assert!(!w.ui.window().is_visible());
    assert_eq!(w.ui.get_kind(), AskKind::None);
}
