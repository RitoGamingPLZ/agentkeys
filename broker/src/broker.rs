//! The one owner of the secrets, the roles and the questions.

use crate::approvals::{ANSWER_WITHIN, Answer, Approvals, PendingKind, Source, sanitised_client};
use crate::book::{Book, Grant, Role, SecretEntry, role_id};
use crate::vault::{Kdf, Vault, VaultState};
use base64::Engine;
use mcp_warden_core::audit::sqlite_sink::LocalSqlite;
use mcp_warden_core::audit::{AuditEvent, AuditSink};
use mcp_warden_core::config::Preset;
use mcp_warden_core::error::{Result, WardenError};
use mcp_warden_core::keychain::KeychainStore;
use mcp_warden_core::presets::PresetSource;
use mcp_warden_core::secret::Secret;
use mcp_warden_core::stamp::{self, Confirmation, Scope};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::Duration;
use zeroize::Zeroizing;

const FILE: &str = "agentkeys.toml";
const STAMP: &str = "stamp/agentkeys";
/// Present while the person has paused all agents, so a restart keeps it.
const PAUSED: &str = "paused";
/// Present after another program had the server's port, until the person
/// dismissed the warning.
const PORT_TAKEN: &str = "port-taken";
/// Where each question of the audit log was answered: `<event> <app|terminal>`
/// lines. Beside the log, so that mcp-warden's records stay as they are.
const ANSWERS: &str = "answered";
/// Above this size the file is cut to its newest lines, which still cover
/// every question of the activity list.
const ANSWERS_BYTES: u64 = 16 * 1024;
const ANSWERS_KEPT: usize = 500;
/// The longest sleep while a deadline is ahead: a timer does not run while
/// the computer sleeps, and the clock can be set.
const RECHECK: Duration = Duration::from_secs(30);
/// The settings as they were when the person reset the password here.
const RESET: &str = "vault/reset";
/// How long unlocking may be chosen to last, and what it lasts if nothing
/// was chosen.
pub const UNLOCK_MINUTES: [u32; 4] = [60, 480, 1440, 7200];
const DEFAULT_UNLOCK_MINUTES: u32 = 1440;

/// What a lock of the broker says when a thread panicked while holding it.
const POISONED: &str = "broker lock poisoned";

pub struct Broker {
    dir: PathBuf,
    scope: Scope,
    /// The OS store, seen through the vault.
    kc: Arc<dyn KeychainStore>,
    vault: Arc<Vault>,
    /// Grows with every lock, pause, reset and change: approval windows of
    /// an earlier one do not count.
    epoch: AtomicU64,
    pub approvals: Arc<Approvals>,
    book: RwLock<Book>,
    /// The settings file as `book` was read from it or saved to it.
    raw: RwLock<String>,
    /// Held over every change, from reading the book to saving it.
    changing: Mutex<()>,
    paused: AtomicBool,
    /// The file is not what this app last saved. Agents get nothing until
    /// the person accepts it.
    changed_outside: AtomicBool,
    /// Whether a value is stored, by entry name, so that the screens do not
    /// ask the credential store again and again. Forgotten on every change.
    stored: Mutex<HashMap<String, bool>>,
    /// Held over a write of the `answered` file.
    noting: Mutex<()>,
    /// The open agent sessions. One is gone when its server is dropped.
    sessions: Mutex<Vec<Weak<Session>>>,
    opened: AtomicU64,
}

/// One agent session: the role of its token, and what the person gave it on
/// top of that.
pub(crate) struct Session {
    pub(crate) id: u64,
    /// The default role, `project/role`.
    pub(crate) role: String,
    pub(crate) token_hash: String,
    pub(crate) client: Arc<OnceLock<String>>,
    /// The extra roles, by id. In memory only.
    extra: Mutex<Vec<String>>,
    /// Grows when an extra role is taken away.
    taken: AtomicU64,
    opened_at: chrono::DateTime<chrono::Utc>,
    used_at: Mutex<chrono::DateTime<chrono::Utc>>,
    approvals: Arc<Approvals>,
}

impl Session {
    pub(crate) fn touch(&self) {
        *self.used_at.lock().expect(POISONED) = chrono::Utc::now();
    }

    /// Drop the extra roles `keep` says no to. `true`: some were.
    fn retain(&self, keep: impl Fn(&String) -> bool) -> bool {
        let mut extra = self.extra.lock().expect(POISONED);
        let before = extra.len();
        extra.retain(keep);
        let taken = extra.len() != before;
        if taken {
            self.taken.fetch_add(1, Ordering::SeqCst);
        }
        taken
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Only one that was listed.
        if self.client.get().is_some() {
            self.approvals.bump();
        }
    }
}

/// An open session, as the app lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionInfo {
    pub id: u64,
    /// `project/role`.
    pub role: String,
    pub client: String,
    /// The extra roles, `project/role`.
    pub extra: Vec<String>,
    pub opened_at: chrono::DateTime<chrono::Utc>,
    pub used_at: chrono::DateTime<chrono::Utc>,
}

/// Never the book, the settings or the vault's keys.
impl std::fmt::Debug for Broker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Not `Broker::vault_state`, which may lock, and nothing that waits.
        let vault = self.vault.state_now();
        let vault: &dyn std::fmt::Debug = match &vault {
            Some(state) => state,
            None => &"<locked>",
        };
        f.debug_struct("Broker")
            .field("dir", &self.dir)
            .field("paused", &self.paused())
            .field("changed_outside", &self.changed_outside())
            .field("vault_state", vault)
            .finish_non_exhaustive()
    }
}

impl Broker {
    /// Open the data in `dir`. An unreadable file is an error, never an
    /// empty start that the next save would put in its place.
    ///
    /// # Errors
    ///
    /// The folder, the settings file or the credential store cannot be read,
    /// or the file is not valid.
    pub fn open(dir: &Path, kc: Arc<dyn KeychainStore>) -> Result<Self> {
        Self::open_with(dir, kc, Kdf::default())
    }

