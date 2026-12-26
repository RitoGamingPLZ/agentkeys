//! The one owner of the secrets, the roles and the questions.

use crate::approvals::Approvals;
use crate::book::{Book, Grant, Role, SecretEntry, keychain_name, role_id};
use base64::Engine;
use mcp_warden_core::audit::sqlite_sink::LocalSqlite;
use mcp_warden_core::audit::{AuditEvent, AuditSink};
use mcp_warden_core::config::Preset;
use mcp_warden_core::error::{Result, WardenError};
use mcp_warden_core::keychain::KeychainStore;
use mcp_warden_core::presets::PresetSource;
use mcp_warden_core::secret::Secret;
use mcp_warden_core::stamp::{self, Confirmation, Scope};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

const FILE: &str = "agentkeys.toml";
const STAMP: &str = "stamp/agentkeys";
/// Present while the person has paused all agents, so a restart keeps it.
const PAUSED: &str = "paused";

pub struct Broker {
    dir: PathBuf,
    scope: Scope,
    kc: Arc<dyn KeychainStore>,
    pub approvals: Arc<Approvals>,
    book: RwLock<Book>,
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
        mcp_warden::fsutil::ensure_private_dir(dir).map_err(WardenError::Io)?;
        let scope = Scope::of(dir, None).map_err(WardenError::Io)?;
        let raw = match std::fs::read_to_string(dir.join(FILE)) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(WardenError::Io(e)),
        };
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
            approvals: Arc::default(),
            book: RwLock::new(book),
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
    pub fn accept_outside_change(&self) -> Result<()> {
        let _changing = self.changing.lock().unwrap();
        let book = self.book();
        book.validate(self.kc.as_ref())?;
        self.save(book)?;
        self.changed_outside.store(false, Ordering::SeqCst);
        Ok(())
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
            self.approvals.deny_all(None);
            return std::fs::write(marker, "").map_err(WardenError::Io);
        }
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

    /// Add a secret, or change the settings of the one with this name.
    /// `value` is needed for a new one; `None` keeps the stored value.
    pub fn save_secret(&self, entry: SecretEntry, value: Option<Secret>, new: bool) -> Result<()> {
        let value = match value {
            Some(v) if v.expose().trim().is_empty() => return invalid("the value is empty"),
            Some(v) => Some(Secret::new(v.expose().trim().to_string())),
            None => None,
        };
        self.change(|book| {
            let name = entry.keychain_name();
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
        })?;
        self.kc.delete(&keychain_name(name))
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
        })
    }

    /// Replace a role's token; the old one stops working at once.
    pub fn new_role_token(&self, id: &str) -> Result<String> {
        let token = new_token()?;
        self.change(|book| {
            role_mut(book, id)?.token_sha256 = sha256(token.as_bytes());
            Ok(None)
        })?;
        self.approvals.deny_all(Some(id));
        Ok(token)
    }

    pub fn delete_role(&self, id: &str) -> Result<()> {
        self.change(|book| {
            book.role.retain(|r| r.id() != id);
            Ok(None)
        })?;
        self.approvals.deny_all(Some(id));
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

    pub fn recent_activity(&self, limit: usize) -> Result<Vec<AuditEvent>> {
        self.open_audit()?.recent(limit)
    }

    /// Apply `edit` to a copy, check it, and only then keep it. A value
    /// `edit` returns goes to the credential store; if anything fails after
    /// that, the one it replaced is put back.
    fn change(
        &self,
        edit: impl FnOnce(&mut Book) -> Result<Option<(String, Secret)>>,
    ) -> Result<()> {
        let _changing = self.changing.lock().unwrap();
        if self.changed_outside() {
            return invalid("the settings were changed outside agentkeys; review them first");
        }
        let mut book = self.book();
        let Some((name, value)) = edit(&mut book)? else {
            book.validate(self.kc.as_ref())?;
            return self.save(book);
        };
        // Check the names before one becomes an entry in the store.
        crate::book::check_name("secret name", name.trim_start_matches("secret/"))?;
        let before = self.kc.get(&name)?;
        self.kc.set(&name, value)?;
        let saved = book
            .validate(self.kc.as_ref())
            .and_then(|()| self.save(book));
        if saved.is_err() {
            let undone = match before {
                Some(old) => self.kc.set(&name, old),
                None => self.kc.delete(&name),
            };
            if let Err(e) = undone {
                tracing::warn!("could not restore '{name}' after a failed change: {e}");
            }
        }
        saved
    }

    fn save(&self, book: Book) -> Result<()> {
        let raw = toml::to_string_pretty(&book).map_err(|e| WardenError::Config(e.to_string()))?;
        mcp_warden::fsutil::replace_atomic(&self.dir.join(FILE), raw.as_bytes(), None)
            .map_err(WardenError::Io)?;
        stamp::record(
            self.kc.as_ref(),
            STAMP,
            &sha256(raw.as_bytes()),
            &self.scope,
        )?;
        *self.book.write().unwrap() = book;
        Ok(())
    }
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
