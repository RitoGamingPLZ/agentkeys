//! Secret values at rest, encrypted under the person's password.
//!
//! Every `secret/*` entry of the OS store is sealed with XChaCha20-Poly1305
//! under a random 256-bit vault key, with the entry's name as associated
//! data. The vault key is wrapped with a key Argon2id derives from the
//! password; wrapped key, salt and parameters share one entry. The open key
//! lives only in this process, and only until a deadline.

use argon2::{Algorithm, Argon2, Block, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use mcp_warden_core::error::{Result, WardenError};
use mcp_warden_core::keychain::KeychainStore;
use mcp_warden_core::secret::Secret;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// The entry that holds the wrapped vault key.
const RECORD: &str = "vault/key";
/// What the wrapped key is bound to.
const RECORD_AAD: &[u8] = b"agentkeys vault v1";
/// What the vault key of before is bound to, sealed under the new one.
const OLD_AAD: &[u8] = b"agentkeys old key v1";
/// The entry that holds the tag over the settings file.
const SIGNATURE: &str = "vault/settings";
/// Entries whose values are encrypted.
const SEALED: &str = "secret/";
/// Starts an encrypted entry: `ak1.<parts>.<generation>.<first part>`.
const FORMAT: &str = "ak1.";
/// Characters of ciphertext per entry. Windows Credential Manager holds
/// 2560 bytes a value, which is 1280 UTF-16 characters.
const PART: usize = 1200;
/// The longest value that can be stored, in bytes.
pub const MAX_VALUE_BYTES: usize = 8192;
const MAX_PARTS: usize = 16;
/// The fewest characters a password may have.
pub const MIN_PASSWORD: usize = 10;
/// Passwords long enough and still among the first anyone tries.
const COMMON: [&str; 24] = [
    "1q2w3e4r5t",
    "1q2w3e4r5t6y",
    "1qaz2wsx3edc",
    "abc1234567",
    "asdfghjkl;",
    "football123",
    "iloveyou12",
    "iloveyou123",
    "letmein123",
    "password01",
    "password10",
    "password11",
    "password12",
    "password123",
    "password1234",
    "password12345",
    "passw0rd123",
    "p@ssw0rd123",
    "q1w2e3r4t5",
    "qwerty1234",
    "qwerty12345",
    "qwertyuiop123",
    "sunshine123",
    "welcome123",
];
/// A password that is a piece of one of these is a walk over the keys.
const WALKS: [&str; 6] = [
    "abcdefghijklmnopqrstuvwxyz",
    "01234567890123456789",
    "qwertyuiopasdfghjklzxcvbnm",
    "qwertyuiop",
    "asdfghjkl",
    "1234567890qwertyuiop",
];

pub const WRONG_PASSWORD: &str = "Wrong password";

/// Argon2id's cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kdf {
    pub memory_kib: u32,
    pub passes: u32,
    pub lanes: u32,
}

