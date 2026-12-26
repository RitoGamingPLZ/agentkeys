//! Questions waiting for the person.
//!
//! The app's window answers them from inside the app's own process. A call
//! question may also be answered in the agent's own terminal, through an MCP
//! elicitation on the session that made the call, when the role allows it.
//! Nothing else reaches a question over the network.

use crate::book::{Grant, SecretEntry, check_name};
use crate::broker::{Broker, Session};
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
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, watch};

/// How long a call waits for an answer. Agents give up on a tool call
/// after a while too, and a late answer runs nothing.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(120);

/// A terminal that answers faster than this was no person: some clients
/// accept or decline by themselves.
const PERSON_NEEDS: Duration = Duration::from_secs(1);

/// The most call questions and access requests open at once for one role.
/// The unlock question has its own place, so it can always be asked.
const MAX_CALLS: usize = 5;
const MAX_ACCESS: usize = 3;
const MAX_ROLES: usize = 3;

/// An access request nobody answered goes after this long.
const ACCESS_LASTS: chrono::TimeDelta = chrono::TimeDelta::hours(24);

/// How long the same role cannot ask for the same secret again, after the
/// first, second, third and every later Deny in a row.
const COOLDOWNS: [u64; 4] = [5, 15, 60, 300];

/// The most characters of a call's summary; mcp-warden refuses a longer one
/// instead of cutting it.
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
    /// The session that asked; `None` for the unlock all sessions share.
    pub session: Option<u64>,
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
        /// What "allow for a while" would cover.
        window_scope: Option<Scope>,
        expires_at: chrono::DateTime<chrono::Utc>,
        /// The agent's terminal is asking this too.
        in_terminal: bool,
    },
    /// The session asks for another role of its project.
    Role {
        /// `project/role`.
        wanted: String,
        reason: String,
        /// What the wanted role may do now.
        grants: BTreeMap<String, Grant>,
        expires_at: chrono::DateTime<chrono::Utc>,
    },
    /// The agent needs a secret or access it does not have.
    Access {
        service: String,
        reason: String,
        url: Option<String>,
        /// A name for the secret, as the agent suggests it.
        name: Option<String>,
        needs: Scope,
        /// How the API expects the secret, as the agent says.
        auth: Option<Auth>,
        /// The header, user name or parameter that goes with `auth`.
        auth_name: Option<String>,
    },
    /// Calls wait for the person to unlock agentkeys.
    Unlock {
        expires_at: chrono::DateTime<chrono::Utc>,
    },
}

impl PendingKind {
    /// The order questions are shown in.
    fn rank(&self) -> u8 {
        match self {
            Self::Unlock { .. } => 0,
            Self::Call { .. } => 1,
            Self::Role { .. } => 2,
            Self::Access { .. } => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Read,
    Change,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    Bearer,
    Header,
    Basic,
    Query,
}

/// The arguments of `request_access`. None of them takes a key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccessRequest {
    pub(crate) service: String,
    pub(crate) reason: String,
    #[serde(default)]
    pub(crate) url: Option<String>,
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[serde(default)]
    pub(crate) needs: Option<Scope>,
    #[serde(default)]
    pub(crate) auth: Option<Auth>,
    #[serde(default)]
    pub(crate) auth_name: Option<String>,
}

/// What came of an access request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    /// The secret was added and the role may use it.
    Granted,
    /// The person says they have seen to it.
    Done,
    Denied,
}

/// The name of a service's cooldown. No secret's name has a ':'.
fn access_key(service: &str) -> String {
    format!("access:{}", service.to_lowercase())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Once,
    /// This and the session's next calls of this kind, for the window.
    Window,
    /// A role only: every session of the asking role gets it from now on.
    Always,
    Deny,
}

/// Where a person answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    App,
    Terminal,
}

/// A decision and, unless agentkeys itself made it, where the person did.
type Decided = (ApprovalDecision, Option<Source>);

/// Whether the role was given and, unless agentkeys itself said no, where
/// the person answered.
pub(crate) type Given = (bool, Option<Source>);

