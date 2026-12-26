//! The rules of the question window, without a window: which question is
//! on screen, when an answer may be sent, and how text from an agent is
//! shown.

use agentkeys_channel::{Pending, PendingKind};

/// The question on screen and how many wait behind it.
#[derive(Default)]
pub(crate) struct Queue {
    pub(crate) shown: Option<Pending>,
    pub(crate) more: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Change {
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
    pub(crate) fn take(&mut self, mut pending: Vec<Pending>) -> Change {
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
            // What a role gives may be changed while it is asked for: then it
            // is a new question, to be read again.
            (role @ PendingKind::Role { .. }, new) if old.id == next.id && *role == new => {
                Change::Same
            }
            (_, kind) => {
                self.shown = Some(Pending { kind, ..next });
                Change::New
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentkeys_channel::Scope;
    use chrono::Utc;

    fn call(id: u64) -> Pending {
        Pending {
            id,
            role: "shop/builder".into(),
            client: "claude-code".into(),
            session: Some(1),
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
    fn a_role_question_is_new_when_what_it_gives_changes() {
        let role = |wanted: &str| Pending {
            kind: PendingKind::Role {
                wanted: wanted.into(),
                reason: "why".into(),
                grants: std::collections::BTreeMap::new(),
                expires_at: chrono::DateTime::UNIX_EPOCH,
            },
            ..call(1)
        };
        let mut queue = Queue::default();
        assert_eq!(queue.take(vec![role("shop/a")]), Change::New);
        assert_eq!(queue.take(vec![role("shop/a")]), Change::Same);
        assert_eq!(queue.take(vec![role("shop/b")]), Change::New);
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
}