    /// [`Broker::open`] with another password cost, for tests.
    ///
    /// # Errors
    ///
    /// As [`Broker::open`].
    pub fn open_with(dir: &Path, kc: Arc<dyn KeychainStore>, kdf: Kdf) -> Result<Self> {
        mcp_warden::fsutil::ensure_private_dir(dir).map_err(WardenError::Io)?;
        let scope = Scope::of(dir, None).map_err(WardenError::Io)?;
        let raw = match std::fs::read_to_string(dir.join(FILE)) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(WardenError::Io(e)),
        };
        let vault = Arc::new(Vault::new(kc, kdf)?);
        let kc: Arc<dyn KeychainStore> = vault.clone();
        let book: Book = toml::from_str(&raw)
            .map_err(|e| WardenError::Config(format!("{}: {e}", dir.join(FILE).display())))?;
        let ours = match stamp::check(kc.as_ref(), STAMP, &sha256(raw.as_bytes()), &scope)? {
            Confirmation::Confirmed => true,
            // A first start: nothing was ever saved, and nothing is there.
            Confirmation::Missing => raw.is_empty(),
            Confirmation::Changed => false,
        };
        Ok(Self {
            dir: dir.to_path_buf(),
            scope,
            kc,
            vault,
            epoch: AtomicU64::new(0),
            approvals: Arc::default(),
            book: RwLock::new(book),
            raw: RwLock::new(raw),
            changing: Mutex::new(()),
            paused: AtomicBool::new(dir.join(PAUSED).exists()),
            changed_outside: AtomicBool::new(!ours),
            stored: Mutex::default(),
            noting: Mutex::default(),
            sessions: Mutex::default(),
            opened: AtomicU64::new(0),
        })
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[must_use]
    pub fn keychain(&self) -> Arc<dyn KeychainStore> {
        self.kc.clone()
    }

    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    #[must_use]
    pub fn book(&self) -> Book {
        self.book.read().expect(POISONED).clone()
    }

    #[must_use]
    pub fn changed_outside(&self) -> bool {
        self.changed_outside.load(Ordering::SeqCst)
    }

