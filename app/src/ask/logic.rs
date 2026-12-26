//! The rules of the question window, without a window: which question is
//! on screen, when an answer may be sent, and how text from an agent is
//! shown.

use agentkeys_channel::{Answer, Pending, PendingKind, Scope};
use chrono::{DateTime, Utc};
use std::time::{Duration, Instant};

/// The allow buttons work only this long after a question appeared or the
/// window came forward, so that a click or key meant for something else
/// cannot approve a call.
pub const ANSWER_DELAY: Duration = Duration::from_millis(900);

/// When "allow" may be pressed: after a moment, and only when the end of the
/// question was on screen.
pub struct Gate {
    armed: Instant,
    /// Height of the content, height and width of the view.
    size: (i32, i32, i32),
    seen: bool,
}

impl Gate {
    pub fn new(now: Instant) -> Self {
        Gate {
            armed: now,
            size: (0, 0, 0),
            seen: false,
        }
    }

    /// Start the wait again.
    pub fn arm(&mut self, now: Instant) {
        self.armed = now;
    }

    /// What is on screen now. `offset` is how far it is scrolled down.
    /// Whenever a size changes, the end has to be seen again.
    pub fn look(&mut self, content: f32, room: f32, width: f32, offset: f32) {
        let size = (
            content.round() as i32,
            room.round() as i32,
            width.round() as i32,
        );
        if size != self.size {
            self.size = size;
            self.seen = false;
        }
        self.seen |= at_end(content, room, offset);
    }

    pub fn seen(&self) -> bool {
        self.seen
    }

    pub fn wait(&self, now: Instant) -> Duration {
        ANSWER_DELAY.saturating_sub(now.saturating_duration_since(self.armed))
    }

    pub fn may_allow(&self, now: Instant) -> bool {
        self.seen && self.wait(now).is_zero()
    }
}

/// Not on screen at all counts as not at the end.
pub fn at_end(content: f32, room: f32, offset: f32) -> bool {
    room > 0.0 && offset + room >= content - 2.0
}

/// The question on screen and how many wait behind it.
#[derive(Default)]
pub struct Queue {
    pub shown: Option<Pending>,
    pub more: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    /// No question is left.
    Empty,
    /// Another question: everything about the last one is forgotten.
    New,
    /// The same question: only the count and a few lines may have changed,
    /// and what the person typed or scrolled stays.
    Same,
}

impl Queue {
    /// Take the core's list, which is in the order to show.
    pub fn take(&mut self, mut pending: Vec<Pending>) -> Change {
        self.more = pending.len().saturating_sub(1);
        if pending.is_empty() {
            self.shown = None;
            return Change::Empty;
        }
        let next = pending.swap_remove(0);
        let Some(old) = &mut self.shown else {
            self.shown = Some(next);
            return Change::New;
        };
        match (&mut old.kind, next.kind) {
            // Another agent's unlock may take over; a typed password stays.
            (PendingKind::Unlock { expires_at }, PendingKind::Unlock { expires_at: new }) => {
                *expires_at = new;
                old.id = next.id;
                old.role = next.role;
                old.client = next.client;
                Change::Same
            }
            // What is being read never changes under the reader.
            (
                PendingKind::Call { in_terminal, .. },
                PendingKind::Call {
                    in_terminal: new, ..
                },
            ) if old.id == next.id => {
                *in_terminal = new;
                Change::Same
            }
            (PendingKind::Access { .. }, PendingKind::Access { .. }) if old.id == next.id => {
                Change::Same
            }
            (_, kind) => {
                self.shown = Some(Pending { kind, ..next });
                Change::New
            }
        }
    }
}

/// Whether the answer to send is allowed now. Deny always is.
pub fn may_answer(kind: &PendingKind, answer: Answer, gate: &Gate, now: Instant) -> bool {
    match (kind, answer) {
        (_, Answer::Deny) => true,
        (PendingKind::Call { .. }, Answer::Once) => gate.may_allow(now),
        (
            PendingKind::Call {
                window_seconds: Some(s),
                ..
            },
            Answer::Window,
        ) => *s > 0 && gate.may_allow(now),
        _ => false,
    }
}

