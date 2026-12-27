//! What a person set up: secrets, roles, and what each role may do.

use mcp_warden_core::config::{Config, Preset, anchored_regex};
use mcp_warden_core::error::{Result, WardenError};
use mcp_warden_core::keychain::KeychainStore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

const READ: [&str; 2] = ["GET", "HEAD"];
const WRITE: [&str; 4] = ["POST", "PUT", "PATCH", "DELETE"];

/// The largest answer of an API an agent is given. Larger ones would stay in
/// the app's memory for good, and fill the agent's context.
pub const MAX_ANSWER_BYTES: u64 = 1024 * 1024;

/// How long "allow for 15 minutes" lasts.
pub const WINDOW_SECONDS: u64 = 15 * 60;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
    /// How long unlocking lasts. `None`: the default. First, because TOML
    /// wants plain values before tables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlock_minutes: Option<u32>,
    /// Turn off background release update checks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_update_check: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret: Vec<SecretEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub role: Vec<Role>,
}

/// A secret and the one place it may be sent. The value itself is only in
/// the OS credential store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The project it belongs to. `None`: global, any project's roles may
    /// be granted it (none gets it by itself).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The API it is for, such as `https://api.github.com`.
    pub base_url: String,
    /// Paths it may be used on, as whole-path patterns. Empty: every path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// Ask every time, even for a role that is set to `allow`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always_ask: bool,
    /// Send bodies as `application/x-www-form-urlencoded`, not JSON.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub form: bool,
    pub send: SendAs,
    /// Fixed headers sent with every request. Not secret: kept and shown in
    /// clear. Only the person sets them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

/// How the API expects the secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum SendAs {
    /// `Authorization: Bearer <secret>`
    Bearer,
    /// `<name>: <prefix><secret>`
    Header {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
    },
    /// HTTP Basic, the secret as the password.
    Basic { username: String },
    /// `?<name>=<secret>`
    Query { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub project: String,
    pub name: String,
    /// SHA-256 of the role's token, hex. The token is shown once and not kept.
    pub token_sha256: String,
    /// Whether a question may also be answered in the agent's terminal.
    #[serde(default = "yes")]
    pub terminal: bool,
    /// Other roles of the project, by name, whose access every session of
    /// this role has too. Their own `also` does not count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    /// By secret name. No entry: no access.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grants: BTreeMap<String, Grant>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// GET and HEAD.
    #[serde(default)]
    pub read: Level,
    /// POST, PUT, PATCH and DELETE.
    #[serde(default)]
    pub write: Level,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Off,
    Ask,
    Allow,
}

impl SecretEntry {
    /// The entry in the OS credential store that holds the value. It names
    /// everything that decides where and how the value may go, and the vault
    /// seals the value to this name: under other settings there is no value.
    #[expect(
        clippy::missing_panics_doc,
        reason = "strings and booleans always serialise"
    )]
    #[must_use]
    pub fn keychain_name(&self) -> String {
        let v1 = (
            "agentkeys binding v1",
            &self.name,
            &self.base_url,
            &self.send,
            &self.project,
            &self.paths,
            self.always_ask,
        );
        // Without the newer settings the name stays what it was.
        let settings = if self.headers.is_empty() && !self.form {
            serde_json::to_vec(&v1)
        } else {
            serde_json::to_vec(&("agentkeys binding v2", v1, &self.headers, self.form))
        }
        .expect("strings and booleans always serialise");
        let hash = crate::hex(&Sha256::digest(settings));
        // '@' is in no secret's name.
        format!("secret/{}@{hash}", self.name)
    }

    fn preset(&self, name: &str, methods: &[&str], level: Level) -> Result<Preset> {
        let secret = self.keychain_name();
        let auth = match &self.send {
            SendAs::Bearer => json!({ "type": "bearer", "secret": secret }),
            SendAs::Header { name, prefix } => {
                json!({ "type": "header", "name": name, "prefix": prefix, "secret": secret })
            }
            SendAs::Basic { username } => {
                json!({ "type": "basic", "username": username, "secret": secret })
            }
            SendAs::Query { name } => json!({ "type": "query", "name": name, "secret": secret }),
        };
        let is_auto = level == Level::Allow && !self.always_ask;
        // From JSON, so that a field added upstream takes its own default.
        serde_json::from_value(json!({
            "name": name,
            "type": "http",
            "description": self.description,
            "base_url": self.base_url,
            "auth": auth,
            "allowed_paths": self.paths,
            "allowed_methods": methods,
            "approval": if is_auto { "auto" } else { "prompt" },
            "approval_window_seconds": (!self.always_ask).then_some(WINDOW_SECONDS),
            "max_response_bytes": MAX_ANSWER_BYTES,
            "headers": self.headers,
            "form": self.form,
        }))
        .map_err(|e| WardenError::Config(e.to_string()))
    }
}