    /// The person looked at what the changed file says and accepts it.
    /// Every role gets a token nobody has, as whoever changed the file may
    /// have put their own in; returns the roles to connect again.
    ///
    /// # Errors
    ///
    /// agentkeys is locked, the settings are not valid, or they cannot be
    /// saved.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    pub fn accept_outside_change(&self) -> Result<Vec<String>> {
        let _changing = self.changing.lock().expect(POISONED);
        self.require_unlocked()?;
        if !self.changed_outside() {
            return Ok(vec![]);
        }
        let mut book = self.book();
        for role in &mut book.role {
            role.token_sha256 = unknown_token_hash()?;
        }
        let roles = book.role.iter().map(Role::id).collect();
        book.validate(&Present)?;
        self.save(book)?;
        self.clear_extras();
        self.changed_outside.store(false, Ordering::SeqCst);
        self.finish_password_change();
        self.notify();
        Ok(roles)
    }

    #[must_use]
    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Stop every agent at once, and deny what is waiting.
    ///
    /// # Errors
    ///
    /// The marker file cannot be written or removed, or agentkeys is locked
    /// when resuming.
    pub fn set_paused(&self, paused: bool) -> Result<()> {
        let marker = self.dir.join(PAUSED);
        if paused {
            // Pause first: it must hold even if the marker cannot be written.
            self.paused.store(true, Ordering::SeqCst);
            self.epoch.fetch_add(1, Ordering::SeqCst);
            self.clear_extras();
            self.approvals.deny_all(None);
            self.notify();
            return std::fs::write(marker, "").map_err(WardenError::Io);
        }
        self.require_unlocked()?;
        match std::fs::remove_file(marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(WardenError::Io(e)),
            _ => self.paused.store(false, Ordering::SeqCst),
        }
        self.notify();
        Ok(())
    }

    /// Say that something the windows or the tray show may be different.
    /// Every change does this itself.
    pub fn notify(&self) {
        self.approvals.bump();
    }

    /// Whether agents get anything at all right now.
    #[must_use]
    pub fn serving(&self) -> bool {
        !self.paused() && !self.changed_outside()
    }

    /// Whether the vault is new, locked or open. Locks it first if its time
    /// is over.
    #[must_use]
    pub fn vault_state(&self) -> VaultState {
        self.expire();
        self.vault.state()
    }

    #[must_use]
    pub fn unlocked_until(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        self.vault.unlocked_until()
    }

    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    #[must_use]
    pub fn unlock_minutes(&self) -> u32 {
        let chosen = self.book.read().expect(POISONED).unlock_minutes;
        chosen
            .filter(|m| UNLOCK_MINUTES.contains(m))
            .unwrap_or(DEFAULT_UNLOCK_MINUTES)
    }

    /// Whether to look for new releases in the background.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    #[must_use]
    pub fn check_updates(&self) -> bool {
        !self.book.read().expect(POISONED).no_update_check
    }

    fn unlock_time(&self) -> Duration {
        Duration::from_secs(u64::from(self.unlock_minutes()) * 60)
    }

    /// Set the first password; the vault is then open.
    ///
    /// # Errors
    ///
    /// A password is already set, the new one is too weak, or the credential
    /// store fails.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    pub fn create_vault(&self, password: &Secret) -> Result<()> {
        let _changing = self.changing.lock().expect(POISONED);
        let settings = self.raw.read().expect(POISONED).clone();
        let reset = self.kc.get(RESET)?;
        let after_reset = reset.is_some_and(|r| r.expose() == sha256(settings.as_bytes()));
        self.vault.create(password, self.unlock_time())?;
        // Settings without a password, and not left by a reset here: someone
        // else may have made them, or removed the password.
        if !settings.is_empty() && !after_reset {
            self.changed_outside.store(true, Ordering::SeqCst);
        }
        // Changed settings are not signed: accepting them does that.
        if !self.changed_outside() {
            let signature = self.vault.sign(settings.as_bytes())?;
            self.vault.keep_signature(signature)?;
        }
        self.kc.delete(RESET)?;
        self.unlocked();
        Ok(())
    }

    /// Unlock, and find out whether the settings are the ones this app
    /// saved: the stamp alone could be forged by whoever writes the store.
    ///
    /// # Errors
    ///
    /// The password is wrong, or the credential store fails.
    pub fn unlock(&self, password: &Secret) -> Result<()> {
        self.unlock_for(password, self.unlock_time())?;
        // Not a time an outside change chose.
        if self.changed_outside() {
            let usual = Duration::from_secs(u64::from(DEFAULT_UNLOCK_MINUTES) * 60);
            self.vault.set_lifetime(self.unlock_time().min(usual));
        }
        Ok(())
    }

    /// [`Broker::unlock`] for another length of time, for tests.
    ///
    /// # Errors
    ///
    /// As [`Broker::unlock`].
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    pub fn unlock_for(&self, password: &Secret, lasts: Duration) -> Result<()> {
        // An unlock that ran out and was not locked yet ends what it gave.
        if self.vault.state() != VaultState::Unlocked {
            self.expire();
            self.clear_extras();
        }
        let _changing = self.changing.lock().expect(POISONED);
        let settings = self.raw.read().expect(POISONED).clone();
        self.vault
            .unlock(password, lasts, settings.as_bytes(), |ours| {
                if !ours {
                    self.changed_outside.store(true, Ordering::SeqCst);
                }
            })?;
        self.finish_password_change();
        self.unlocked();
        Ok(())
    }

    /// The entries that hold the secrets' values.
    fn entries(&self) -> Vec<String> {
        let book = self.book.read().expect(POISONED);
        book.secret.iter().map(SecretEntry::keychain_name).collect()
    }

    /// Go on with a password change that was cut short. Not on settings
    /// changed outside: they may not name every value.
    fn finish_password_change(&self) {
        if self.changed_outside() {
            return;
        }
        let settings = self.raw.read().expect(POISONED).clone();
        if let Err(e) = self
            .vault
            .finish_change(&self.entries(), settings.as_bytes())
        {
            tracing::warn!("could not finish the change of password yet: {e}");
        }
    }

    /// Whether the value of `secret` is stored under its present settings.
    /// `false` after a reset, or after its settings were changed outside. An
    /// error: the credential store did not say.
    ///
    /// # Errors
    ///
    /// The credential store fails.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    pub fn has_value(&self, secret: &SecretEntry) -> Result<bool> {
        let name = secret.keychain_name();
        // Held while the store is read, so that a change forgets it after.
        let mut stored = self.stored.lock().expect(POISONED);
        if let Some(has) = stored.get(&name) {
            return Ok(*has);
        }
        let has = self.vault.has(&name)?;
        stored.insert(name, has);
        Ok(has)
    }

    fn forget_stored(&self) {
        self.stored.lock().expect(POISONED).clear();
    }

    fn unlocked(&self) {
        self.forget_stored();
        self.approvals.resolve_unlock();
        self.notify();
    }

    /// Forget the vault key, deny the calls that wait for an answer, end the
    /// approval windows and take back the sessions' extra roles.
    pub fn lock(&self) {
        let was_open = self.vault.lock();
        if was_open {
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
        // After the vault is closed: none is added behind this.
        let cleared = self.clear_extras();
        if was_open {
            self.approvals.deny_calls();
        }
        if was_open || cleared {
            self.approvals.bump();
        }
    }

    fn expire(&self) {
        if self.vault.expired() {
            self.lock();
        }
    }

    /// Lock at the deadline, and drop old access requests, also when nothing
    /// else is happening. With neither ahead it sleeps until something
    /// changes.
    pub async fn watch_expiry(self: Arc<Self>) {
        let mut changed = self.approvals.subscribe();
        loop {
            self.expire();
            // So that the tray and the windows hear of an expired request.
            self.approvals.prune(chrono::Utc::now());
            let due = [self.vault.remaining(), self.approvals.next_expiry()]
                .into_iter()
                .flatten()
                .min();
            let ended = match due {
                None => changed.changed().await.is_err(),
                Some(due) => {
                    let due = due.clamp(Duration::from_millis(10), RECHECK);
                    tokio::time::timeout(due, changed.changed())
                        .await
                        .is_ok_and(|seen| seen.is_err())
                }
            };
            if ended {
                return;
            }
        }
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// What a call of `session` to `preset` would be allowed to do right
    /// now: the preset and the role's token, hashed. `None`: nothing. An
    /// approval holds only as long as this stays the same.
    pub(crate) fn ticket(&self, session: &Session, preset: &str) -> Option<String> {
        let presets = self.session_presets(session).ok()?;
        let preset = presets.iter().find(|p| p.name == preset)?;
        let preset = serde_json::to_string(preset).ok()?;
        Some(format!("{} {preset}", session.token_hash))
    }

    /// What `session` may do right now. An error or nothing: no access.
    pub(crate) fn session_presets(&self, session: &Session) -> Result<Vec<Preset>> {
        if !self.serving() {
            return Ok(vec![]);
        }
        let extra = self.extras(session);
        let book = self.book.read().expect(POISONED);
        let merged = book
            .role(&session.role)
            .filter(|r| r.token_sha256 == session.token_hash)
            .and_then(|r| book.merged(r, &extra));
        match merged {
            Some(role) => book.presets(&role),
            None => Ok(vec![]),
        }
    }

    /// The extra roles that count: none once the unlock is over, even before
    /// the lock that drops them.
    pub(crate) fn extras(&self, session: &Session) -> Vec<String> {
        if self.vault.state() != VaultState::Unlocked {
            return vec![];
        }
        session.extra.lock().expect(POISONED).clone()
    }

    /// A window of `session` holds while this stays the same.
    pub(crate) fn epoch_of(&self, session: &Session) -> u64 {
        self.epoch() + session.taken.load(Ordering::SeqCst)
    }

    /// Whether a question of `session` may be answered in its terminal: every
    /// role it has must allow that.
    pub(crate) fn terminal_allowed(&self, session: &Session) -> bool {
        let extra = self.extras(session);
        let book = self.book.read().expect(POISONED);
        book.role(&session.role).is_some_and(|role| {
            let also = role.also.iter().map(|name| role_id(&role.project, name));
            role.terminal
                && also
                    .chain(extra)
                    .all(|id| book.role(&id).is_some_and(|r| r.terminal))
        })
    }

    /// The role and its extra roles, as the audit log names a session.
    pub(crate) fn session_label(&self, session: &Session) -> String {
        let mut label = session.role.clone();
        for id in self.extras(session) {
            label.push('+');
            label.push_str(id.rsplit('/').next().unwrap_or_default());
        }
        label
    }

    pub(crate) fn new_session(&self, role: &str, token_hash: &str) -> Arc<Session> {
        let now = chrono::Utc::now();
        let session = Arc::new(Session {
            id: self.opened.fetch_add(1, Ordering::SeqCst) + 1,
            role: role.to_string(),
            token_hash: token_hash.to_string(),
            client: Arc::default(),
            extra: Mutex::default(),
            taken: AtomicU64::new(0),
            opened_at: now,
            used_at: Mutex::new(now),
            approvals: self.approvals.clone(),
        });
        let mut sessions = self.sessions.lock().expect(POISONED);
        sessions.retain(|s| s.strong_count() > 0);
        sessions.push(Arc::downgrade(&session));
        session
    }

    /// The sessions that are still there. The registry is not locked any
    /// more when one of them is dropped.
    fn live(&self) -> Vec<Arc<Session>> {
        let sessions = self.sessions.lock().expect(POISONED);
        sessions.iter().filter_map(Weak::upgrade).collect()
    }

    /// The sessions and extra roles held in memory, whatever shows them.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    #[cfg(feature = "test-clock")]
    pub fn held(&self) -> (usize, usize) {
        let live = self.live();
        let extras = live
            .iter()
            .map(|s| s.extra.lock().expect(POISONED).len())
            .sum();
        (live.len(), extras)
    }

    /// The open sessions of agents that have said who they are and whose
    /// token still works. None while locked.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    #[must_use]
    pub fn sessions(&self) -> Vec<SessionInfo> {
        if self.vault_state() != VaultState::Unlocked {
            return vec![];
        }
        let live = self.live();
        // A copy: `set_extras` reads the book while it holds a session's roles.
        let book = self.book();
        live.iter()
            .filter(|s| {
                book.role(&s.role)
                    .is_some_and(|r| r.token_sha256 == s.token_hash)
            })
            .filter_map(|s| {
                Some(SessionInfo {
                    id: s.id,
                    role: s.role.clone(),
                    client: sanitised_client(s.client.get()?),
                    extra: s.extra.lock().expect(POISONED).clone(),
                    opened_at: s.opened_at,
                    used_at: *s.used_at.lock().expect(POISONED),
                })
            })
            .collect()
    }

    /// Take back every session's extra roles. `true`: there were some.
    fn clear_extras(&self) -> bool {
        let mut any = false;
        for session in self.live() {
            any |= session.retain(|_| false);
        }
        any
    }

    /// Make `roles` of the extra roles of `session`, unless it may no longer
    /// have any: something locked, paused or changed the settings since
    /// `epoch`. The check is under the lock a lock of the vault takes to drop
    /// them.
    fn set_extras(
        &self,
        session: &Session,
        epoch: u64,
        change: impl FnOnce(&[String]) -> Vec<String>,
    ) -> Result<()> {
        let mut extra = session.extra.lock().expect(POISONED);
        if self.vault.state() != VaultState::Unlocked || self.epoch() != epoch {
            return invalid("agentkeys was locked or changed just now; nothing was given");
        }
        let roles = change(&extra);
        if !roles.is_empty() && !self.serving() {
            return invalid("agentkeys gives no agent anything right now");
        }
        let book = self.book.read().expect(POISONED);
        let role = book
            .role(&session.role)
            .filter(|r| r.token_sha256 == session.token_hash);
        let Some(role) = role else {
            return invalid("this session no longer exists");
        };
        let ours = |id: &String| {
            *id != session.role && book.role(id).is_some_and(|r| r.project == role.project)
        };
        if !roles.iter().all(ours) {
            return invalid("a session can only be given other roles of its project");
        }
        if extra.iter().any(|id| !roles.contains(id)) {
            session.taken.fetch_add(1, Ordering::SeqCst);
        }
        *extra = roles;
        Ok(())
    }

    /// Replace the extra roles of the session `id` with `roles` (role ids).
    ///
    /// # Errors
    ///
    /// agentkeys is locked, the session is gone, or one of `roles` is no other
    /// role of its project.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    pub fn set_session_roles(&self, id: u64, mut roles: Vec<String>) -> Result<()> {
        let epoch = self.epoch();
        self.require_unlocked()?;
        let Some(session) = self.live().into_iter().find(|s| s.id == id) else {
            return invalid("this session no longer exists");
        };
        roles.sort();
        roles.dedup();
        self.set_extras(&session, epoch, |_| roles)?;
        self.revoke();
        self.notify();
        Ok(())
    }

    /// Set the roles (names of the same project) every session of the role
    /// `id` has too.
    ///
    /// # Errors
    ///
    /// agentkeys is locked, there is no such role, or `also` is not valid.
    pub fn set_role_also(&self, id: &str, also: Vec<String>) -> Result<()> {
        self.change(|book| {
            role_mut(book, id)?.also = also;
            Ok(None)
        })?;
        self.approvals.forgive(id, None);
        Ok(())
    }

    /// Deny the questions about something that is now different.
    fn revoke(&self) {
        self.approvals.revoke(
            |session, preset| self.ticket(session, preset),
            |wanted| {
                let book = self.book.read().expect(POISONED);
                book.role(wanted).map(|r| book.reached(r))
            },
        );
    }

    /// Ask the person to unlock, and wait for it.
    pub(crate) async fn wait_unlock(&self, role: &str, client: &str, secret: &str) -> Result<()> {
        if let Some(seconds) = self.approvals.cooling(role, secret) {
            return Err(WardenError::Executor(format!(
                "the user did not unlock agentkeys a moment ago, so it does not ask again for \
                 {seconds} s; ask the user before you try again"
            )));
        }
        let mut waiting = self.approvals.join_unlock(role, client)?;
        // Unlocked between the caller's look and the question.
        if self.vault_state() == VaultState::Unlocked {
            return Ok(());
        }
        let answered =
            tokio::time::timeout(ANSWER_WITHIN, waiting.unlocked.wait_for(Option::is_some))
                .await
                .map(|seen| seen.ok().and_then(|v| *v));
        match answered {
            Ok(Some(true)) => return Ok(()),
            // The person said no, or did not answer.
            Ok(Some(false)) | Err(_) => self.approvals.struck(role, secret),
            // agentkeys took the question back.
            Ok(None) => {}
        }
        Err(WardenError::Executor(
            "agentkeys is locked and the user did not unlock it; nothing was sent".into(),
        ))
    }

    fn require_unlocked(&self) -> Result<()> {
        if self.vault_state() == VaultState::Unlocked {
            return Ok(());
        }
        invalid("Unlock agentkeys first")
    }

    /// Also makes a new vault key and seals every value under it.
    ///
    /// # Errors
    ///
    /// agentkeys is locked, the settings were changed outside, the current
    /// password is wrong, the new one is too weak, or the store fails.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    pub fn change_password(&self, current: &Secret, new: &Secret) -> Result<()> {
        let _changing = self.changing.lock().expect(POISONED);
        self.require_unlocked()?;
        self.require_ours()?;
        let settings = self.raw.read().expect(POISONED).clone();
        self.vault
            .change_password(current, new, &self.entries(), settings.as_bytes())
    }

    fn require_ours(&self) -> Result<()> {
        if self.changed_outside() {
            return invalid("the settings were changed outside agentkeys; review them first");
        }
        Ok(())
    }

    /// Whether the person still has to hear that another program had the
    /// server's port.
    #[must_use]
    pub fn port_warning(&self) -> bool {
        self.dir.join(PORT_TAKEN).exists()
    }

    pub(crate) fn port_taken(&self) {
        if let Err(e) = std::fs::write(self.dir.join(PORT_TAKEN), "") {
            tracing::warn!("could not keep the warning about the port: {e}");
        }
        self.notify();
    }

    /// # Errors
    ///
    /// agentkeys is locked, or the marker file cannot be removed.
    pub fn dismiss_port_warning(&self) -> Result<()> {
        self.require_unlocked()?;
        match std::fs::remove_file(self.dir.join(PORT_TAKEN)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(WardenError::Io(e)),
            _ => {
                self.notify();
                Ok(())
            }
        }
    }

    /// # Errors
    ///
    /// agentkeys is locked, the time is not one of [`UNLOCK_MINUTES`], or the
    /// settings cannot be saved.
    pub fn set_unlock_minutes(&self, minutes: u32) -> Result<()> {
        if !UNLOCK_MINUTES.contains(&minutes) {
            return invalid("choose 1 hour, 8 hours, 24 hours or 5 days");
        }
        self.change(|book| {
            book.unlock_minutes = Some(minutes);
            Ok(None)
        })?;
        self.vault.set_lifetime(self.unlock_time());
        self.expire();
        self.notify();
        Ok(())
    }

    /// # Errors
    ///
    /// agentkeys is locked, or the settings cannot be saved.
    pub fn set_check_updates(&self, on: bool) -> Result<()> {
        self.change(|book| {
            book.no_update_check = !on;
            Ok(None)
        })?;
        self.notify();
        Ok(())
    }

    /// The way out of a forgotten password: delete every stored value and
    /// the password. Settings and roles stay, but every role gets a token
    /// nobody has: whoever could not type the password may have written the
    /// file. Returns the roles to connect again.
    ///
    /// # Errors
    ///
    /// The settings file or the credential store cannot be written.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    pub fn reset_vault(&self) -> Result<Vec<String>> {
        let _changing = self.changing.lock().expect(POISONED);
        self.lock();
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.approvals.deny_unlock();
        let done = self.reset();
        self.forget_stored();
        self.notify();
        done
    }

    fn reset(&self) -> Result<Vec<String>> {
        for entry in self.entries() {
            self.kc.delete(&entry)?;
        }
        let mut book = self.book();
        for role in &mut book.role {
            role.token_sha256 = unknown_token_hash()?;
        }
        let roles: Vec<String> = book.role.iter().map(Role::id).collect();
        if !roles.is_empty() {
            let raw = to_toml(&book)?;
            self.write_file(&raw)?;
            // Changed settings stay unaccepted.
            if !self.changed_outside() {
                self.stamp(&raw)?;
            }
            *self.raw.write().expect(POISONED) = raw;
            *self.book.write().expect(POISONED) = book;
        }
        // So that the next password takes these settings as they are.
        if !self.changed_outside() {
            let hash = sha256(self.raw.read().expect(POISONED).as_bytes());
            self.kc.set(RESET, Secret::new(hash))?;
        }
        self.vault.destroy()?;
        Ok(roles)
    }

    /// Answer a question from the app's window.
    ///
    /// # Errors
    ///
    /// agentkeys is locked and the question is about a call.
    pub fn answer(&self, id: u64, answer: Answer) -> Result<bool> {
        // Read before anything else: a lock from here on grants nothing.
        let epoch = self.epoch();
        let Some(question) = self.approvals.list().into_iter().find(|p| p.id == id) else {
            return Ok(false);
        };
        match question.kind {
            PendingKind::Role { wanted, .. } => {
                return self.answer_role(id, &wanted, answer, epoch);
            }
            PendingKind::Call { .. } => self.require_unlocked()?,
            _ => {}
        }
        if answer == Answer::Always {
            return invalid("only a role can be allowed for good");
        }
        Ok(self.approvals.answer(id, answer))
    }

    /// Give a session the role it asked for: to it alone (`once`), or to
    /// every session of its default role (`always`).
    fn answer_role(&self, id: u64, wanted: &str, answer: Answer, epoch: u64) -> Result<bool> {
        self.require_unlocked()?;
        match answer {
            Answer::Deny => return Ok(self.approvals.answer(id, answer)),
            Answer::Window => return invalid("a role is allowed once, always or not at all"),
            Answer::Once | Answer::Always => {}
        }
        let Some(session) = self.approvals.role_asker(id).and_then(|s| s.upgrade()) else {
            return Ok(false);
        };
        if answer == Answer::Always {
            // Saved before the agent hears of it. If it cannot be, the
            // question stays.
            self.change(|book| {
                if self.approvals.role_asker(id).is_none() {
                    return invalid("this question is no longer open");
                }
                let role = role_mut(book, &session.role)?;
                if role.token_sha256 != session.token_hash {
                    return invalid("this session no longer exists");
                }
                let name = wanted.rsplit('/').next().unwrap_or_default().to_string();
                if !role.also.contains(&name) {
                    role.also.push(name);
                }
                Ok(None)
            })?;
            if let Some(reply) = self.approvals.take_role(id) {
                let _ = reply.send((true, Some(Source::App)));
            }
            return Ok(true);
        }
        // Taken first, so that a call cancelled by now gets nothing.
        let Some(reply) = self.approvals.take_role(id).filter(|r| !r.is_closed()) else {
            return Ok(false);
        };
        let given = self.set_extras(&session, epoch, |held| {
            let mut roles = held.to_vec();
            if !roles.iter().any(|r| r == wanted) {
                roles.push(wanted.to_string());
            }
            roles
        });
        if given.is_ok() {
            self.revoke();
            self.notify();
        }
        let _ = reply.send((given.is_ok(), given.is_ok().then_some(Source::App)));
        given.map(|()| true)
    }

    /// Turn answers in the terminal on or off for a role.
    ///
    /// # Errors
    ///
    /// agentkeys is locked, there is no such role, or the settings cannot be
    /// saved.
    pub fn set_role_terminal(&self, id: &str, on: bool) -> Result<()> {
        self.change(|book| {
            role_mut(book, id)?.terminal = on;
            Ok(None)
        })?;
        self.approvals.forgive(id, None);
        Ok(())
    }

    /// Add a secret, or change the settings of the one with this name.
    /// `value` is needed for a new one; `None` keeps the stored value.
    ///
    /// # Errors
    ///
    /// agentkeys is locked, the entry or value is not valid, or it cannot be
    /// saved.
    pub fn save_secret(&self, entry: SecretEntry, value: Option<Secret>, new: bool) -> Result<()> {
        let value = value.map(trimmed).transpose()?;
        self.change(|book| put_secret(book, entry, value, new))
    }

    /// Answer an access request with a new secret: add it and set `grant`
    /// for it on the role that asked, both or neither.
    ///
    /// # Errors
    ///
    /// The question is no longer open, `grant` gives nothing, or as
    /// [`Broker::save_secret`].
    pub fn add_requested_secret(
        &self,
        question: u64,
        entry: SecretEntry,
        value: Secret,
        grant: Grant,
    ) -> Result<()> {
        if grant == Grant::default() {
            return invalid("choose what the role may do with the secret");
        }
        let value = trimmed(value)?;
        self.change(|book| {
            let Some((role, _)) = self.approvals.access_asker(question) else {
                return invalid("this question is no longer open");
            };
            let name = entry.name.clone();
            let value = put_secret(book, entry, Some(value), true)?;
            role_mut(book, &role)?.grants.insert(name, grant);
            Ok(value)
        })?;
        self.approvals.access_granted(question);
        Ok(())
    }

    /// # Errors
    ///
    /// agentkeys is locked, or the settings cannot be saved.
    pub fn delete_secret(&self, name: &str) -> Result<()> {
        self.change(|book| {
            book.secret.retain(|s| s.name != name);
            for r in &mut book.role {
                r.grants.remove(name);
            }
            Ok(None)
        })
    }

    /// Add a role and return its token: the only time it is shown.
    ///
    /// # Errors
    ///
    /// agentkeys is locked, the role is not valid, or it cannot be saved.
    pub fn add_role(
        &self,
        project: &str,
        name: &str,
        grants: BTreeMap<String, Grant>,
    ) -> Result<String> {
        let mut token = new_token()?;
        self.change(|book| {
            book.role.push(Role {
                project: project.to_string(),
                name: name.to_string(),
                token_sha256: sha256(token.as_bytes()),
                terminal: true,
                also: vec![],
                grants,
            });
            Ok(None)
        })?;
        Ok(std::mem::take(&mut *token))
    }

    /// Change what a role may do. It holds from the agent's next call.
    ///
    /// # Errors
    ///
    /// agentkeys is locked, there is no such role, or the grants are not
    /// valid.
    pub fn set_grants(&self, id: &str, grants: BTreeMap<String, Grant>) -> Result<()> {
        self.change(|book| {
            role_mut(book, id)?.grants = grants;
            Ok(None)
        })?;
        self.approvals.forgive(id, None);
        Ok(())
    }

    /// Replace a role's token; the old one stops working at once.
    ///
    /// # Errors
    ///
    /// agentkeys is locked, there is no such role, or it cannot be saved.
    pub fn new_role_token(&self, id: &str) -> Result<String> {
        let mut token = new_token()?;
        self.change(|book| {
            role_mut(book, id)?.token_sha256 = sha256(token.as_bytes());
            Ok(None)
        })?;
        self.approvals.deny_all(Some(id));
        self.approvals.forgive(id, None);
        Ok(std::mem::take(&mut *token))
    }

    /// # Errors
    ///
    /// agentkeys is locked, or the settings cannot be saved.
    pub fn delete_role(&self, id: &str) -> Result<()> {
        self.change(|book| {
            if let Some(gone) = book.role(id).cloned() {
                book.role.retain(|r| r.id() != id);
                for r in book.role.iter_mut().filter(|r| r.project == gone.project) {
                    r.also.retain(|name| *name != gone.name);
                }
            }
            Ok(None)
        })?;
        self.approvals.deny_all(Some(id));
        self.approvals.forgive(id, None);
        Ok(())
    }

    /// The role `token` belongs to: its id and the token's hash.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    #[must_use]
    pub fn authenticate(&self, token: &str) -> Option<(String, String)> {
        // Comparing hashes leaks nothing useful about a 256-bit token.
        let hash = sha256(token.as_bytes());
        let book = self.book.read().expect(POISONED);
        let role = book.role.iter().find(|r| r.token_sha256 == hash)?;
        Some((role.id(), hash))
    }

    /// What a new session of the role may do right now.
    ///
    /// # Errors
    ///
    /// The settings do not make valid presets.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held a lock of the broker.
    pub fn presets(&self, role: &str) -> Result<Vec<Preset>> {
        if !self.serving() {
            return Ok(vec![]);
        }
        let book = self.book.read().expect(POISONED);
        match book.role(role).and_then(|r| book.merged(r, &[])) {
            Some(r) => book.presets(&r),
            None => Ok(vec![]),
        }
    }

    /// # Errors
    ///
    /// The audit database cannot be opened.
    pub fn open_audit(&self) -> Result<LocalSqlite> {
        LocalSqlite::open(&self.dir.join("audit.db"))
    }

    /// # Errors
    ///
    /// agentkeys is locked, or the audit database cannot be read.
    pub fn recent_activity(&self, limit: usize) -> Result<Vec<Activity>> {
        self.require_unlocked()?;
        let answers = self.answers();
        let events = self.open_audit()?.recent(limit)?;
        Ok(events
            .into_iter()
            .map(|event| Activity {
                answered_in: answers.get(&event.id).copied(),
                event,
            })
            .collect())
    }

    /// Note where the question of audit event `event` was answered.
    pub(crate) fn answered(&self, event: i64, source: Source) {
        let source = match source {
            Source::App => "app",
            Source::Terminal => "terminal",
        };
        if let Err(e) = self.note(&format!("{event} {source}\n")) {
            tracing::warn!("could not note where a question was answered: {e}");
        }
    }

    fn note(&self, line: &str) -> std::io::Result<()> {
        // So that nothing is added between reading and cutting.
        let _noting = self.noting.lock().expect(POISONED);
        let path = self.dir.join(ANSWERS);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > ANSWERS_BYTES) {
            let text = std::fs::read_to_string(&path)?;
            let older = text.lines().count().saturating_sub(ANSWERS_KEPT);
            let kept: String = text.split_inclusive('\n').skip(older).collect();
            mcp_warden::fsutil::replace_atomic(&path, kept.as_bytes(), None)?;
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(line.as_bytes())
    }

    fn answers(&self) -> HashMap<i64, Source> {
        let text = std::fs::read_to_string(self.dir.join(ANSWERS)).unwrap_or_default();
        text.lines()
            .filter_map(|line| {
                let (event, source) = line.split_once(' ')?;
                let source = match source {
                    "app" => Source::App,
                    "terminal" => Source::Terminal,
                    _ => return None,
                };
                Some((event.parse().ok()?, source))
            })
            .collect()
    }

    /// Apply `edit` to a copy, check it, and only then keep it. `edit` may
    /// return a new value for the secret it names.
    ///
    /// A value is stored under a name that carries its secret's settings, so
    /// new settings mean a new entry. The order is: the new entry, then the
    /// file, then the old entry goes. Stopped at any point, the file on disk
    /// finds the value that belongs to it.
    fn change(
        &self,
        edit: impl FnOnce(&mut Book) -> Result<Option<(String, Secret)>>,
    ) -> Result<()> {
        let _changing = self.changing.lock().expect(POISONED);
        self.require_unlocked()?;
        self.require_ours()?;
        let old = self.book();
        let mut book = old.clone();
        let mut value = edit(&mut book)?;
        book.validate(&Present)?;

        let mut write = Vec::new();
        let mut stale = Vec::new();
        for s in &book.secret {
            let entry = s.keychain_name();
            let from = old
                .secret(&s.name)
                .map(SecretEntry::keychain_name)
                .filter(|from| *from != entry);
            match (value.take_if(|(name, _)| *name == s.name), &from) {
                (Some((_, new)), _) => write.push((entry, new, from.is_some())),
                // New settings, same value: seal it to them.
                (None, Some(from)) => {
                    if let Some(kept) = self.kc.get(from)? {
                        write.push((entry, kept, true));
                    }
                }
                (None, None) => {}
            }
            stale.extend(from);
        }
        let gone = old.secret.iter().filter(|s| book.secret(&s.name).is_none());
        stale.extend(gone.map(SecretEntry::keychain_name));

        // Only a value replaced in place can be lost by a failed change. An
        // entry under a new name stays: the file may already point to it.
        let mut undo = Vec::new();
        let done = write
            .into_iter()
            .try_for_each(|(entry, value, moved)| {
                let before = if moved {
                    None
                } else {
                    // A value that cannot be read cannot be put back either.
                    self.kc.get(&entry).ok()
                };
                self.kc.set(&entry, value)?;
                undo.extend(before.map(|b| (entry, b)));
                Ok(())
            })
            .and_then(|()| self.save(book));
        if done.is_err() {
            for (entry, before) in undo {
                let undone = match before {
                    Some(old) => self.kc.set(&entry, old),
                    None => self.kc.delete(&entry),
                };
                if let Err(e) = undone {
                    tracing::warn!("could not restore a value after a failed change: {e}");
                }
            }
            self.forget_stored();
            return done;
        }
        for entry in stale {
            if let Err(e) = self.kc.delete(&entry) {
                tracing::warn!("could not delete a value that is no longer used: {e}");
            }
        }
        self.forget_stored();
        self.notify();
        Ok(())
    }

    fn write_file(&self, raw: &str) -> Result<()> {
        mcp_warden::fsutil::replace_atomic(&self.dir.join(FILE), raw.as_bytes(), None)
            .map_err(WardenError::Io)
    }

    /// Note in the credential store that this app saved `raw`.
    fn stamp(&self, raw: &str) -> Result<()> {
        let hash = sha256(raw.as_bytes());
        stamp::record(self.kc.as_ref(), STAMP, &hash, &self.scope)
    }

    fn save(&self, book: Book) -> Result<()> {
        let raw = to_toml(&book)?;
        // Before the file: without the key nothing is written.
        let signature = self.vault.sign(raw.as_bytes())?;
        self.write_file(&raw)?;
        self.stamp(&raw)?;
        self.vault.keep_signature(signature)?;
        *self.raw.write().expect(POISONED) = raw;
        *self.book.write().expect(POISONED) = book;
        self.epoch.fetch_add(1, Ordering::SeqCst);
        // A deleted role is no session's extra role any more.
        for session in self.live() {
            session.retain(|id| self.book.read().expect(POISONED).role(id).is_some());
        }
        // Questions about something that is now different are over.
        self.revoke();
        Ok(())
    }
}