impl Default for Kdf {
    /// Well above OWASP's minimum (19 MiB, 2 passes): about half a second.
    fn default() -> Self {
        Self {
            memory_kib: 128 * 1024,
            passes: 3,
            lanes: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VaultState {
    /// No password is set yet.
    New,
    Locked,
    Unlocked,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    memory_kib: u32,
    passes: u32,
    lanes: u32,
    salt: String,
    nonce: String,
    key: String,
    /// While a password change is not finished: the vault key of before,
    /// sealed under the new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    old_nonce: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    old_key: Option<String>,
}

type Key = Zeroizing<[u8; 32]>;

/// The vault key, and the one before it while some values may still be
/// sealed under that.
struct Keys {
    key: Key,
    old: Option<Key>,
}

/// What the store holds under the name of a value.
enum Stored {
    Missing,
    Damaged,
    Sealed(Vec<u8>),
}

/// The unlocked vault. It ends at whichever deadline comes first: the wall
/// clock also counts the time the computer slept, the monotonic clock does
/// not move when someone turns the clock back.
struct Open {
    keys: Keys,
    since_wall: DateTime<Utc>,
    since_mono: Instant,
    lasts: Duration,
}

impl Open {
    fn until(&self) -> DateTime<Utc> {
        self.since_wall + self.lasts
    }

    fn over(&self, wall: DateTime<Utc>, mono: Instant) -> bool {
        wall >= self.until() || mono.saturating_duration_since(self.since_mono) >= self.lasts
    }
}

pub struct Vault {
    inner: Arc<dyn KeychainStore>,
    kdf: Kdf,
    exists: AtomicBool,
    open: RwLock<Option<Open>>,
}

/// Never the store or a key.
impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.state_now();
        let state: &dyn std::fmt::Debug = match &state {
            Some(state) => state,
            None => &"<locked>",
        };
        f.debug_struct("Vault")
            .field("state", state)
            .field("kdf", &self.kdf)
            .finish_non_exhaustive()
    }
}

impl Vault {
    /// # Errors
    ///
    /// The credential store cannot be read.
    pub fn new(inner: Arc<dyn KeychainStore>, kdf: Kdf) -> Result<Self> {
        let exists = inner.get(RECORD)?.is_some();
        Ok(Self {
            inner,
            kdf,
            exists: AtomicBool::new(exists),
            open: RwLock::default(),
        })
    }

    #[must_use]
    pub fn state(&self) -> VaultState {
        if !self.exists.load(Ordering::SeqCst) {
            VaultState::New
        } else if self.keys().is_ok() {
            VaultState::Unlocked
        } else {
            VaultState::Locked
        }
    }

    /// [`Vault::state`] without waiting, for `Debug`: `None` while the lock
    /// is held by a writer or was poisoned.
    pub(crate) fn state_now(&self) -> Option<VaultState> {
        if !self.exists.load(Ordering::SeqCst) {
            return Some(VaultState::New);
        }
        let open = self.open.try_read().ok()?;
        let unlocked = open
            .as_ref()
            .is_some_and(|o| !o.over(Utc::now(), Instant::now()));
        Some(if unlocked {
            VaultState::Unlocked
        } else {
            VaultState::Locked
        })
    }

    /// Whether the key is still in memory although its time is over.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held the vault's lock.
    #[must_use]
    pub fn expired(&self) -> bool {
        let open = self.open.read().expect("vault lock poisoned");
        open.as_ref()
            .is_some_and(|o| o.over(Utc::now(), Instant::now()))
    }

    /// # Panics
    ///
    /// If a thread panicked while it held the vault's lock.
    #[must_use]
    pub fn unlocked_until(&self) -> Option<DateTime<Utc>> {
        let open = self.open.read().expect("vault lock poisoned");
        open.as_ref()
            .filter(|o| !o.over(Utc::now(), Instant::now()))
            .map(Open::until)
    }

    /// How long until the unlock ends; zero if it is over. `None`: locked.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held the vault's lock.
    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        let open = self.open.read().expect("vault lock poisoned");
        open.as_ref().map(|o| {
            let wall = (o.until() - Utc::now()).to_std().unwrap_or_default();
            wall.min(o.lasts.saturating_sub(o.since_mono.elapsed()))
        })
    }

    /// Set the first password, and leave the vault open for `lasts`.
    ///
    /// # Errors
    ///
    /// A password is already set, the new one is too weak, or the credential
    /// store or the system's random source fails.
    pub fn create(&self, password: &Secret, lasts: Duration) -> Result<()> {
        if self.exists.load(Ordering::SeqCst) {
            return Err(invalid("a password is already set"));
        }
        check_password(password)?;
        let mut key = Key::default();
        random(&mut *key)?;
        self.write_record(password, &key, None)?;
        self.exists.store(true, Ordering::SeqCst);
        self.hold(Keys { key, old: None }, lasts);
        Ok(())
    }