enum Reply {
    /// Every waiting call listens to the one channel; the question stays
    /// when they give up. Dropped: agentkeys took it back.
    Access(watch::Sender<Option<Asked>>),
    Call {
        reply: oneshot::Sender<Decided>,
        /// What the question is about, see [`Broker::ticket`].
        ticket: String,
        session: Weak<Session>,
    },
    Role {
        reply: oneshot::Sender<Given>,
        session: Weak<Session>,
    },
    /// Every waiting call listens to the one channel. `false`: the person
    /// dismissed it. Dropped: agentkeys took the question back.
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

/// Denials in a row, and until when they keep the question from coming back.
#[derive(Clone, Copy)]
struct Cooldown {
    denials: usize,
    until: Instant,
}

/// By role and secret.
#[derive(Default)]
struct Cooldowns(HashMap<(String, String), Cooldown>);

impl Cooldowns {
    fn struck(&mut self, role: &str, secret: &str, now: Instant) {
        let cooldown = self
            .0
            .entry((role.to_string(), secret.to_string()))
            .or_insert(Cooldown {
                denials: 0,
                until: now,
            });
        let seconds = COOLDOWNS[cooldown.denials.min(COOLDOWNS.len() - 1)];
        cooldown.denials += 1;
        cooldown.until = now + Duration::from_secs(seconds);
    }

    /// The seconds left, if the question may not be raised yet.
    fn left(&self, role: &str, secret: &str, now: Instant) -> Option<u64> {
        let cooldown = self.0.get(&(role.to_string(), secret.to_string()))?;
        let left = cooldown.until.checked_duration_since(now)?;
        (!left.is_zero()).then(|| left.as_secs_f64().ceil() as u64)
    }