impl Role {
    #[must_use]
    pub fn id(&self) -> String {
        role_id(&self.project, &self.name)
    }
}

#[must_use]
pub fn role_id(project: &str, name: &str) -> String {
    format!("{project}/{name}")
}

impl Book {
    #[must_use]
    pub fn role(&self, id: &str) -> Option<&Role> {
        self.role.iter().find(|r| r.id() == id)
    }

    #[must_use]
    pub fn secret(&self, name: &str) -> Option<&SecretEntry> {
        self.secret.iter().find(|s| s.name == name)
    }

    /// `role` as a session holds it: its own grants and those of its `also`
    /// roles and of `extra` (role ids), per secret the higher level of read
    /// and of write. `None`: one of them is no role of this project.
    #[must_use]
    pub fn merged(&self, role: &Role, extra: &[String]) -> Option<Role> {
        let mut out = role.clone();
        let also = role.also.iter().map(|name| role_id(&role.project, name));
        for id in also.chain(extra.iter().cloned()) {
            let more = self.role(&id).filter(|r| r.project == role.project)?;
            for (secret, grant) in &more.grants {
                let held = out.grants.entry(secret.clone()).or_default();
                held.read = held.read.max(grant.read);
                held.write = held.write.max(grant.write);
            }
        }
        Some(out)
    }

    /// The grants of `role` itself that give anything: of secrets that are
    /// there and that its project may be granted.
    #[must_use]
    pub fn reached(&self, role: &Role) -> BTreeMap<String, Grant> {
        role.grants
            .iter()
            .filter(|(name, _)| self.secret(name).is_some_and(|s| reaches(s, &role.project)))
            .map(|(name, grant)| (name.clone(), *grant))
            .collect()
    }

    /// What `role` may do, as the presets mcp-warden enforces. A grant of a
    /// secret that is gone, or that belongs to another project, gives
    /// nothing, whatever the file says.
    ///
    /// # Errors
    ///
    /// A secret's settings do not make a preset.
    pub fn presets(&self, role: &Role) -> Result<Vec<Preset>> {
        let mut out = Vec::new();
        for (name, grant) in &role.grants {
            let Some(secret) = self.secret(name).filter(|s| reaches(s, &role.project)) else {
                continue;
            };
            // One preset for both only when nothing is asked: an "allow for
            // a while" given for reading must never cover a change.
            if (grant.read, grant.write) == (Level::Allow, Level::Allow) {
                let methods: Vec<&str> = READ.into_iter().chain(WRITE).collect();
                out.push(secret.preset(name, &methods, Level::Allow)?);
                continue;
            }
            if grant.read != Level::Off {
                out.push(secret.preset(&format!("{name}.read"), &READ, grant.read)?);
            }
            if grant.write != Level::Off {
                out.push(secret.preset(&format!("{name}.write"), &WRITE, grant.write)?);
            }
        }
        Ok(out)
    }

