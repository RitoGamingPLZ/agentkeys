//! When an answer to a question may be sent.

use agentkeys_channel::{Answer, PendingKind};
use std::time::{Duration, Instant};

/// The allow buttons work only this long after a question appeared or the
/// window came forward, so that a click or key meant for something else
/// cannot approve a call.
pub(crate) const ANSWER_DELAY: Duration = Duration::from_millis(900);

/// When "allow" may be pressed: after a moment, and only when the end of the
/// question was on screen.
pub(crate) struct Gate {
    armed: Instant,
    /// Height of the content, height and width of the view.
    size: (i32, i32, i32),
    seen: bool,
}

impl Gate {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            armed: now,
            size: (0, 0, 0),
            seen: false,
        }
    }

    /// Start the wait again.
    pub(crate) fn arm(&mut self, now: Instant) {
        self.armed = now;
    }

    /// What is on screen now. `offset` is how far it is scrolled down.
    /// Whenever a size changes, the end has to be seen again.
    #[expect(clippy::cast_possible_truncation, reason = "whole pixels of a window")]
    pub(crate) fn look(&mut self, content: f32, room: f32, width: f32, offset: f32) {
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

    pub(crate) fn seen(&self) -> bool {
        self.seen
    }

    pub(crate) fn wait(&self, now: Instant) -> Duration {
        ANSWER_DELAY.saturating_sub(now.saturating_duration_since(self.armed))
    }

    pub(crate) fn may_allow(&self, now: Instant) -> bool {
        self.seen && self.wait(now).is_zero()
    }
}

/// Not on screen at all counts as not at the end.
pub(crate) fn at_end(content: f32, room: f32, offset: f32) -> bool {
    room > 0.0 && offset + room >= content - 2.0
}

/// Whether the answer to send is allowed now. Deny always is.
pub(crate) fn may_answer(kind: &PendingKind, answer: Answer, gate: &Gate, now: Instant) -> bool {
    match (kind, answer) {
        (_, Answer::Deny) => true,
        (PendingKind::Call { .. } | PendingKind::Role { .. }, Answer::Once)
        | (PendingKind::Role { .. }, Answer::Always) => gate.may_allow(now),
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

#[cfg(test)]
mod tests {
    use super::*;
    use agentkeys_channel::Scope;
    use chrono::Utc;

    fn call() -> PendingKind {
        PendingKind::Call {
            secret: "github".into(),
            summary: "GET https://api.github.com".into(),
            data: Some("one".into()),
            data_cut: false,
            window_seconds: Some(900),
            window_scope: Some(Scope::Read),
            expires_at: Utc::now(),
            in_terminal: false,
        }
    }

    #[test]
    fn allow_waits_for_the_moment_and_the_end() {
        let start = Instant::now();
        let later = start + ANSWER_DELAY;
        let kind = call();
        let mut gate = Gate::new(start);
        // Longer than the view, not scrolled.
        gate.look(900.0, 400.0, 460.0, 0.0);
        assert!(!gate.may_allow(later));
        assert!(may_answer(&kind, Answer::Deny, &gate, start));
        gate.look(900.0, 400.0, 460.0, 500.0);
        assert!(!gate.may_allow(later.checked_sub(Duration::from_millis(1)).unwrap()));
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
    fn a_role_is_given_once_or_for_good_never_for_a_while() {
        let start = Instant::now();
        let later = start + ANSWER_DELAY;
        let role = PendingKind::Role {
            wanted: "shop/deployer".into(),
            reason: String::new(),
            grants: std::collections::BTreeMap::new(),
            expires_at: Utc::now(),
        };
        for answer in [Answer::Once, Answer::Always] {
            let mut gate = Gate::new(start);
            gate.look(900.0, 400.0, 460.0, 0.0);
            assert!(!may_answer(&role, answer, &gate, later));
            gate.look(900.0, 400.0, 460.0, 500.0);
            assert!(!may_answer(&role, answer, &gate, start));
            assert!(may_answer(&role, answer, &gate, later));
        }
        let mut gate = Gate::new(start);
        gate.look(10.0, 400.0, 460.0, 0.0);
        assert!(!may_answer(&role, Answer::Window, &gate, later));
        assert!(may_answer(&role, Answer::Deny, &gate, start));
        assert!(!may_answer(&call(), Answer::Always, &gate, later));
    }

    #[test]
    fn only_what_is_offered_can_be_allowed() {
        let start = Instant::now();
        let mut gate = Gate::new(start);
        gate.look(10.0, 400.0, 460.0, 0.0);
        let mut kind = call();
        let PendingKind::Call { window_seconds, .. } = &mut kind else {
            unreachable!()
        };
        *window_seconds = None;
        let later = start + ANSWER_DELAY;
        assert!(!may_answer(&kind, Answer::Window, &gate, later));
        assert!(may_answer(&kind, Answer::Once, &gate, later));
        let unlock = PendingKind::Unlock {
            expires_at: Utc::now(),
        };
        assert!(!may_answer(&unlock, Answer::Once, &gate, later));
        assert!(may_answer(&unlock, Answer::Deny, &gate, later));
    }
}