    /// Start over for `secret`, or for all of `role`'s secrets.
    fn forgive(&mut self, role: &str, secret: Option<&str>) {
        self.0
            .retain(|(r, s), _| r != role || secret.is_some_and(|one| one != s));
    }
}

pub struct Approvals {
    open: Mutex<(u64, BTreeMap<u64, Open>)>,
    cooldowns: Mutex<Cooldowns>,
    /// Bumped whenever the list, the vault or the settings change.
    changed: watch::Sender<u64>,
    /// In tests this clock stands still until they move it: on a slow computer
    /// a denial would end while the test looks at it.
    #[cfg(feature = "test-clock")]
    clock: Mutex<Instant>,
    /// Tests cannot sit out [`ANSWER_WITHIN`].
    #[cfg(feature = "test-clock")]
    access_wait: Mutex<Duration>,
}

impl Default for Approvals {
    fn default() -> Self {
        Self {
            open: Mutex::default(),
            cooldowns: Mutex::default(),
            changed: watch::channel(0).0,
            #[cfg(feature = "test-clock")]
            clock: Mutex::new(Instant::now()),
            #[cfg(feature = "test-clock")]
            access_wait: Mutex::new(ANSWER_WITHIN),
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
    /// Resolves each time anything the app shows may have changed.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// The clock for how fast an answer came and how long a denial holds.
    fn now(&self) -> Instant {
        #[cfg(feature = "test-clock")]
        return *self.clock.lock().unwrap();
        #[cfg(not(feature = "test-clock"))]
        Instant::now()
    }

    /// Let the time [`Approvals::now`] tells pass at once.
    #[cfg(feature = "test-clock")]
    pub fn advance_clock(&self, by: Duration) {
        *self.clock.lock().unwrap() += by;
    }

    /// How long a call waits at an access request.
    pub(crate) fn access_wait(&self) -> Duration {
        #[cfg(feature = "test-clock")]
        return *self.access_wait.lock().unwrap();
        #[cfg(not(feature = "test-clock"))]
        ANSWER_WITHIN
    }

    #[cfg(feature = "test-clock")]
    pub fn set_access_wait(&self, wait: Duration) {
        *self.access_wait.lock().unwrap() = wait;
    }

    /// How many calls wait at an access request.
    #[cfg(feature = "test-clock")]
    pub fn access_waiters(&self, id: u64) -> usize {
        match self.open.lock().unwrap().1.get(&id).map(|o| &o.reply) {
            Some(Reply::Access(answered)) => answered.receiver_count(),
            _ => 0,
        }
    }

    /// How long until the oldest access request is dropped.
    pub(crate) fn next_expiry(&self) -> Option<Duration> {
        let open = self.open.lock().unwrap();
        open.1
            .values()
            .filter(|o| matches!(o.pending.kind, PendingKind::Access { .. }))
            .map(|o| {
                let left = o.pending.asked_at + ACCESS_LASTS - chrono::Utc::now();
                left.to_std().unwrap_or_default()
            })
            .min()
    }

    /// The open questions in the order to show them: unlock, calls, access;
    /// the oldest first within each.
    pub fn list(&self) -> Vec<Pending> {
        self.prune(chrono::Utc::now());
        let open = self.open.lock().unwrap();
        let mut list: Vec<Pending> = open.1.values().map(|o| o.pending.clone()).collect();
        list.sort_by_key(|p| (p.kind.rank(), p.id));
        list
    }

    /// The questions the window should show itself for. The second number
    /// grows when a question has a new reason to be shown.
    pub fn popups(&self) -> Vec<(u64, u32)> {
        self.prune(chrono::Utc::now());
        let open = self.open.lock().unwrap();
        open.1
            .iter()
            .filter_map(|(id, o)| o.popup.map(|n| (*id, n)))
            .collect()
    }

    /// Drop the access requests that are too old at `now`.
    pub(crate) fn prune(&self, now: chrono::DateTime<chrono::Utc>) {
        let pruned = {
            let mut open = self.open.lock().unwrap();
            let before = open.1.len();
            open.1.retain(|_, o| {
                !matches!(o.pending.kind, PendingKind::Access { .. })
                    || now - o.pending.asked_at < ACCESS_LASTS
            });
            open.1.len() != before
        };
        if pruned {
            self.bump();
        }
    }

    /// Answer a question from the app. `false`: it is no longer open
    /// (answered, timed out, or the agent went away), so nothing was
    /// approved. An unlock question can only be denied here: unlocking takes
    /// the password. So can a role question: [`Broker::answer`] gives roles.
    pub fn answer(&self, id: u64, answer: Answer) -> bool {
        self.answer_from(id, answer, Some(Source::App))
    }

    /// `source` is `None` when agentkeys takes the question back itself.
    fn answer_from(&self, id: u64, answer: Answer, source: Option<Source>) -> bool {
        if answer != Answer::Deny && (answer == Answer::Always || self.only_denied(id)) {
            return false;
        }
        let Some(open) = self.take(id) else {
            return false;
        };
        match open.reply {
            Reply::Access(answered) => {
                // With no source, the waiting calls only see the channel go.
                if source.is_some()
                    && let PendingKind::Access { service, .. } = &open.pending.kind
                {
                    let said = if answer == Answer::Deny {
                        self.struck(&open.pending.role, &access_key(service));
                        Asked::Denied
                    } else {
                        Asked::Done
                    };
                    answered.send_replace(Some(said));
                }
                true
            }
            Reply::Call { reply, .. } => {
                let decision = match answer {
                    Answer::Once => ApprovalDecision::Approved,
                    Answer::Window => ApprovalDecision::ApprovedForWindow,
                    // `Always` never comes this far.
                    Answer::Deny | Answer::Always => ApprovalDecision::Denied,
                };
                reply.send((decision, source)).is_ok()
            }
            Reply::Role { reply, .. } => reply.send((false, source)).is_ok(),
            Reply::Unlock { unlocked, .. } => {
                source.is_none() || unlocked.send(Some(false)).is_ok()
            }
        }
    }

    fn only_denied(&self, id: u64) -> bool {
        let open = self.open.lock().unwrap();
        matches!(
            open.1.get(&id).map(|o| &o.reply),
            Some(Reply::Unlock { .. } | Reply::Role { .. })
        )
    }

    /// The session of an open role question.
    pub(crate) fn role_asker(&self, id: u64) -> Option<Weak<Session>> {
        match &self.open.lock().unwrap().1.get(&id)?.reply {
            Reply::Role { session, .. } => Some(session.clone()),
            _ => None,
        }
    }

    /// Take a role question off the list, to say what came of it.
    pub(crate) fn take_role(&self, id: u64) -> Option<oneshot::Sender<Given>> {
        self.role_asker(id)?;
        match self.take(id)?.reply {
            Reply::Role { reply, .. } => Some(reply),
            _ => None,
        }
    }

    fn ids(&self, which: impl Fn(&Open) -> bool) -> Vec<u64> {
        let open = self.open.lock().unwrap();
        open.1
            .values()
            .filter(|o| which(o))
            .map(|o| o.pending.id)
            .collect()
    }

    fn take_back(&self, which: impl Fn(&Open) -> bool) {
        for id in self.ids(which) {
            self.answer_from(id, Answer::Deny, None);
        }
    }

    /// Deny everything open, or everything `role` asked.
    pub fn deny_all(&self, role: Option<&str>) {
        self.take_back(|o| {
            role.is_none_or(|r| {
                r == o.pending.role && !matches!(o.pending.kind, PendingKind::Unlock { .. })
            })
        });
    }

    /// Deny the calls and role requests waiting for an answer, as locking
    /// does.
    pub(crate) fn deny_calls(&self) {
        self.take_back(|o| matches!(o.reply, Reply::Call { .. } | Reply::Role { .. }));
    }

    pub(crate) fn deny_unlock(&self) {
        self.take_back(|o| matches!(o.reply, Reply::Unlock { .. }));
    }

    /// Deny the questions that are no longer about what they show: a call
    /// whose ticket no longer holds (`ticket` of its session and preset now),
    /// and a role whose grants are not what they were.
    pub(crate) fn revoke(
        &self,
        ticket: impl Fn(&Session, &str) -> Option<String>,
        grants: impl Fn(&str) -> Option<BTreeMap<String, Grant>>,
    ) {
        self.take_back(|o| match (&o.reply, &o.pending.kind) {
            (
                Reply::Call {
                    ticket: asked,
                    session,
                    ..
                },
                PendingKind::Call { secret, .. },
            ) => session.upgrade().and_then(|s| ticket(&s, secret)).as_ref() != Some(asked),
            (
                Reply::Role { .. },
                PendingKind::Role {
                    wanted,
                    grants: shown,
                    ..
                },
            ) => grants(wanted).as_ref() != Some(shown),
            _ => false,
        });
    }

    /// The seconds `role` still has to wait before it may ask about `secret`.
    pub(crate) fn cooling(&self, role: &str, secret: &str) -> Option<u64> {
        let cooldowns = self.cooldowns.lock().unwrap();
        cooldowns.left(role, secret, self.now())
    }

    pub(crate) fn struck(&self, role: &str, secret: &str) {
        let mut cooldowns = self.cooldowns.lock().unwrap();
        cooldowns.struck(role, secret, self.now());
    }

    pub(crate) fn forgive(&self, role: &str, secret: Option<&str>) {
        self.cooldowns.lock().unwrap().forgive(role, secret);
    }

    /// Note that an agent lacks access, and listen for what comes of it.
    /// Asking again for the same service keeps the one question.
    pub(crate) fn ask_access(
        &self,
        role: &str,
        session: Option<u64>,
        client: &str,
        wanted: AccessRequest,
    ) -> Result<watch::Receiver<Option<Asked>>> {
        let service = text(&wanted.service, 80);
        if let Some(seconds) = self.cooling(role, &access_key(&service)) {
            return Err(WardenError::Executor(format!(
                "the user did not allow this a moment ago, so agentkeys does not ask again for \
                 {seconds} s; ask the user before you try again"
            )));
        }
        self.prune(chrono::Utc::now());
        let answered = {
            // Looked for and added under one lock: two calls make one question.
            let mut open = self.open.lock().unwrap();
            let known = open
                .1
                .values()
                .find_map(|o| match (&o.reply, &o.pending.kind) {
                    (Reply::Access(answered), PendingKind::Access { service: s, .. })
                        if o.pending.role == role && access_key(s) == access_key(&service) =>
                    {
                        Some(answered.subscribe())
                    }
                    _ => None,
                });
            if let Some(answered) = known {
                return Ok(answered);
            }
            let kind = PendingKind::Access {
                service,
                reason: text(&wanted.reason, 400),
                url: wanted.url.map(|u| text(&u, 200)),
                name: wanted.name.filter(|n| check_name("secret name", n).is_ok()),
                needs: wanted.needs.unwrap_or(Scope::Read),
                auth: wanted.auth,
                auth_name: wanted
                    .auth_name
                    .map(|n| text(&n, 100))
                    .filter(|n| !n.is_empty()),
            };
            let (tx, answered) = watch::channel(None);
            insert(
                &mut open,
                role,
                session,
                client,
                kind,
                Reply::Access(tx),
                true,
            )?;
            answered
        };
        self.bump();
        Ok(answered)
    }

    /// The role and service of an open access request.
    pub(crate) fn access_asker(&self, id: u64) -> Option<(String, String)> {
        let open = self.open.lock().unwrap();
        let pending = &open.1.get(&id)?.pending;
        match &pending.kind {
            PendingKind::Access { service, .. } => Some((pending.role.clone(), service.clone())),
            _ => None,
        }
    }

    /// The request was met: tell the waiting calls.
    pub(crate) fn access_granted(&self, id: u64) {
        let Some((role, service)) = self.access_asker(id) else {
            return;
        };
        self.forgive(&role, Some(&access_key(&service)));
        if let Some(Open {
            reply: Reply::Access(answered),
            ..
        }) = self.take(id)
        {
            answered.send_replace(Some(Asked::Granted));
        }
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
                (self.add(role, None, client, kind, reply, true)?, rx)
            }
        };
        Ok(Waiting {
            approvals: self.clone(),
            id,
            unlocked,
        })
    }