    /// Everything the app may save must hold here; `kc` must already have
    /// every secret's value.
    ///
    /// # Errors
    ///
    /// Something in the book breaks a rule; the message says which.
    pub fn validate(&self, kc: &dyn KeychainStore) -> Result<()> {
        let mut seen = HashSet::new();
        for s in &self.secret {
            check_name("secret name", &s.name)?;
            if let Some(p) = &s.project {
                check_name("project", p)?;
            }
            if !seen.insert(&s.name) {
                return bad(format!("there is already a secret named '{}'", s.name));
            }
            if let Ok(url) = url::Url::parse(&s.base_url)
                && (!url.username().is_empty()
                    || url.password().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some())
            {
                return bad("the API address must not contain a login, '?' or '#'".into());
            }
            for path in &s.paths {
                if anchored_regex(path).is_err() {
                    return bad(format!("'{path}' is not a valid path pattern"));
                }
            }
            if let SendAs::Header { name, .. } = &s.send
                && (name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
            {
                return bad("the header name may use letters, digits, - and _".into());
            }
        }
        // mcp-warden's own checks: https only, a known method, no reserved
        // entry, and a value in the credential store.
        let all = READ.into_iter().chain(WRITE).collect::<Vec<_>>();
        Config {
            preset: self
                .secret
                .iter()
                .map(|s| s.preset(&s.name, &all, Level::Ask))
                .collect::<Result<_>>()?,
            ..Config::default()
        }
        .validate(kc)?;

        let (mut ids, mut tokens) = (HashSet::new(), HashSet::new());
        for r in &self.role {
            check_name("project", &r.project)?;
            check_name("role name", &r.name)?;
            if !ids.insert(r.id()) {
                return bad(format!(
                    "{} already has a role named '{}'",
                    r.project, r.name
                ));
            }
            if r.token_sha256.len() != 64 || !tokens.insert(&r.token_sha256) {
                return bad(format!("role '{}' has no valid token of its own", r.id()));
            }
            let mut also = HashSet::new();
            for name in &r.also {
                if *name == r.name
                    || !also.insert(name)
                    || self.role(&role_id(&r.project, name)).is_none()
                {
                    return bad(format!(
                        "role '{}' can only also have other roles of its project, each once",
                        r.id()
                    ));
                }
            }
            for name in r.grants.keys() {
                match self.secret(name) {
                    None => return bad(format!("role '{}': no secret named '{name}'", r.id())),
                    Some(s) if !reaches(s, &r.project) => {
                        return bad(format!(
                            "'{name}' belongs to another project, so '{}' cannot use it",
                            r.id()
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
        Ok(())
    }
}

fn yes() -> bool {
    true
}

/// Whether roles of `project` may be granted `s`.
fn reaches(s: &SecretEntry, project: &str) -> bool {
    s.project.as_deref().is_none_or(|p| p == project)
}

/// Lowercase letters, digits, - and _: names go into preset names, prompts,
/// shell commands and credential-store entries. No '.', which separates
/// `.read` and `.write`, and no '/', which separates project and role.
///
/// # Errors
///
/// `name` is not such a name.
pub fn check_name(what: &str, name: &str) -> Result<()> {
    let ok = (1..=40).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if ok {
        return Ok(());
    }
    bad(format!(
        "{what}: use 1 to 40 lowercase letters, digits, - or _, starting with a letter or digit"
    ))
}

fn bad<T>(message: String) -> Result<T> {
    Err(WardenError::Validation(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(extra: &serde_json::Value) -> SecretEntry {
        let mut v = json!({
            "name": "shop",
            "project": "web",
            "base_url": "https://api.example.com",
            "paths": ["/v1/.*"],
            "send": { "type": "header", "name": "x-api-key" },
        });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    /// Stored values are sealed to this name: an entry without the newer
    /// settings must keep the one it had in 0.1.5.
    #[test]
    fn the_name_of_a_stored_value_does_not_change() {
        assert_eq!(
            entry(&json!({})).keychain_name(),
            "secret/shop@51dcc38cad3a776454b72355808f846faf473aaf757f7e3d7af01c91a66fba2a"
        );
    }

    #[test]
    fn each_newer_setting_changes_the_name() {
        let old = entry(&json!({})).keychain_name();
        let form = entry(&json!({ "form": true })).keychain_name();
        let one = entry(&json!({ "headers": { "x-v": "1" } })).keychain_name();
        let two = entry(&json!({ "headers": { "x-v": "2" } })).keychain_name();
        let names = HashSet::from([old, form, one, two]);
        assert_eq!(names.len(), 4);
    }

    #[test]
    fn a_role_without_also_is_written_back_the_same() {
        let file = "[[role]]\nproject = \"shop\"\nname = \"reader\"\ntoken_sha256 = \"x\"\n\
                    terminal = true\n";
        let book: Book = toml::from_str(file).unwrap();
        assert_eq!(book.role[0].also.len(), 0);
        assert_eq!(toml::to_string(&book).unwrap(), file);
    }

    #[test]
    fn a_settings_file_of_0_1_5_loads_and_is_written_back_the_same() {
        let file = "[[secret]]\nname = \"shop\"\nbase_url = \"https://api.example.com\"\n\n\
                    [secret.send]\ntype = \"bearer\"\n";
        let book: Book = toml::from_str(file).unwrap();
        assert!(book.secret[0].headers.is_empty() && !book.secret[0].form);
        assert_eq!(toml::to_string(&book).unwrap(), file);
    }
}