/// Characters that are not seen but change what is: controls, direction
/// marks, zero width and other invisible characters.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e007f}')
}

/// Letters that run from right to left.
fn rtl(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefe}'
        | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
}

fn write_line(out: &mut String, line: &str) {
    // Shown in the order it was written, as the web screen does with
    // `unicode-bidi: bidi-override`. Only where needed, so that a copy of
    // anything else is clean. A direction mark of the agent's own cannot
    // end it: those are written out.
    if line.contains(rtl) {
        out.push('\u{202d}');
    }
    for c in line.chars() {
        match c {
            '\t' => out.push_str("    "),
            c if hidden(c) => out.push_str(&format!("[U+{:04X}]", c as u32)),
            c => out.push(c),
        }
    }
}

/// Text of several lines from an agent.
pub fn block(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        write_line(&mut out, line.strip_suffix('\r').unwrap_or(line));
    }
    out
}

/// A name or another text that has one line: it cannot add lines of its own.
pub fn line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    write_line(&mut out, &text.replace(['\r', '\n'], " "));
    out
}

/// Who asks.
pub fn asker(q: &Pending) -> String {
    match q.client.as_str() {
        "" => line(&q.role),
        client => line(&format!("{} ({client})", q.role)),
    }
}

pub fn minutes(seconds: u64) -> u64 {
    (seconds + 30) / 60
}

pub fn scope_line(seconds: u64, scope: Option<Scope>, secret: &str) -> String {
    let covers = match scope {
        Some(Scope::Read) => "reading with ",
        Some(Scope::Change) => "changing with ",
        None => "",
    };
    format!(
        "{} min covers {covers}{}, in this agent session only.",
        minutes(seconds),
        line(secret)
    )
}