    /// Release every call waiting for an unlock: it happened.
    pub(crate) fn resolve_unlock(&self) {
        for id in self.ids(|o| matches!(o.reply, Reply::Unlock { .. })) {
            if let Some(Open {
                reply: Reply::Unlock { unlocked, .. },
                ..
            }) = self.take(id)
            {
                let _ = unlocked.send(Some(true));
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

    /// Ask for the role `wanted` and wait for the person. `holds` says
    /// whether what the question shows is still so.
    pub(crate) async fn ask_role(
        &self,
        session: &Arc<Session>,
        wanted: &str,
        reason: &str,
        grants: BTreeMap<String, Grant>,
        holds: impl Fn() -> bool,
    ) -> Result<Option<Given>> {
        let (reply, answer) = oneshot::channel();
        let kind = PendingKind::Role {
            wanted: wanted.to_string(),
            reason: text(reason, 400),
            grants,
            expires_at: chrono::Utc::now() + ANSWER_WITHIN,
        };
        let id = self.add(
            &session.role,
            Some(session.id),
            session.client.get().map_or("", String::as_str),
            kind,
            Reply::Role {
                reply,
                session: Arc::downgrade(session),
            },
            true,
        )?;
        let _withdraw = Withdraw(self, id);
        // Locked or changed just now: that denied what was open before this
        // question was.
        if !holds() {
            return Ok(Some((false, None)));
        }
        Ok(tokio::time::timeout(ANSWER_WITHIN, answer)
            .await
            .ok()
            .map(|said| said.unwrap_or((false, None))))
    }

    fn add(
        &self,
        role: &str,
        session: Option<u64>,
        client: &str,
        kind: PendingKind,
        reply: Reply,
        popup: bool,
    ) -> Result<u64> {
        let id = insert(
            &mut self.open.lock().unwrap(),
            role,
            session,
            client,
            kind,
            reply,
            popup,
        )?;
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

/// Put a question on the list, unless the role has too many of its kind.
fn insert(
    open: &mut (u64, BTreeMap<u64, Open>),
    role: &str,
    session: Option<u64>,
    client: &str,
    kind: PendingKind,
    reply: Reply,
    popup: bool,
) -> Result<u64> {
    let most = match kind {
        PendingKind::Call { .. } => Some(MAX_CALLS),
        PendingKind::Access { .. } => Some(MAX_ACCESS),
        PendingKind::Role { .. } => Some(MAX_ROLES),
        PendingKind::Unlock { .. } => None,
    };
    // Never the same request twice on the screen.
    if let PendingKind::Role { wanted, .. } = &kind
        && open.1.values().any(|o| {
            o.pending.session == session
                && matches!(&o.pending.kind, PendingKind::Role { wanted: w, .. } if w == wanted)
        })
    {
        return Err(WardenError::Executor(
            "this session already asks for this role; wait for the user's answer".into(),
        ));
    }
    let same = open
        .1
        .values()
        .filter(|o| o.pending.role == role && o.pending.kind.rank() == kind.rank())
        .count();
    if most.is_some_and(|most| same >= most) {
        return Err(WardenError::Executor(
            "too many questions of this role are already waiting for the user".into(),
        ));
    }
    open.0 += 1;
    let id = open.0;
    let pending = Pending {
        id,
        role: role.to_string(),
        client: sanitised_client(client),
        session,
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
    Ok(id)
}

/// An "allow for a while" of one session and preset. It holds only for what
/// was approved (`ticket`), until the broker's next lock, pause, reset or
/// change (`epoch`), and until both clocks say so: the wall clock also
/// counts the time the computer slept, the monotonic one does not move when
/// someone turns the clock back.
pub(crate) struct Window {
    ticket: String,
    epoch: u64,
    until_wall: chrono::DateTime<chrono::Utc>,
    until_mono: Instant,
}

impl Window {
    fn live(&self, wall: chrono::DateTime<chrono::Utc>, mono: Instant) -> bool {
        wall < self.until_wall && mono < self.until_mono
    }
}

/// A session's windows, by preset name, each with the audit event of the
/// approval that opened it.
pub(crate) type Windows = Arc<Mutex<HashMap<String, (Window, i64)>>>;

/// What the audit log learns about a call beyond mcp-warden's decision.
#[derive(Default)]
pub(crate) struct Note {
    pub(crate) answered: Option<Source>,
    pub(crate) window: Option<Windowed>,
}

pub(crate) enum Windowed {
    /// The call ran in the window this approval event opened.
    Reused(i64),
    /// This call's approval opens a window.
    Opens(Windows, String, Window),
}

/// What the transport and the stores need to know about the tool call, which
/// mcp-warden's requests do not carry. Set around the call, in the task that
/// handles it.
#[derive(Clone)]
pub(crate) struct Caller {
    pub(crate) peer: Peer<RoleServer>,
    /// The query and body of the call, as shown. In memory only.
    pub(crate) data: Option<String>,
    /// The call has a body.
    pub(crate) has_body: bool,
    /// The person just unlocked for this call, so they are at the app.
    pub(crate) waited: bool,
    /// The preset asked for, and what it was when the call arrived.
    pub(crate) preset: String,
    pub(crate) ticket: Option<String>,
    pub(crate) note: Arc<Mutex<Note>>,
}

tokio::task_local! {
    pub(crate) static CALLER: Caller;
}

/// An agent's text as one line of a question.
fn text(s: &str, max: usize) -> String {
    let lines = s.replace(['\n', '\r', '\t'], " ");
    sanitise_for_prompt(&visible(&lines), max)
}

/// The agent program's name as it is shown.
pub(crate) fn sanitised_client(client: &str) -> String {
    sanitise_for_prompt(&visible(client), 100)
}

/// Write out the characters a person cannot see: controls (also DEL and C1),
/// every space but the plain one, and what renders as nothing.
/// `sanitise_for_prompt` does the rest (bidi and other format characters)
/// and would drop controls without a trace.
fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let unseen = c != ' ' && (c.is_control() || c.is_whitespace())
            || matches!(
                c,
                '\u{034F}'
                    | '\u{17B4}'..='\u{17B5}'
                    | '\u{180B}'..='\u{180F}'
                    | '\u{2065}'
                    | '\u{2800}'
                    | '\u{E000}'..='\u{F8FF}'
                    | '\u{FE00}'..='\u{FE0F}'
                    | '\u{FFF0}'..='\u{FFF8}'
                    | '\u{E0000}'..='\u{E0FFF}'
            );
        if unseen {
            out.push_str(&format!("\\u{{{:04X}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// A call's query and body as a person reads them.
pub(crate) fn shown_data(
    query: Option<&BTreeMap<String, String>>,
    body: Option<&serde_json::Value>,
) -> Option<String> {
    let line = |name: &str, json: serde_json::Result<String>| {
        Some(format!(
            "{name}: {}",
            sanitise_for_prompt(&visible(&json.ok()?), usize::MAX)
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

/// What the question shows as the data sent: how the secret's settings send
/// it, then the call's own query and body. It comes first, so that it is
/// seen even when the rest is cut.
fn with_settings(
    entry: Option<&SecretEntry>,
    has_body: bool,
    data: Option<&str>,
) -> Option<String> {
    let mut lines = Vec::new();
    if let Some(entry) = entry {
        if entry.form && has_body {
            lines.push("Sent as form data".to_string());
        }
        for (name, value) in &entry.headers {
            lines.push(format!("header: {name}: {value}"));
        }
    }
    lines.extend(data.map(str::to_string));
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
async fn ask_in_terminal(
    approvals: &Approvals,
    peer: Peer<RoleServer>,
    message: String,
) -> Option<Answer> {
    // No fields: the client shows only its two buttons.
    let params = ElicitRequestParams::FormElicitationParams {
        meta: None,
        message,
        requested_schema: ElicitationSchema::new(BTreeMap::new()),
    };
    let asked = approvals.now();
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
        Ok(ClientResult::ElicitResult(result)) if approvals.now() - asked >= PERSON_NEEDS => {
            match result.action {
                ElicitationAction::Accept => Some(Answer::Once),
                ElicitationAction::Decline => Some(Answer::Deny),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Asks on behalf of one agent session.
pub(crate) struct AskPerson {
    pub(crate) broker: Arc<Broker>,
    pub(crate) session: Arc<Session>,
    pub(crate) windows: Windows,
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
        let Ok(caller) = CALLER.try_with(Clone::clone) else {
            return Ok(ApprovalDecision::Denied);
        };
        let session = &self.session;
        let role = session.role.as_str();
        // Also for a call that waited behind another one: nothing may have
        // changed since it arrived.
        let now = || {
            self.broker
                .ticket(session, &req.preset)
                .filter(|_| self.broker.vault_state() == VaultState::Unlocked)
        };
        // Read before the ticket: a change in between ends the window.
        let epoch = self.broker.epoch_of(session);
        let Some(ticket) = now().filter(|t| Some(t) == caller.ticket.as_ref()) else {
            return Ok(ApprovalDecision::Denied);
        };
        let reused = self
            .windows
            .lock()
            .unwrap()
            .get(&req.preset)
            .filter(|(w, _)| {
                w.ticket == ticket && w.epoch == epoch && w.live(chrono::Utc::now(), Instant::now())
            })
            .map(|(_, event)| *event);
        if let Some(event) = reused {
            caller.note.lock().unwrap().window = Some(Windowed::Reused(event));
            return Ok(ApprovalDecision::Approved);
        }

        // `<secret>`, `<secret>.read` or `<secret>.write`.
        let (secret, scope) = match req.preset.split_once('.') {
            Some((s, "read")) => (s, Some(Scope::Read)),
            Some((s, _)) => (s, Some(Scope::Change)),
            None => (req.preset.as_str(), None),
        };
        if let Some(seconds) = approvals.cooling(role, secret) {
            return Err(WardenError::Executor(format!(
                "the user did not allow this a moment ago, so agentkeys does not ask again for \
                 {seconds} s; ask the user before you try again"
            )));
        }
        let book = self.broker.book();
        let data = with_settings(book.secret(secret), caller.has_body, caller.data.as_deref());
        let terminal = Some(&caller).filter(|c| {
            self.broker.terminal_allowed(session)
                && book.secret(secret).is_some_and(|s| !s.always_ask)
                // A yes in the terminal must be a yes to all of it.
                && data.as_ref().is_none_or(|d| d.len() <= MAX_TERMINAL_DATA)
                && c.peer
                    .supported_elicitation_modes()
                    .contains(&ElicitationMode::Form)
        });
        let summary = sanitise_for_prompt(&visible(&req.summary), usize::MAX);
        let shown = data.as_deref().map(|d| cut(d, MAX_DATA));
        let data_cut = shown.as_ref().is_some_and(|(_, cut)| *cut);
        // No window for what was not seen whole.
        let window_seconds = req.window_seconds.filter(|_| !data_cut);
        let window = window_seconds.map(|seconds| {
            let lasts = Duration::from_secs(seconds);
            Window {
                ticket: ticket.clone(),
                epoch,
                until_wall: chrono::Utc::now() + lasts,
                until_mono: Instant::now() + lasts,
            }
        });

        let (reply, mut answer) = oneshot::channel();
        let id = approvals.add(
            role,
            Some(session.id),
            session.client.get().map_or("", String::as_str),
            PendingKind::Call {
                secret: req.preset.clone(),
                summary: summary.clone(),
                data_cut,
                data: shown.map(|(text, _)| text),
                window_seconds,
                window_scope: scope.filter(|_| window_seconds.is_some()),
                expires_at: chrono::Utc::now() + ANSWER_WITHIN,
                in_terminal: terminal.is_some(),
            },
            Reply::Call {
                reply,
                ticket: ticket.clone(),
                session: Arc::downgrade(session),
            },
            terminal.is_none_or(|c| c.waited),
        )?;
        let _withdraw = Withdraw(approvals, id);
        // Locked or changed just now: that denied what was open before this
        // question was.
        if now().as_ref() != Some(&ticket) {
            return Ok(ApprovalDecision::Denied);
        }

        let message = terminal.map(|c| {
            let data = data.as_ref().map_or(String::new(), |d| format!("{d}\n"));
            let message = format!(
                "agentkeys: may {role} use the secret \"{secret}\"?\n{summary}\n{data}\
                 Accept to allow once, decline to deny."
            );
            (c.peer.clone(), message)
        });
        let taken_back =
            |d: std::result::Result<Decided, _>| d.unwrap_or((ApprovalDecision::Denied, None));
        let decided = async {
            if let Some((peer, message)) = message {
                tokio::select! {
                    biased;
                    // The window was first: the terminal's question goes.
                    decision = &mut answer => return taken_back(decision),
                    said = ask_in_terminal(approvals, peer, message) => match said {
                        // `false` here means the window was first after all.
                        Some(said) => {
                            approvals.answer_from(id, said, Some(Source::Terminal));
                        }
                        None => approvals.terminal_failed(id),
                    },
                }
            }
            taken_back(answer.await)
        };
        let (decision, source) = tokio::time::timeout(ANSWER_WITHIN, decided)
            .await
            .unwrap_or((ApprovalDecision::Timeout, None));
        caller.note.lock().unwrap().answered = source;
        match decision {
            ApprovalDecision::Approved | ApprovalDecision::ApprovedForWindow => {
                approvals.forgive(role, Some(secret));
                // Answered after a change: allows this call at most.
                let unchanged =
                    self.broker.epoch_of(session) == epoch && now().as_ref() == Some(&ticket);
                if decision == ApprovalDecision::ApprovedForWindow
                    && unchanged
                    && let Some(window) = window
                {
                    caller.note.lock().unwrap().window = Some(Windowed::Opens(
                        self.windows.clone(),
                        req.preset.clone(),
                        window,
                    ));
                }
                // Never `ApprovedForWindow`: the windows are kept here.
                Ok(ApprovalDecision::Approved)
            }
            ApprovalDecision::Denied if source.is_none() => Ok(ApprovalDecision::Denied),
            refused => {
                approvals.struck(role, secret);
                Ok(refused)
            }
        }
    }

    fn max_summary_chars(&self) -> usize {
        MAX_SUMMARY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_denial_in_a_row_waits_longer() {
        let mut c = Cooldowns::default();
        let mut now = Instant::now();
        for wait in [5, 15, 60, 300, 300] {
            c.struck("shop/builder", "github", now);
            assert_eq!(c.left("shop/builder", "github", now), Some(wait));
            assert_eq!(c.left("shop/builder", "other", now), None);
            now += Duration::from_secs(wait);
            assert_eq!(c.left("shop/builder", "github", now), None);
        }
        c.struck("shop/builder", "github", now);
        c.forgive("shop/builder", Some("github"));
        assert_eq!(c.left("shop/builder", "github", now), None);
        c.struck("shop/builder", "github", now);
        assert_eq!(c.left("shop/builder", "github", now), Some(5));
        c.forgive("shop/builder", None);
        assert_eq!(c.left("shop/builder", "github", now), None);
    }

    #[test]
    fn roles_have_their_own_limits_and_old_access_requests_go() {
        let approvals = Arc::new(Approvals::default());
        let ask = |role: &str, service: &str| {
            let wanted = serde_json::json!({ "service": service, "reason": "because" });
            let wanted = serde_json::from_value(wanted).unwrap();
            approvals.ask_access(role, None, "c", wanted)
        };
        for service in ["a", "b", "c"] {
            ask("shop/builder", service).unwrap();
        }
        assert!(ask("shop/builder", "d").is_err());
        ask("shop/reviewer", "d").unwrap();
        // However full, an unlock can be asked.
        let _waiting = approvals.join_unlock("shop/builder", "c").unwrap();
        let list = approvals.list();
        assert!(matches!(list[0].kind, PendingKind::Unlock { .. }));
        assert!(list[1].id < list[2].id);

        approvals.prune(chrono::Utc::now() + chrono::TimeDelta::hours(23));
        assert_eq!(approvals.list().len(), 5);
        approvals.prune(chrono::Utc::now() + chrono::TimeDelta::hours(25));
        assert_eq!(approvals.list().len(), 1);
    }

    #[test]
    fn either_clock_ends_a_window() {
        let (wall, mono) = (chrono::Utc::now(), Instant::now());
        let second = Duration::from_secs(1);
        let window = Window {
            ticket: String::new(),
            epoch: 0,
            until_wall: wall + second,
            until_mono: mono + second,
        };
        assert!(window.live(wall, mono));
        assert!(!window.live(wall + second, mono));
        assert!(!window.live(wall, mono + second));
    }

    #[test]
    fn what_cannot_be_seen_is_written_out() {
        let body =
            serde_json::json!({ "a": "x\u{7f}\u{85}\u{9b}\u{a0}\u{3000}\u{fe0f}\u{34f}y z" });
        let shown = shown_data(None, Some(&body)).unwrap();
        for code in ["007F", "0085", "009B", "00A0", "3000", "FE0F", "034F"] {
            assert!(shown.contains(&format!("\\u{{{code}}}")), "{code}: {shown}");
        }
        assert!(shown.ends_with("y z\"}"), "{shown}");
    }
}