    /// Open the vault. `judge` hears whether `settings` are what
    /// [`Vault::sign`] last signed, before anything can use the key.
    ///
    /// # Errors
    ///
    /// The password is wrong, none is set, or the credential store fails or
    /// holds something damaged.
    pub fn unlock(
        &self,
        password: &Secret,
        lasts: Duration,
        settings: &[u8],
        judge: impl FnOnce(bool),
    ) -> Result<()> {
        let keys = self.read_record(password)?;
        let signed = self.inner.get(SIGNATURE)?;
        judge(signed.is_some_and(|s| {
            [Some(&keys.key), keys.old.as_ref()]
                .into_iter()
                .flatten()
                .any(|key| verify_tag(key, settings, s.expose()))
        }));
        self.hold(keys, lasts);
        Ok(())
    }

    /// The tag over the settings file, made with a key only the password
    /// leads to. Kept with [`Vault::keep_signature`] once the file is saved.
    ///
    /// # Errors
    ///
    /// The vault is locked.
    pub fn sign(&self, settings: &[u8]) -> Result<String> {
        Ok(tag(&self.keys()?.key, settings))
    }

    /// # Errors
    ///
    /// The credential store fails.
    pub fn keep_signature(&self, tag: String) -> Result<()> {
        self.inner.set(SIGNATURE, Secret::new(tag))
    }

    /// Whether a value is stored under `name`. Needs no password.
    ///
    /// # Errors
    ///
    /// The credential store fails.
    pub fn has(&self, name: &str) -> Result<bool> {
        Ok(self.inner.get(name)?.is_some())
    }

    /// A new password, and a new vault key for every value in `names`: the
    /// old password and whatever was learned with it open nothing that is
    /// stored from now on. `settings` are signed with the new key.
    ///
    /// The one write of the record makes the change. Before it the old
    /// password works; after it the new one does, and the record still
    /// holds the old key until [`Vault::finish_change`] got through.
    ///
    /// # Errors
    ///
    /// The current password is wrong, the new one is too weak, the vault is
    /// locked with a change unfinished, or the credential store fails.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held the vault's lock.
    pub fn change_password(
        &self,
        current: &Secret,
        new: &Secret,
        names: &[String],
        settings: &[u8],
    ) -> Result<()> {
        check_password(new)?;
        let now = self.read_record(current)?;
        // An unfinished change first: the record has room for one old key.
        self.finish_change(names, settings)?;
        let mut key = Key::default();
        random(&mut *key)?;
        self.write_record(new, &key, Some(&now.key))?;
        if let Some(open) = self.open.write().expect("vault lock poisoned").as_mut() {
            open.keys = Keys {
                key,
                old: Some(now.key),
            };
        }
        if let Err(e) = self.finish_change(names, settings) {
            tracing::warn!("the new password holds; re-encrypting goes on at the next unlock: {e}");
        }
        Ok(())
    }

    /// Seal every value in `names` under the current key and forget the one
    /// before. Does nothing when no password change is unfinished.
    ///
    /// # Errors
    ///
    /// The vault is locked, or the credential store fails.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held the vault's lock.
    pub fn finish_change(&self, names: &[String], settings: &[u8]) -> Result<()> {
        let keys = self.keys()?;
        let Some(old) = &keys.old else {
            return Ok(());
        };
        for name in names {
            let Stored::Sealed(bytes) = self.stored(name)? else {
                continue;
            };
            if decrypt(&keys.key, name, &bytes).is_some() {
                continue;
            }
            if let Some(value) = decrypt(old, name, &bytes) {
                self.set(name, value)?;
            } else {
                tracing::warn!("a stored value cannot be read and stays as it is");
            }
        }
        self.keep_signature(self.sign(settings)?)?;
        let mut record = self.record()?;
        (record.old_nonce, record.old_key) = (None, None);
        self.keep_record(&record)?;
        if let Some(open) = self.open.write().expect("vault lock poisoned").as_mut() {
            open.keys.old = None;
        }
        Ok(())
    }

