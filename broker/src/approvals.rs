//! Questions waiting for the person.
//!
//! The app's window answers them from inside the app's own process. A call
//! question may also be answered in the agent's own terminal, through an MCP
//! elicitation on the session that made the call, when the role allows it.
//! Nothing else reaches a question over the network.

use crate::broker::Broker;
use crate::vault::VaultState;
use async_trait::async_trait;
use mcp_warden_core::approval::{
    ApprovalDecision, ApprovalRequest, ApprovalTransport, sanitise_for_prompt,
};
use mcp_warden_core::error::{Result, WardenError};
use rmcp::model::{
    CancelledNotificationParam, ClientResult, ElicitRequest, ElicitRequestParams,
    ElicitationAction, ElicitationSchema, RequestId, ServerRequest,
};
use rmcp::service::{ElicitationMode, Peer, PeerRequestOptions, RoleServer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, watch};

/// How long a call waits for an answer. Agents give up on a tool call
/// after a while too, and a late answer runs nothing.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(120);

/// A terminal that declines faster than this was no person: some clients
/// decline by themselves.
const PERSON_NEEDS: Duration = Duration::from_secs(1);

/// The most questions open at once, over all agents.
const MAX_OPEN: usize = 20;

/// The most characters of a call the window shows; mcp-warden refuses a
/// longer one instead of cutting it.
const MAX_SUMMARY: usize = 2000;

