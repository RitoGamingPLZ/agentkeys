//! Questions waiting for the person, answered only by the app's window.
//!
//! Nothing here is reachable over the network: the local server can add a
//! question, and only code in the app's own process can answer one.

use async_trait::async_trait;
use mcp_warden_core::approval::{
    ApprovalDecision, ApprovalRequest, ApprovalTransport, sanitise_for_prompt,
};
use mcp_warden_core::error::{Result, WardenError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{oneshot, watch};

/// How long a call waits for an answer. Agents give up on a tool call
/// after a while too, and a late answer runs nothing.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(120);

/// The most questions open at once, over all agents.
const MAX_OPEN: usize = 20;

/// The most characters of a call the window shows; mcp-warden refuses a
/// longer one instead of cutting it.
const MAX_SUMMARY: usize = 2000;

#[derive(Debug, Clone, Serialize)]
pub struct Pending {
    pub id: u64,
    /// `project/role`.
    pub role: String,
    /// The agent program, as it named itself.
    pub client: String,
    pub asked_at: chrono::DateTime<chrono::Utc>,
    #[serde(flatten)]
    pub kind: PendingKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PendingKind {
    /// Use a secret for one call.
    Call {
        secret: String,
        summary: String,
        /// How long "allow for a while" would last; `None`: not offered.
        window_seconds: Option<u64>,
        expires_at: chrono::DateTime<chrono::Utc>,
    },
    /// The agent needs a secret or access it does not have.
    Access {
        service: String,
        reason: String,
        url: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Once,
    /// This and the session's next calls of this kind, for the window.
    Window,
    Deny,
}

struct Open {
    pending: Pending,
    reply: Option<oneshot::Sender<ApprovalDecision>>,
}

pub struct Approvals {
    open: Mutex<(u64, BTreeMap<u64, Open>)>,
    /// Bumped whenever the list changes.
    changed: watch::Sender<u64>,
}

impl Default for Approvals {
    fn default() -> Self {
        Self {
            open: Mutex::default(),
            changed: watch::channel(0).0,
        }
    }
}

impl Approvals {
    /// Resolves each time the list changes.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn list(&self) -> Vec<Pending> {
        let open = self.open.lock().unwrap();
        open.1.values().map(|o| o.pending.clone()).collect()
    }

    /// Answer a question. `false`: it is no longer open (answered, timed
    /// out, or the agent went away), so nothing was approved.
    pub fn answer(&self, id: u64, answer: Answer) -> bool {
        let Some(open) = self.take(id) else {
            return false;
        };
        let Some(reply) = open.reply else {
            return true;
        };
        let decision = match answer {
            Answer::Once => ApprovalDecision::Approved,
            Answer::Window => ApprovalDecision::ApprovedForWindow,
            Answer::Deny => ApprovalDecision::Denied,
        };
        reply.send(decision).is_ok()
    }

    /// Deny everything open, or everything `role` asked.
    pub fn deny_all(&self, role: Option<&str>) {
        let ids: Vec<u64> = self
            .list()
            .into_iter()
            .filter(|p| role.is_none_or(|r| r == p.role))
            .map(|p| p.id)
            .collect();
        for id in ids {
            self.answer(id, Answer::Deny);
        }
    }

    /// Note that an agent lacks access. Asking again for the same thing
    /// keeps the one question.
    pub fn ask_access(
        &self,
        role: &str,
        client: &str,
        service: &str,
        reason: &str,
        url: Option<&str>,
    ) -> Result<()> {
        let kind = PendingKind::Access {
            service: sanitise_for_prompt(service, 80),
            reason: sanitise_for_prompt(reason, 400),
            url: url.map(|u| sanitise_for_prompt(u, 200)),
        };
        let service = service.to_lowercase();
        let known = self.list().iter().any(|p| {
            p.role == role
                && matches!(&p.kind, PendingKind::Access { service: s, .. }
                    if s.to_lowercase() == service)
        });
        if !known {
            self.add(role, client, kind, None)?;
        }
        Ok(())
    }

    fn add(
        &self,
        role: &str,
        client: &str,
        kind: PendingKind,
        reply: Option<oneshot::Sender<ApprovalDecision>>,
    ) -> Result<u64> {
        let id = {
            let mut open = self.open.lock().unwrap();
            if open.1.len() >= MAX_OPEN {
                return Err(WardenError::Executor(
                    "too many questions are already waiting for the user".into(),
                ));
            }
            open.0 += 1;
            let id = open.0;
            let pending = Pending {
                id,
                role: role.to_string(),
                client: client.to_string(),
                asked_at: chrono::Utc::now(),
                kind,
            };
            open.1.insert(id, Open { pending, reply });
            id
        };
        self.bump();
        Ok(id)
    }

    fn take(&self, id: u64) -> Option<Open> {
        let open = self.open.lock().unwrap().1.remove(&id);
        if open.is_some() {
            self.bump();
        }
        open
    }

    fn bump(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
}

/// Asks through the app's window on behalf of one agent session.
pub struct AskInApp {
    pub approvals: Arc<Approvals>,
    pub role: String,
    pub client: Arc<OnceLock<String>>,
}

/// Takes the question off the list however the wait ends, also when the
/// agent cancels the call: an answer then approves nothing.
struct Withdraw<'a>(&'a Approvals, u64);

impl Drop for Withdraw<'_> {
    fn drop(&mut self) {
        self.0.take(self.1);
    }
}

#[async_trait]
impl ApprovalTransport for AskInApp {
    async fn request(&self, req: ApprovalRequest) -> Result<ApprovalDecision> {
        let (reply, answer) = oneshot::channel();
        let id = self.approvals.add(
            &self.role,
            self.client.get().map_or("", String::as_str),
            PendingKind::Call {
                secret: req.preset,
                summary: sanitise_for_prompt(&req.summary, MAX_SUMMARY),
                window_seconds: req.window_seconds,
                expires_at: chrono::Utc::now() + ANSWER_WITHIN,
            },
            Some(reply),
        )?;
        let _withdraw = Withdraw(&self.approvals, id);
        Ok(match tokio::time::timeout(ANSWER_WITHIN, answer).await {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => ApprovalDecision::Denied,
            Err(_) => ApprovalDecision::Timeout,
        })
    }

    fn max_summary_chars(&self) -> usize {
        MAX_SUMMARY
    }
}