    /// Forget the key. `false`: there was none.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held the vault's lock.
    pub fn lock(&self) -> bool {
        self.open
            .write()
            .expect("vault lock poisoned")
            .take()
            .is_some()
    }

    /// Change how long this unlock lasts, counted from when it began.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held the vault's lock.
    pub fn set_lifetime(&self, lasts: Duration) {
        if let Some(open) = self.open.write().expect("vault lock poisoned").as_mut() {
            open.lasts = lasts;
        }
    }

    /// Delete the password and with it the vault key. Values left behind
    /// can never be read again.
    ///
    /// # Errors
    ///
    /// The credential store fails.
    pub fn destroy(&self) -> Result<()> {
        self.lock();
        self.inner.delete(SIGNATURE)?;
        self.inner.delete(RECORD)?;
        self.exists.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn hold(&self, keys: Keys, lasts: Duration) {
        *self.open.write().expect("vault lock poisoned") = Some(Open {
            keys,
            since_wall: Utc::now(),
            since_mono: Instant::now(),
            lasts,
        });
    }

    fn keys(&self) -> Result<Keys> {
        let open = self.open.read().expect("vault lock poisoned");
        open.as_ref()
            .filter(|o| !o.over(Utc::now(), Instant::now()))
            .map(|o| Keys {
                key: o.keys.key.clone(),
                old: o.keys.old.clone(),
            })
            .ok_or_else(|| WardenError::Keychain("agentkeys is locked".into()))
    }

    fn write_record(&self, password: &Secret, key: &Key, old: Option<&Key>) -> Result<()> {
        let mut salt = [0u8; 16];
        random(&mut salt)?;
        let wrapper = derive(password, &salt, self.kdf)?;
        let (nonce, ciphertext) = seal(&wrapper, RECORD_AAD, &**key)?;
        let old = old.map(|old| seal(key, OLD_AAD, &**old)).transpose()?;
        let record = Record {
            version: 1,
            memory_kib: self.kdf.memory_kib,
            passes: self.kdf.passes,
            lanes: self.kdf.lanes,
            salt: B64.encode(salt),
            nonce: B64.encode(nonce),
            key: B64.encode(ciphertext),
            old_nonce: old.as_ref().map(|(nonce, _)| B64.encode(nonce)),
            old_key: old.map(|(_, sealed)| B64.encode(sealed)),
        };
        self.keep_record(&record)
    }

    fn keep_record(&self, record: &Record) -> Result<()> {
        let json = serde_json::to_string(record).map_err(|_| damaged())?;
        self.inner.set(RECORD, Secret::new(json))
    }

    fn record(&self) -> Result<Record> {
        let stored = self
            .inner
            .get(RECORD)?
            .ok_or_else(|| invalid("no password is set yet"))?;
        serde_json::from_str(stored.expose()).map_err(|_| damaged())
    }

    fn read_record(&self, password: &Secret) -> Result<Keys> {
        let r = self.record()?;
        if r.version != 1 {
            return Err(invalid(
                "the password was saved by a newer agentkeys; update the app",
            ));
        }
        let kdf = Kdf {
            memory_kib: r.memory_kib,
            passes: r.passes,
            lanes: r.lanes,
        };
        // An edited entry must not make the app eat all memory.
        if kdf.memory_kib > 1024 * 1024 || kdf.passes > 16 || kdf.lanes > 16 {
            return Err(damaged());
        }
        let decode = |s: &str| B64.decode(s).map_err(|_| damaged());
        let wrapper = derive(password, &decode(&r.salt)?, kdf)?;
        let plain = open(&wrapper, RECORD_AAD, &decode(&r.nonce)?, &decode(&r.key)?)
            .ok_or_else(|| invalid(WRONG_PASSWORD))?;
        let key = to_key(&plain)?;
        let old = match (&r.old_nonce, &r.old_key) {
            (Some(nonce), Some(sealed)) => {
                let plain = open(&key, OLD_AAD, &decode(nonce)?, &decode(sealed)?);
                Some(to_key(&plain.ok_or_else(damaged)?)?)
            }
            _ => None,
        };
        Ok(Keys { key, old })
    }

    /// The sealed bytes of a value, put back together. An error is the
    /// store's: the value may well be there.
    fn stored(&self, name: &str) -> Result<Stored> {
        let Some(head) = self.inner.get(name)? else {
            return Ok(Stored::Missing);
        };
        let first = head
            .expose()
            .strip_prefix(FORMAT)
            .and_then(|rest| rest.splitn(3, '.').nth(2));
        let Some(mut text) = first.map(str::to_string) else {
            return Ok(Stored::Damaged);
        };
        for part in Self::other_parts(name, head.expose()) {
            match self.inner.get(&part)? {
                Some(chunk) => text.push_str(chunk.expose()),
                None => return Ok(Stored::Damaged),
            }
        }
        Ok(B64.decode(text).map_or(Stored::Damaged, Stored::Sealed))
    }

    /// The entries after the first that `head` says its value is spread over.
    fn other_parts(name: &str, head: &str) -> Vec<String> {
        let mut fields = head.strip_prefix(FORMAT).unwrap_or("").splitn(3, '.');
        let count: usize = fields.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let generation = fields.next().unwrap_or("");
        // '#' is in no secret's name, so a part can collide with no value.
        (1..count.min(MAX_PARTS))
            .map(|i| format!("{name}#{generation}.{i}"))
            .collect()
    }

    /// Best effort: a part nothing points to is unreadable clutter.
    fn drop_parts(&self, parts: &[String]) {
        for part in parts {
            if let Err(e) = self.inner.delete(part) {
                tracing::warn!("could not delete an old part of a value: {e}");
            }
        }
    }
}

impl KeychainStore for Vault {
    fn set(&self, name: &str, value: Secret) -> Result<()> {
        if !name.starts_with(SEALED) {
            return self.inner.set(name, value);
        }
        let key = self.keys()?.key;
        if value.expose().len() > MAX_VALUE_BYTES {
            return Err(invalid(&format!(
                "this value is too long: at most {MAX_VALUE_BYTES} characters"
            )));
        }
        let (nonce, sealed) = seal(&key, name.as_bytes(), value.expose().as_bytes())?;
        let text = B64.encode([&nonce[..], &sealed].concat());
        let chunks: Vec<&str> = text
            .as_bytes()
            .chunks(PART)
            .map(|c| std::str::from_utf8(c).unwrap_or_default())
            .collect();
        let mut tag = [0u8; 8];
        random(&mut tag)?;
        let generation = crate::hex(&tag);
        let head = format!("{FORMAT}{}.{generation}.{}", chunks.len(), chunks[0]);
        // New parts under new names first, then the head that points to
        // them: a failure on the way leaves the old value whole.
        let old = self.inner.get(name)?;
        let parts = Self::other_parts(name, &head);
        let written = parts
            .iter()
            .zip(&chunks[1..])
            .try_for_each(|(part, chunk)| self.inner.set(part, Secret::new((*chunk).to_string())))
            .and_then(|()| self.inner.set(name, Secret::new(head)));
        match (written, old) {
            (Err(e), _) => {
                self.drop_parts(&parts);
                Err(e)
            }
            (Ok(()), Some(old)) => {
                self.drop_parts(&Self::other_parts(name, old.expose()));
                Ok(())
            }
            (Ok(()), None) => Ok(()),
        }
    }