/// The most bytes of a call's query and body shown. A terminal is only asked
/// when all of it fits there; the window cuts a longer one and then offers
/// no "allow for a while".
const MAX_DATA: usize = 64 * 1024;
const MAX_TERMINAL_DATA: usize = 600;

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
        /// The query and body the agent sends. Shown, never logged.
        data: Option<String>,
        data_cut: bool,
        /// How long "allow for a while" would last; `None`: not offered.
        window_seconds: Option<u64>,
        expires_at: chrono::DateTime<chrono::Utc>,
        /// The agent's terminal is asking this too.
        in_terminal: bool,
    },
    /// The agent needs a secret or access it does not have.
    Access {
        service: String,
        reason: String,
        url: Option<String>,
    },
    /// Calls wait for the person to unlock agentkeys.
    Unlock {
        expires_at: chrono::DateTime<chrono::Utc>,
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

enum Reply {
    None,
    Call(oneshot::Sender<ApprovalDecision>),
    /// Every waiting call listens to the one channel.
    Unlock {
        unlocked: watch::Sender<Option<bool>>,
        waiting: usize,
    },
}

struct Open {
    pending: Pending,
    reply: Reply,
    /// Whether the app's window should show itself for this question, and
    /// how many times it has had a reason to.
    popup: Option<u32>,
}

pub struct Approvals {
    open: Mutex<(u64, BTreeMap<u64, Open>)>,
    /// Bumped whenever the list, or the vault, changes.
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

/// One call's place at the unlock question. The question goes with the last.
pub(crate) struct Waiting {
    approvals: Arc<Approvals>,
    id: u64,
    pub(crate) unlocked: watch::Receiver<Option<bool>>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut open = self.approvals.open.lock().unwrap();
        let gone = match open.1.get_mut(&self.id).map(|o| &mut o.reply) {
            Some(Reply::Unlock { waiting, .. }) => {
                *waiting -= 1;
                *waiting == 0
            }
            _ => false,
        };
        if gone {
            open.1.remove(&self.id);
            drop(open);
            self.approvals.bump();
        }
    }
}

impl Approvals {
    /// Resolves each time the list or the vault changes.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn list(&self) -> Vec<Pending> {
        let open = self.open.lock().unwrap();
        open.1.values().map(|o| o.pending.clone()).collect()
    }

    /// The questions the window should show itself for. The second number
    /// grows when a question has a new reason to be shown.
    pub fn popups(&self) -> Vec<(u64, u32)> {
        let open = self.open.lock().unwrap();
        open.1
            .iter()
            .filter_map(|(id, o)| o.popup.map(|n| (*id, n)))
            .collect()
    }

    /// Answer a question. `false`: it is no longer open (answered, timed
    /// out, or the agent went away), so nothing was approved. An unlock
    /// question can only be denied here: unlocking takes the password.
    pub fn answer(&self, id: u64, answer: Answer) -> bool {
        if answer != Answer::Deny && self.is_unlock(id) {
            return false;
        }
        let Some(open) = self.take(id) else {
            return false;
        };
        match open.reply {
            Reply::None => true,
            Reply::Call(reply) => reply
                .send(match answer {
                    Answer::Once => ApprovalDecision::Approved,
                    Answer::Window => ApprovalDecision::ApprovedForWindow,
                    Answer::Deny => ApprovalDecision::Denied,
                })
                .is_ok(),
            Reply::Unlock { unlocked, .. } => unlocked.send(Some(false)).is_ok(),
        }
    }

    fn is_unlock(&self, id: u64) -> bool {
        let open = self.open.lock().unwrap();
        matches!(
            open.1.get(&id).map(|o| &o.reply),
            Some(Reply::Unlock { .. })
        )
    }

    fn ids(&self, which: impl Fn(&Pending) -> bool) -> Vec<u64> {
        let open = self.open.lock().unwrap();
        open.1
            .values()
            .filter(|o| which(&o.pending))
            .map(|o| o.pending.id)
            .collect()
    }

    /// Deny everything open, or everything `role` asked.
    pub fn deny_all(&self, role: Option<&str>) {
        for id in self.ids(|p| {
            role.is_none_or(|r| r == p.role && !matches!(p.kind, PendingKind::Unlock { .. }))
        }) {
            self.answer(id, Answer::Deny);
        }
    }

    /// Deny the calls waiting for an answer, as locking does.
    pub(crate) fn deny_calls(&self) {
        for id in self.ids(|p| matches!(p.kind, PendingKind::Call { .. })) {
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
            self.add(role, client, kind, Reply::None, true)?;
        }
        Ok(())
    }

    /// Wait at the one unlock question, raising it if there is none.
    pub(crate) fn join_unlock(self: &Arc<Self>, role: &str, client: &str) -> Result<Waiting> {
        let until = chrono::Utc::now() + ANSWER_WITHIN;
        let joined = {
            let mut open = self.open.lock().unwrap();
            open.1.values_mut().find_map(|o| {
                let Reply::Unlock { unlocked, waiting } = &mut o.reply else {
                    return None;
                };
                *waiting += 1;
                o.popup = o.popup.map(|n| n + 1);
                o.pending.kind = PendingKind::Unlock { expires_at: until };
                Some((o.pending.id, unlocked.subscribe()))
            })
        };
        let (id, unlocked) = match joined {
            Some(found) => {
                self.bump();
                found
            }
            None => {
                let (tx, rx) = watch::channel(None);
                let reply = Reply::Unlock {
                    unlocked: tx,
                    waiting: 1,
                };
                let kind = PendingKind::Unlock { expires_at: until };
                (self.add(role, client, kind, reply, true)?, rx)
            }
        };
        Ok(Waiting {
            approvals: self.clone(),
            id,
            unlocked,
        })
    }

    /// Release every call waiting for an unlock.
    pub(crate) fn resolve_unlock(&self, unlocked: bool) {
        for id in self.ids(|p| matches!(p.kind, PendingKind::Unlock { .. })) {
            if let Some(Open {
                reply: Reply::Unlock { unlocked: tx, .. },
                ..
            }) = self.take(id)
            {
                let _ = tx.send(Some(unlocked));
            }
        }
    }

    /// The terminal cannot answer after all: the window has to.
    fn terminal_failed(&self, id: u64) {
        if let Some(open) = self.open.lock().unwrap().1.get_mut(&id) {
            if let PendingKind::Call { in_terminal, .. } = &mut open.pending.kind {
                *in_terminal = false;
            }
            open.popup = Some(open.popup.map_or(0, |n| n + 1));
        }
        self.bump();
    }

    fn add(
        &self,
        role: &str,
        client: &str,
        kind: PendingKind,
        reply: Reply,
        popup: bool,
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
            open.1.insert(
                id,
                Open {
                    pending,
                    reply,
                    popup: popup.then_some(0),
                },
            );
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

    pub(crate) fn bump(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
}

/// What the transport needs to know about the tool call it is asking for,
/// which mcp-warden's request does not carry. Set around the call, in the
/// task that handles it.
#[derive(Clone)]
pub(crate) struct Caller {
    pub(crate) peer: Peer<RoleServer>,
    /// The query and body of the call, as shown. In memory only.
    pub(crate) data: Option<String>,
    /// The person just unlocked for this call, so they are at the app.
    pub(crate) waited: bool,
}

tokio::task_local! {
    pub(crate) static CALLER: Caller;
}

/// A call's query and body as a person reads them.
pub(crate) fn shown_data(
    query: Option<&BTreeMap<String, String>>,
    body: Option<&serde_json::Value>,
) -> Option<String> {
    let line = |name: &str, json: serde_json::Result<String>| {
        Some(format!(
            "{name}: {}",
            sanitise_for_prompt(&json.ok()?, usize::MAX)
        ))
    };
    let lines: Vec<String> = [
        query
            .filter(|q| !q.is_empty())
            .and_then(|q| line("query", serde_json::to_string(q))),
        body.and_then(|b| line("body", serde_json::to_string(b))),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The first `max` bytes, and whether any were left out.
fn cut(text: &str, max: usize) -> (String, bool) {
    let short = &text[..text.floor_char_boundary(max)];
    (short.to_string(), short.len() < text.len())
}

/// Sends `notifications/cancelled` for an elicitation nobody waits for any
/// more, so the terminal can take its question away.
struct CancelOnDrop(Option<(Peer<RoleServer>, RequestId)>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let Some((peer, id)) = self.0.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let params =
                    CancelledNotificationParam::new(Some(id), Some("no longer needed".to_string()));
                let _ = peer.notify_cancelled(params).await;
            });
        }
    }
}