/// An audit event, and where its question was answered.
#[derive(Debug, Serialize)]
pub struct Activity {
    #[serde(flatten)]
    pub event: AuditEvent,
    pub answered_in: Option<Source>,
}

/// A session's presets, read from the broker on every call, so a change in
/// the app holds for sessions that are already open.
pub(crate) struct RolePresets {
    pub(crate) broker: Arc<Broker>,
    pub(crate) session: Arc<Session>,
}

impl std::fmt::Debug for RolePresets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RolePresets")
            .field("role", &self.session.role)
            .finish_non_exhaustive()
    }
}

impl PresetSource for RolePresets {
    fn list(&self) -> Result<Vec<Preset>> {
        self.session.touch();
        self.broker.session_presets(&self.session)
    }

    fn find(&self, name: &str) -> Result<Option<Preset>> {
        Ok(self.list()?.into_iter().find(|p| p.name == name))
    }
}

/// A value as typed or pasted, without the space around it.
fn trimmed(value: Secret) -> Result<Secret> {
    match value.expose().trim() {
        "" => invalid("the value is empty"),
        // Nothing around it: no second copy of the value.
        v if v.len() == value.expose().len() => Ok(value),
        v => Ok(Secret::new(v.to_string())),
    }
}

/// Add `entry` (`new`) or change the secret of its name. Returns the value to
/// store, if there is one.
fn put_secret(
    book: &mut Book,
    entry: SecretEntry,
    value: Option<Secret>,
    new: bool,
) -> Result<Option<(String, Secret)>> {
    let name = entry.name.clone();
    let at = book.secret.iter().position(|s| s.name == entry.name);
    match (at, new) {
        (Some(_), true) => {
            return Err(WardenError::Validation(format!(
                "there is already a secret named '{}'",
                entry.name
            )));
        }
        (None, false) => return invalid("this secret no longer exists"),
        (Some(i), false) => {
            if let Some(p) = &entry.project {
                for r in book.role.iter_mut().filter(|r| r.project != *p) {
                    r.grants.remove(&entry.name);
                }
            }
            book.secret[i] = entry;
        }
        (None, true) => {
            if value.is_none() {
                return invalid("enter the secret's value");
            }
            book.secret.push(entry);
        }
    }
    Ok(value.map(|v| (name, v)))
}