    fn get(&self, name: &str) -> Result<Option<Secret>> {
        if !name.starts_with(SEALED) {
            return self.inner.get(name);
        }
        let keys = self.keys()?;
        let bytes = match self.stored(name)? {
            Stored::Missing => return Ok(None),
            Stored::Damaged => return Err(damaged()),
            Stored::Sealed(bytes) => bytes,
        };
        [Some(&keys.key), keys.old.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|key| decrypt(key, name, &bytes))
            .map(Some)
            .ok_or_else(damaged)
    }

    fn delete(&self, name: &str) -> Result<()> {
        let parts = if name.starts_with(SEALED) {
            self.inner
                .get(name)?
                .map(|head| Self::other_parts(name, head.expose()))
                .unwrap_or_default()
        } else {
            vec![]
        };
        self.inner.delete(name)?;
        self.drop_parts(&parts);
        Ok(())
    }

    fn list_names(&self) -> Result<Vec<String>> {
        self.inner.list_names()
    }
}

/// HMAC-SHA256 of the settings under a key derived from the vault key.
fn settings_mac(key: &Key, settings: &[u8]) -> Hmac<Sha256> {
    let mac = |key: &[u8], data: &[u8]| {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any length");
        mac.update(data);
        mac
    };
    let derived = Zeroizing::new(
        mac(&**key, b"agentkeys settings v1")
            .finalize()
            .into_bytes()
            .to_vec(),
    );
    mac(&derived, settings)
}

/// The tag over the settings, as lowercase hex.
fn tag(key: &Key, settings: &[u8]) -> String {
    crate::hex(&settings_mac(key, settings).finalize().into_bytes())
}

/// Whether `stored_hex` is the tag over `settings`, compared in constant
/// time.
fn verify_tag(key: &Key, settings: &[u8], stored_hex: &str) -> bool {
    from_hex(stored_hex)
        .is_some_and(|stored| settings_mac(key, settings).verify_slice(&stored).is_ok())
}

/// 32 bytes from exactly 64 hex digits.
fn from_hex(text: &str) -> Option<[u8; 32]> {
    let digits = text.as_bytes();
    let mut out = [0u8; 32];
    if digits.len() != 2 * out.len() {
        return None;
    }
    let digit = |d: u8| char::from(d).to_digit(16);
    for (byte, pair) in out.iter_mut().zip(digits.as_chunks::<2>().0) {
        *byte = u8::try_from(digit(pair[0])? * 16 + digit(pair[1])?).ok()?;
    }
    Some(out)
}

fn to_key(bytes: &[u8]) -> Result<Key> {
    let mut key = Key::default();
    if bytes.len() != key.len() {
        return Err(damaged());
    }
    key.copy_from_slice(bytes);
    Ok(key)
}

/// The value sealed in `bytes` (nonce, then ciphertext) under `name`.
fn decrypt(key: &Key, name: &str, bytes: &[u8]) -> Option<Secret> {
    let (nonce, sealed) = bytes.split_at_checked(24)?;
    let plain = open(key, name.as_bytes(), nonce, sealed)?;
    let value = std::str::from_utf8(&plain).ok()?;
    Some(Secret::new(value.to_string()))
}

fn check_password(password: &Secret) -> Result<()> {
    // Room for every character from the start: growing would leave copies
    // behind that nothing wipes.
    let mut chars = Zeroizing::new(Vec::<u32>::with_capacity(password.expose().len()));
    chars.extend(password.expose().chars().map(u32::from));
    if chars.len() < MIN_PASSWORD {
        return Err(invalid(&format!(
            "use a password of at least {MIN_PASSWORD} characters"
        )));
    }
    let lower = Zeroizing::new(password.expose().to_lowercase());
    // One short piece over and over: "aaaaaaaaaa", "abc123abc123".
    let repeated = (1..=chars.len() / 2).any(|unit| {
        chars
            .iter()
            .zip(&chars[unit..])
            .all(|(first, next)| first == next)
    });
    let walk = WALKS.iter().any(|walk| {
        walk.contains(lower.as_str()) || walk.chars().rev().collect::<String>().contains(&*lower)
    });
    if repeated || walk || COMMON.contains(&lower.as_str()) {
        return Err(invalid(
            "this password is too easy to guess; use a few words that do not belong together",
        ));
    }
    Ok(())
}

fn derive(password: &Secret, salt: &[u8], kdf: Kdf) -> Result<Key> {
    let failed = |_| WardenError::Keychain("could not derive a key from the password".into());
    let params = Params::new(kdf.memory_kib, kdf.passes, kdf.lanes, Some(32)).map_err(failed)?;
    // Wiped on every way out.
    let mut memory = Zeroizing::new(vec![Block::default(); params.block_count()]);
    let mut key = Key::default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(
            password.expose().as_bytes(),
            salt,
            &mut *key,
            memory.as_mut_slice(),
        )
        .map_err(failed)?;
    Ok(key)
}

/// Encrypt under a fresh random nonce.
fn seal(key: &Key, aad: &[u8], plain: &[u8]) -> Result<([u8; 24], Vec<u8>)> {
    let mut nonce = [0u8; 24];
    random(&mut nonce)?;
    let cipher = XChaCha20Poly1305::new((&**key).into());
    let sealed = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad })
        .map_err(|_| WardenError::Keychain("could not encrypt the value".into()))?;
    Ok((nonce, sealed))
}

