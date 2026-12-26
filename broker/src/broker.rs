//! The one owner of the secrets, the roles and the questions.

use crate::approvals::{ANSWER_WITHIN, Answer, Approvals, PendingKind, Source};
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
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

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
/// The settings as they were when the person reset the password here.
const RESET: &str = "vault/reset";
/// How long unlocking may be chosen to last, and what it lasts if nothing
/// was chosen.
pub const UNLOCK_MINUTES: [u32; 4] = [60, 480, 1440, 7200];
const DEFAULT_UNLOCK_MINUTES: u32 = 1440;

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
}

impl Broker {
    /// Open the data in `dir`. An unreadable file is an error, never an
    /// empty start that the next save would put in its place.
    pub fn open(dir: &Path, kc: Arc<dyn KeychainStore>) -> Result<Self> {
        Self::open_with(dir, kc, Kdf::default())
    }

    /// [`Broker::open`] with another password cost, for tests.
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
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn keychain(&self) -> Arc<dyn KeychainStore> {
        self.kc.clone()
    }

    pub fn book(&self) -> Book {
        self.book.read().unwrap().clone()
    }

    pub fn changed_outside(&self) -> bool {
        self.changed_outside.load(Ordering::SeqCst)
    }

    /// The person looked at what the changed file says and accepts it.
    /// Every role gets a token nobody has, as whoever changed the file may
    /// have put their own in; returns the roles to connect again.
    pub fn accept_outside_change(&self) -> Result<Vec<String>> {
        let _changing = self.changing.lock().unwrap();
        self.require_unlocked()?;
        if !self.changed_outside() {
            return Ok(vec![]);
        }
        let mut book = self.book();
        for role in &mut book.role {
            role.token_sha256 = sha256(new_token()?.as_bytes());
        }
        let roles = book.role.iter().map(Role::id).collect();
        book.validate(&Present)?;
        self.save(book)?;
        self.changed_outside.store(false, Ordering::SeqCst);
        self.finish_password_change();
        Ok(roles)
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Stop every agent at once, and deny what is waiting.
    pub fn set_paused(&self, paused: bool) -> Result<()> {
        let marker = self.dir.join(PAUSED);
        if paused {
            // Pause first: it must hold even if the marker cannot be written.
            self.paused.store(true, Ordering::SeqCst);
            self.epoch.fetch_add(1, Ordering::SeqCst);
            self.approvals.deny_all(None);
            return std::fs::write(marker, "").map_err(WardenError::Io);
        }
        self.require_unlocked()?;
        match std::fs::remove_file(marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(WardenError::Io(e)),
            _ => self.paused.store(false, Ordering::SeqCst),
        }
        Ok(())
    }

    /// Whether agents get anything at all right now.
    pub fn serving(&self) -> bool {
        !self.paused() && !self.changed_outside()
    }

    /// Whether the vault is new, locked or open. Locks it first if its time
    /// is over.
    pub fn vault_state(&self) -> VaultState {
        self.expire();
        self.vault.state()
    }

    pub fn unlocked_until(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        self.vault.unlocked_until()
    }

    pub fn unlock_minutes(&self) -> u32 {
        let chosen = self.book.read().unwrap().unlock_minutes;
        chosen
            .filter(|m| UNLOCK_MINUTES.contains(m))
            .unwrap_or(DEFAULT_UNLOCK_MINUTES)
    }

    fn unlock_time(&self) -> Duration {
        Duration::from_secs(u64::from(self.unlock_minutes()) * 60)
    }

    /// Set the first password; the vault is then open.
    pub fn create_vault(&self, password: &Secret) -> Result<()> {
        let _changing = self.changing.lock().unwrap();
        let settings = self.raw.read().unwrap().clone();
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
    pub fn unlock_for(&self, password: &Secret, lasts: Duration) -> Result<()> {
        let _changing = self.changing.lock().unwrap();
        let settings = self.raw.read().unwrap().clone();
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
        let book = self.book.read().unwrap();
        book.secret.iter().map(SecretEntry::keychain_name).collect()
    }

    /// Go on with a password change that was cut short. Not on settings
    /// changed outside: they may not name every value.
    fn finish_password_change(&self) {
        if self.changed_outside() {
            return;
        }
        let settings = self.raw.read().unwrap().clone();
        if let Err(e) = self
            .vault
            .finish_change(&self.entries(), settings.as_bytes())
        {
            tracing::warn!("could not finish the change of password yet: {e}");
        }
    }

    /// Whether the value of `secret` is stored under its present settings.
    /// `false` after a reset, or after its settings were changed outside.
    pub fn has_value(&self, secret: &SecretEntry) -> bool {
        self.vault.has(&secret.keychain_name()).unwrap_or(false)
    }

    fn unlocked(&self) {
        self.approvals.resolve_unlock();
        self.approvals.bump();
    }

    /// Forget the vault key, deny the calls that wait for an answer and end
    /// the approval windows.
    pub fn lock(&self) {
        if self.vault.lock() {
            self.epoch.fetch_add(1, Ordering::SeqCst);
            self.approvals.deny_calls();
            self.approvals.bump();
        }
    }

    fn expire(&self) {
        if self.vault.expired() {
            self.lock();
        }
    }

    /// Lock at the deadline, also when nothing else is happening. By polling,
    /// because a timer does not run while the computer sleeps.
    pub async fn watch_expiry(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            self.expire();
            // So that the tray and the windows hear of an expired request.
            self.approvals.prune(chrono::Utc::now());
        }
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// What a call of `role` to `preset` would be allowed to do right now:
    /// the preset and the role's token, hashed. `None`: nothing. An approval
    /// holds only as long as this stays the same. With `token_hash`, only
    /// for a session opened with that token.
    pub(crate) fn ticket(
        &self,
        role: &str,
        token_hash: Option<&str>,
        preset: &str,
    ) -> Option<String> {
        if !self.serving() {
            return None;
        }
        let book = self.book.read().unwrap();
        let role = book.role(role)?;
        if token_hash.is_some_and(|t| t != role.token_sha256) {
            return None;
        }
        let presets = book.presets(role).ok()?;
        let preset = presets.iter().find(|p| p.name == preset)?;
        let preset = serde_json::to_string(preset).ok()?;
        Some(format!("{} {preset}", role.token_sha256))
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
    pub fn change_password(&self, current: &Secret, new: &Secret) -> Result<()> {
        let _changing = self.changing.lock().unwrap();
        self.require_unlocked()?;
        self.require_ours()?;
        let settings = self.raw.read().unwrap().clone();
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
    pub fn port_warning(&self) -> bool {
        self.dir.join(PORT_TAKEN).exists()
    }

    pub(crate) fn port_taken(&self) {
        if let Err(e) = std::fs::write(self.dir.join(PORT_TAKEN), "") {
            tracing::warn!("could not keep the warning about the port: {e}");
        }
    }

    pub fn dismiss_port_warning(&self) -> Result<()> {
        self.require_unlocked()?;
        match std::fs::remove_file(self.dir.join(PORT_TAKEN)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(WardenError::Io(e)),
            _ => Ok(()),
        }
    }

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
        Ok(())
    }

    /// The way out of a forgotten password: delete every stored value and
    /// the password. Settings and roles stay.
    pub fn reset_vault(&self) -> Result<()> {
        let _changing = self.changing.lock().unwrap();
        self.lock();
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.approvals.deny_unlock();
        for entry in self.entries() {
            self.kc.delete(&entry)?;
        }
        // So that the next password takes these settings as they are.
        if !self.changed_outside() {
            let hash = sha256(self.raw.read().unwrap().as_bytes());
            self.kc.set(RESET, Secret::new(hash))?;
        }
        self.vault.destroy()?;
        self.approvals.bump();
        Ok(())
    }

    /// Answer a question from the app's window.
    pub fn answer(&self, id: u64, answer: Answer) -> Result<bool> {
        let call = self
            .approvals
            .list()
            .iter()
            .any(|p| p.id == id && matches!(p.kind, PendingKind::Call { .. }));
        if call {
            self.require_unlocked()?;
        }
        Ok(self.approvals.answer(id, answer))
    }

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
    pub fn save_secret(&self, entry: SecretEntry, value: Option<Secret>, new: bool) -> Result<()> {
        let value = match value {
            Some(v) if v.expose().trim().is_empty() => return invalid("the value is empty"),
            Some(v) => Some(Secret::new(v.expose().trim().to_string())),
            None => None,
        };
        self.change(|book| {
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
        })
    }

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
    pub fn add_role(
        &self,
        project: &str,
        name: &str,
        grants: BTreeMap<String, Grant>,
    ) -> Result<String> {
        let token = new_token()?;
        self.change(|book| {
            book.role.push(Role {
                project: project.to_string(),
                name: name.to_string(),
                token_sha256: sha256(token.as_bytes()),
                terminal: true,
                grants,
            });
            Ok(None)
        })?;
        Ok(token)
    }

    /// Change what a role may do. It holds from the agent's next call.
    pub fn set_grants(&self, id: &str, grants: BTreeMap<String, Grant>) -> Result<()> {
        self.change(|book| {
            role_mut(book, id)?.grants = grants;
            Ok(None)
        })?;
        self.approvals.forgive(id, None);
        Ok(())
    }

    /// Replace a role's token; the old one stops working at once.
    pub fn new_role_token(&self, id: &str) -> Result<String> {
        let token = new_token()?;
        self.change(|book| {
            role_mut(book, id)?.token_sha256 = sha256(token.as_bytes());
            Ok(None)
        })?;
        self.approvals.deny_all(Some(id));
        self.approvals.forgive(id, None);
        Ok(token)
    }

    pub fn delete_role(&self, id: &str) -> Result<()> {
        self.change(|book| {
            book.role.retain(|r| r.id() != id);
            Ok(None)
        })?;
        self.approvals.deny_all(Some(id));
        self.approvals.forgive(id, None);
        Ok(())
    }

    /// The role `token` belongs to: its id and the token's hash.
    pub fn authenticate(&self, token: &str) -> Option<(String, String)> {
        // Comparing hashes leaks nothing useful about a 256-bit token.
        let hash = sha256(token.as_bytes());
        let book = self.book.read().unwrap();
        let role = book.role.iter().find(|r| r.token_sha256 == hash)?;
        Some((role.id(), hash))
    }

    /// What the role may do right now.
    pub fn presets(&self, role: &str) -> Result<Vec<Preset>> {
        if !self.serving() {
            return Ok(vec![]);
        }
        let book = self.book.read().unwrap();
        match book.role(role) {
            Some(r) => book.presets(r),
            None => Ok(vec![]),
        }
    }

    pub fn open_audit(&self) -> Result<LocalSqlite> {
        LocalSqlite::open(&self.dir.join("audit.db"))
    }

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
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(ANSWERS))
            // One write, so that two sessions do not mix their lines.
            .and_then(|mut f| f.write_all(format!("{event} {source}\n").as_bytes()));
        if let Err(e) = written {
            tracing::warn!("could not note where a question was answered: {e}");
        }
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
        let _changing = self.changing.lock().unwrap();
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
                    Some(self.kc.get(&entry).ok().flatten())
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
            return done;
        }
        for entry in stale {
            if let Err(e) = self.kc.delete(&entry) {
                tracing::warn!("could not delete a value that is no longer used: {e}");
            }
        }
        Ok(())
    }