fn role_mut<'a>(book: &'a mut Book, id: &str) -> Result<&'a mut Role> {
    book.role
        .iter_mut()
        .find(|r| role_id(&r.project, &r.name) == id)
        .ok_or_else(|| WardenError::Validation("this role no longer exists".into()))
}

fn invalid<T>(message: &str) -> Result<T> {
    Err(WardenError::Validation(message.into()))
}

fn new_token() -> Result<Zeroizing<String>> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::fill(bytes.as_mut_slice()).map_err(|e| WardenError::Executor(e.to_string()))?;
    let mut encoded = Zeroizing::new([0u8; 43]);
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode_slice(bytes.as_slice(), encoded.as_mut_slice())
        .map_err(|e| WardenError::Executor(e.to_string()))?;
    let encoded = std::str::from_utf8(encoded.as_slice())
        .map_err(|e| WardenError::Executor(e.to_string()))?;
    // Room for all of it from the start, so that no copy is left behind.
    let mut token = Zeroizing::new(String::with_capacity(46));
    token.push_str("ak_");
    token.push_str(encoded);
    Ok(token)
}

/// The hash of a token nobody has.
fn unknown_token_hash() -> Result<String> {
    Ok(sha256(new_token()?.as_bytes()))
}

fn sha256(bytes: &[u8]) -> String {
    crate::hex(&Sha256::digest(bytes))
}