/// `None`: wrong key, or the data or its name is not what was sealed.
fn open(key: &Key, aad: &[u8], nonce: &[u8], sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    if nonce.len() != 24 {
        return None;
    }
    XChaCha20Poly1305::new((&**key).into())
        .decrypt(XNonce::from_slice(nonce), Payload { msg: sealed, aad })
        .ok()
        .map(Zeroizing::new)
}

fn random(bytes: &mut [u8]) -> Result<()> {
    getrandom::fill(bytes).map_err(|e| WardenError::Keychain(e.to_string()))
}

fn invalid(message: &str) -> WardenError {
    WardenError::Validation(message.into())
}

fn damaged() -> WardenError {
    WardenError::Keychain(
        "a stored value cannot be read; the user must enter the secret again in agentkeys".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcp_warden_core::keychain::memory::InMemoryKeychain;

    const CHEAP: Kdf = Kdf {
        memory_kib: 8,
        passes: 1,
        lanes: 1,
    };
    const HOUR: Duration = Duration::from_secs(3600);

    fn vault() -> (Vault, Arc<InMemoryKeychain>) {
        let kc = Arc::new(InMemoryKeychain::new());
        let vault = Vault::new(kc.clone(), CHEAP).unwrap();
        vault
            .create(&Secret::new("long enough pw".into()), HOUR)
            .unwrap();
        (vault, kc)
    }

    fn raw(kc: &InMemoryKeychain, name: &str) -> String {
        kc.get(name).unwrap().unwrap().expose().to_string()
    }

    #[test]
    fn either_clock_ends_the_unlock() {
        let open = Open {
            keys: Keys {
                key: Key::default(),
                old: None,
            },
            since_wall: Utc::now(),
            since_mono: Instant::now(),
            lasts: HOUR,
        };
        let (wall, mono) = (open.since_wall, open.since_mono);
        assert!(!open.over(wall, mono));
        // Slept: only the wall clock moved. Clock turned back: only the
        // monotonic one did.
        assert!(open.over(wall + HOUR, mono));
        assert!(open.over(wall - HOUR, mono + HOUR));
    }

    #[test]
    fn long_values_are_split_to_fit_windows() {
        let (vault, kc) = vault();
        for len in [1, 860, 1000, 4000, MAX_VALUE_BYTES] {
            let value = "k".repeat(len);
            vault.set("secret/a", Secret::new(value.clone())).unwrap();
            assert_eq!(vault.get("secret/a").unwrap().unwrap().expose(), value);
            let head = raw(&kc, "secret/a");
            let mut all = vec![head.clone()];
            all.extend(
                Vault::other_parts("secret/a", &head)
                    .iter()
                    .map(|p| raw(&kc, p)),
            );
            for entry in all {
                assert!(entry.encode_utf16().count() * 2 <= 2560, "{len}");
            }
        }
        let parts = Vault::other_parts("secret/a", &raw(&kc, "secret/a"));
        assert_ne!(parts, Vec::<String>::new());
        // A shorter value, and then none, leave no part behind.
        vault.set("secret/a", Secret::new("short".into())).unwrap();
        assert!(parts.iter().all(|p| kc.get(p).unwrap().is_none()));
        let err = vault
            .set("secret/a", Secret::new("k".repeat(MAX_VALUE_BYTES + 1)))
            .unwrap_err();
        assert!(err.to_string().contains("too long"), "{err}");
        assert_eq!(vault.get("secret/a").unwrap().unwrap().expose(), "short");
        vault.delete("secret/a").unwrap();
        assert!(kc.get("secret/a").unwrap().is_none());
    }

    #[test]
    fn a_value_is_bound_to_its_name_and_never_sealed_the_same_way_twice() {
        let (vault, kc) = vault();
        vault.set("secret/a", Secret::new("value".into())).unwrap();
        let first = raw(&kc, "secret/a");
        vault.set("secret/a", Secret::new("value".into())).unwrap();
        assert_ne!(first, raw(&kc, "secret/a"));
        kc.set("secret/b", Secret::new(first)).unwrap();
        assert!(vault.get("secret/b").is_err());
        // A value written past the vault is not taken for a secret's.
        kc.set("secret/c", Secret::new("plain".into())).unwrap();
        assert!(vault.get("secret/c").is_err());
        // Other entries pass through, locked or not.
        vault.lock();
        vault.set("stamp/x", Secret::new("as is".into())).unwrap();
        assert_eq!(raw(&kc, "stamp/x"), "as is");
        let err = vault.get("secret/a").unwrap_err().to_string();
        assert!(err.contains("locked") && !err.contains("secret/"), "{err}");
        assert!(vault.set("secret/a", Secret::new("v".into())).is_err());
    }

    #[test]
    fn only_the_right_tag_verifies() {
        let key = Key::default();
        let good = tag(&key, b"settings");
        assert!(verify_tag(&key, b"settings", &good));
        assert!(!verify_tag(&key, b"other settings", &good));
        for wrong_length in ["", &good[..62], &format!("{good}00")] {
            assert!(!verify_tag(&key, b"settings", wrong_length));
        }
        for bad_digit in ["g", "+", " "] {
            let bad = format!("{}{bad_digit}", &good[..63]);
            assert!(!verify_tag(&key, b"settings", &bad), "{bad}");
        }
        assert!(!verify_tag(&key, b"settings", &"\u{e9}".repeat(32)));
        let bytes = from_hex(&good).unwrap();
        for bit in 0..256 {
            let mut flipped = bytes;
            flipped[bit / 8] ^= 1 << (bit % 8);
            assert!(!verify_tag(&key, b"settings", &crate::hex(&flipped)));
        }
    }

    #[test]
    fn easy_passwords_are_refused() {
        for bad in [
            "short pw",
            "password123",
            "Password1234",
            "aaaaaaaaaa",
            "abcabcabcabc",
            "1212121212",
            "0123456789",
            "9876543210",
            "qwertyuiop",
            "abcdefghijk",
        ] {
            let err = check_password(&Secret::new(bad.into())).unwrap_err();
            assert!(matches!(err, WardenError::Validation(_)), "{bad}");
        }
        for good in ["correct horse battery", "my password is 7 cats"] {
            check_password(&Secret::new(good.into())).unwrap();
        }
    }

    /// How long an unlock takes with the real parameters:
    /// `cargo test --release -p agentkeys-broker -- --ignored --nocapture`.
    #[test]
    #[ignore = "slow in debug builds; a measurement"]
    fn default_cost() {
        let start = Instant::now();
        derive(&Secret::new("password".into()), &[1; 16], Kdf::default()).unwrap();
        println!("argon2id: {:?}", start.elapsed());
    }
}