pub fn countdown(expires_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let ms = (expires_at - now).num_milliseconds().max(0);
    format!("Denied in {} s if you do not answer.", (ms + 500) / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: u64) -> Pending {
        Pending {
            id,
            role: "shop/builder".into(),
            client: "claude-code".into(),
            asked_at: Utc::now(),
            kind: PendingKind::Call {
                secret: "github".into(),
                summary: "GET https://api.github.com".into(),
                data: Some("one".into()),
                data_cut: false,
                window_seconds: Some(900),
                window_scope: Some(Scope::Read),
                expires_at: Utc::now(),
                in_terminal: false,
            },
        }
    }

    fn unlock(id: u64, role: &str) -> Pending {
        Pending {
            role: role.into(),
            kind: PendingKind::Unlock {
                expires_at: Utc::now(),
            },
            ..call(id)
        }
    }

    #[test]
    fn allow_waits_for_the_moment_and_the_end() {
        let start = Instant::now();
        let later = start + ANSWER_DELAY;
        let kind = call(1).kind;
        let mut gate = Gate::new(start);
        // Longer than the view, not scrolled.
        gate.look(900.0, 400.0, 460.0, 0.0);
        assert!(!gate.may_allow(later));
        assert!(may_answer(&kind, Answer::Deny, &gate, start));
        gate.look(900.0, 400.0, 460.0, 500.0);
        assert!(!gate.may_allow(later - Duration::from_millis(1)));
        assert!(may_answer(&kind, Answer::Once, &gate, later));
        assert!(may_answer(&kind, Answer::Window, &gate, later));
        // Scrolled back up: it was seen.
        gate.look(900.0, 400.0, 460.0, 0.0);
        assert!(gate.may_allow(later));
        // Coming forward again starts the wait again.
        gate.arm(later);
        assert!(!gate.may_allow(later));
        assert!(gate.may_allow(later + ANSWER_DELAY));
    }

    #[test]
    fn a_change_of_size_has_to_be_seen_again() {
        let start = Instant::now();
        let mut gate = Gate::new(start);
        gate.look(300.0, 400.0, 460.0, 0.0);
        assert!(gate.seen());
        for (content, room, width) in [
            (900.0, 400.0, 460.0),
            (900.0, 300.0, 460.0),
            (900.0, 300.0, 420.0),
        ] {
            gate.look(content, room, width, 0.0);
            assert!(!gate.seen());
            gate.look(content, room, width, content - room);
            assert!(gate.seen());
        }
    }

    #[test]
    fn nothing_on_screen_was_not_seen() {
        let mut gate = Gate::new(Instant::now());
        gate.look(0.0, 0.0, 0.0, 0.0);
        assert!(!gate.seen());
    }

    #[test]
    fn only_what_is_offered_can_be_allowed() {
        let start = Instant::now();
        let mut gate = Gate::new(start);
        gate.look(10.0, 400.0, 460.0, 0.0);
        let mut q = call(1);
        let PendingKind::Call { window_seconds, .. } = &mut q.kind else {
            unreachable!()
        };
        *window_seconds = None;
        let later = start + ANSWER_DELAY;
        assert!(!may_answer(&q.kind, Answer::Window, &gate, later));
        assert!(may_answer(&q.kind, Answer::Once, &gate, later));
        let unlock = unlock(2, "a/b").kind;
        assert!(!may_answer(&unlock, Answer::Once, &gate, later));
        assert!(may_answer(&unlock, Answer::Deny, &gate, later));
    }

    #[test]
    fn the_queue_keeps_what_is_on_screen() {
        let mut queue = Queue::default();
        assert_eq!(queue.take(vec![call(1), call(2), call(3)]), Change::New);
        assert_eq!(queue.more, 2);
        let mut changed = call(1);
        if let PendingKind::Call {
            data, in_terminal, ..
        } = &mut changed.kind
        {
            *data = Some("two".into());
            *in_terminal = true;
        }
        assert_eq!(queue.take(vec![changed]), Change::Same);
        assert_eq!(queue.more, 0);
        let Some(PendingKind::Call {
            data, in_terminal, ..
        }) = queue.shown.as_ref().map(|q| &q.kind)
        else {
            unreachable!()
        };
        assert_eq!(data.as_deref(), Some("one"));
        assert!(in_terminal);
        assert_eq!(queue.take(vec![call(2)]), Change::New);
        assert_eq!(queue.take(vec![unlock(5, "a/b"), call(2)]), Change::New);
        assert_eq!(queue.take(vec![unlock(6, "c/d")]), Change::Same);
        let shown = queue.shown.as_ref().unwrap();
        assert_eq!((shown.id, shown.role.as_str()), (6, "c/d"));
        assert_eq!(queue.take(vec![]), Change::Empty);
        assert!(queue.shown.is_none());
    }

    #[test]
    fn hidden_characters_are_written_out() {
        assert_eq!(
            block("a\u{202e}b\u{200b}\u{0}\u{1b}\u{e0041}"),
            "a[U+202E]b[U+200B][U+0000][U+001B][U+E0041]"
        );
        assert_eq!(block("a\r\nb\rc\td"), "a\nb[U+000D]c    d");
        assert_eq!(line("git\nAllowed by you\r"), "git Allowed by you ");
        // Markup is only text.
        assert_eq!(block("**x** <b>y</b>"), "**x** <b>y</b>");
    }

    #[test]
    fn right_to_left_text_keeps_its_order() {
        assert_eq!(block("ab\nשלום"), "ab\n\u{202d}שלום");
        assert_eq!(line("مرحبا"), "\u{202d}مرحبا");
    }

    #[test]
    fn the_lines_say_what_the_web_screen_said() {
        assert_eq!(
            scope_line(900, Some(Scope::Change), "github"),
            "15 min covers changing with github, in this agent session only."
        );
        let now = Utc::now();
        let at = now + chrono::TimeDelta::milliseconds(119_600);
        assert_eq!(countdown(at, now), "Denied in 120 s if you do not answer.");
        assert_eq!(countdown(now, at), "Denied in 0 s if you do not answer.");
        assert_eq!(asker(&call(1)), "shop/builder (claude-code)");
    }
}