fn to_toml(book: &Book) -> Result<String> {
    toml::to_string_pretty(book).map_err(|e| WardenError::Config(e.to_string()))
}

/// Says every value is there. `Book::validate` asks only whether one is: a
/// new secret cannot be saved without a value, and after a reset the others
/// are entered again one by one.
struct Present;

impl KeychainStore for Present {
    fn set(&self, _name: &str, _value: Secret) -> Result<()> {
        invalid("this store is read only")
    }

    fn get(&self, _name: &str) -> Result<Option<Secret>> {
        Ok(Some(Secret::new("present".into())))
    }

    fn delete(&self, _name: &str) -> Result<()> {
        invalid("this store is read only")
    }

    fn list_names(&self) -> Result<Vec<String>> {
        Ok(vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcp_warden_core::keychain::memory::InMemoryKeychain;

    #[test]
    fn debug_output_holds_no_secret() {
        const PASSWORD: &str = "debug test passphrase";
        const VALUE: &str = "sk-debug-value";
        let dir = tempfile::tempdir().unwrap();
        let kdf = Kdf {
            memory_kib: 8,
            passes: 1,
            lanes: 1,
        };
        let kc = Arc::new(InMemoryKeychain::new());
        let broker = Arc::new(Broker::open_with(dir.path(), kc, kdf).unwrap());
        broker.create_vault(&Secret::new(PASSWORD.into())).unwrap();
        let entry = serde_json::from_value(serde_json::json!({
            "name": "shop",
            "base_url": "https://api.example.com",
            "send": { "type": "bearer" },
        }))
        .unwrap();
        broker
            .save_secret(entry, Some(Secret::new(VALUE.into())), true)
            .unwrap();
        let token = broker.add_role("web", "builder", BTreeMap::new()).unwrap();
        assert_eq!(token.len(), 46);
        let hash = sha256(token.as_bytes());
        let presets = RolePresets {
            broker: broker.clone(),
            session: broker.new_session("web/builder", &hash),
        };
        let shown = format!(
            "{broker:?} {presets:?} {:?} {:?}",
            broker.vault, broker.approvals
        );
        for secret in [PASSWORD, VALUE, token.as_str(), hash.as_str()] {
            assert!(!shown.contains(secret), "{shown}");
        }
        assert!(shown.contains("vault_state: Unlocked"), "{shown}");
        assert!(shown.contains("web/builder"), "{shown}");
    }

    #[test]
    fn the_answered_file_keeps_the_newest_lines_only() {
        let dir = tempfile::tempdir().unwrap();
        let broker = Broker::open(dir.path(), Arc::new(InMemoryKeychain::new())).unwrap();
        for event in 0..5000 {
            broker.answered(event, Source::Terminal);
        }
        let len = std::fs::metadata(dir.path().join(ANSWERS)).unwrap().len();
        assert!(len < ANSWERS_BYTES + 100, "{len}");
        let answers = broker.answers();
        assert!((4800..5000).all(|event| answers.contains_key(&event)));
    }
}