    fn save(&self, book: Book) -> Result<()> {
        let raw = toml::to_string_pretty(&book).map_err(|e| WardenError::Config(e.to_string()))?;
        // Before the file: without the key nothing is written.
        let signature = self.vault.sign(raw.as_bytes())?;
        mcp_warden::fsutil::replace_atomic(&self.dir.join(FILE), raw.as_bytes(), None)
            .map_err(WardenError::Io)?;
        stamp::record(
            self.kc.as_ref(),
            STAMP,
            &sha256(raw.as_bytes()),
            &self.scope,
        )?;
        self.vault.keep_signature(signature)?;
        *self.raw.write().unwrap() = raw;
        *self.book.write().unwrap() = book;
        self.epoch.fetch_add(1, Ordering::SeqCst);
        // Questions about something that is now different are over.
        self.approvals
            .revoke(|role, preset| self.ticket(role, None, preset));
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

/// A role's presets, read from the broker on every call, so a change in
/// the app holds for sessions that are already open.
pub struct RolePresets {
    pub broker: Arc<Broker>,
    pub role: String,
}

impl PresetSource for RolePresets {
    fn list(&self) -> Result<Vec<Preset>> {
        self.broker.presets(&self.role)
    }

    fn find(&self, name: &str) -> Result<Option<Preset>> {
        Ok(self.list()?.into_iter().find(|p| p.name == name))
    }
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

fn new_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| WardenError::Executor(e.to_string()))?;
    Ok(format!(
        "ak_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    ))
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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