/// Ask in the agent's terminal. `None`: no person answered.
async fn ask_in_terminal(peer: Peer<RoleServer>, message: String) -> Option<Answer> {
    // No fields: the client shows only its two buttons.
    let params = ElicitRequestParams::FormElicitationParams {
        meta: None,
        message,
        requested_schema: ElicitationSchema::new(BTreeMap::new()),
    };
    let asked = Instant::now();
    let handle = peer
        .send_cancellable_request(
            ServerRequest::ElicitRequest(ElicitRequest::new(params)),
            PeerRequestOptions::no_options(),
        )
        .await
        .ok()?;
    let mut cancel = CancelOnDrop(Some((peer, handle.id.clone())));
    let response = handle.await_response().await;
    cancel.0 = None;
    match response {
        Ok(ClientResult::ElicitResult(result)) => match result.action {
            ElicitationAction::Accept => Some(Answer::Once),
            ElicitationAction::Decline if asked.elapsed() >= PERSON_NEEDS => Some(Answer::Deny),
            _ => None,
        },
        _ => None,
    }
}

/// Asks on behalf of one agent session.
pub(crate) struct AskPerson {
    pub(crate) broker: Arc<Broker>,
    pub(crate) role: String,
    pub(crate) client: Arc<OnceLock<String>>,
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
impl ApprovalTransport for AskPerson {
    async fn request(&self, req: ApprovalRequest) -> Result<ApprovalDecision> {
        let approvals = &self.broker.approvals;
        let caller = CALLER.try_with(Clone::clone).ok();
        // `<secret>`, `<secret>.read` or `<secret>.write`.
        let secret = req.preset.split('.').next().unwrap_or_default();
        let book = self.broker.book();
        let terminal = caller.as_ref().filter(|c| {
            book.role(&self.role).is_some_and(|r| r.terminal)
                && book.secret(secret).is_some_and(|s| !s.always_ask)
                // A yes in the terminal must be a yes to all of it.
                && c.data.as_ref().is_none_or(|d| d.len() <= MAX_TERMINAL_DATA)
                && c.peer
                    .supported_elicitation_modes()
                    .contains(&ElicitationMode::Form)
        });
        let summary = sanitise_for_prompt(&req.summary, MAX_SUMMARY);
        let data = caller.as_ref().and_then(|c| c.data.as_deref());
        let shown = data.map(|d| cut(d, MAX_DATA));
        let data_cut = shown.as_ref().is_some_and(|(_, cut)| *cut);
        // No window for what was not seen whole.
        let window_seconds = req.window_seconds.filter(|_| !data_cut);

        let (reply, mut answer) = oneshot::channel();
        let id = approvals.add(
            &self.role,
            self.client.get().map_or("", String::as_str),
            PendingKind::Call {
                secret: req.preset.clone(),
                summary: summary.clone(),
                data_cut,
                data: shown.map(|(text, _)| text),
                window_seconds,
                expires_at: chrono::Utc::now() + ANSWER_WITHIN,
                in_terminal: terminal.is_some(),
            },
            Reply::Call(reply),
            terminal.is_none_or(|c| c.waited),
        )?;
        let _withdraw = Withdraw(approvals, id);
        // Locked just now: locking denied what was open before this one.
        if self.broker.vault_state() != VaultState::Unlocked {
            return Ok(ApprovalDecision::Denied);
        }

        let message = terminal.map(|c| {
            let data = data.map_or(String::new(), |d| format!("{d}\n"));
            let message = format!(
                "agentkeys: may {} use the secret \"{secret}\"?\n{summary}\n{data}\
                 Accept to allow once, decline to deny.",
                self.role
            );
            (c.peer.clone(), message)
        });
        let decided = async {
            if let Some((peer, message)) = message {
                tokio::select! {
                    biased;
                    // The window was first: the terminal's question goes.
                    decision = &mut answer => return decision.unwrap_or(ApprovalDecision::Denied),
                    said = ask_in_terminal(peer, message) => match said {
                        // `false` here means the window was first after all.
                        Some(said) => {
                            approvals.answer(id, said);
                        }
                        None => approvals.terminal_failed(id),
                    },
                }
            }
            answer.await.unwrap_or(ApprovalDecision::Denied)
        };
        let decision = tokio::time::timeout(ANSWER_WITHIN, decided)
            .await
            .unwrap_or(ApprovalDecision::Timeout);
        Ok(match decision {
            ApprovalDecision::ApprovedForWindow if window_seconds.is_none() => {
                ApprovalDecision::Approved
            }
            other => other,
        })
    }

    fn max_summary_chars(&self) -> usize {
        MAX_SUMMARY
    }
}
