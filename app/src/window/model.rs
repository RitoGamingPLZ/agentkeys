//! The rules of the main window, without a window: what each screen shows and
//! what a form sends.

use crate::shared::text::{block, line};
use agentkeys_channel::{Hidden, Pending, PendingKind};
use chrono::{DateTime, Local, TimeZone, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// What the core says, as `overview` returns it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Overview {
    pub ready: bool,
    pub problem: Option<String>,
    pub paused: bool,
    pub changed_outside: bool,
    pub autostart: bool,
    pub url: String,
    pub folder: String,
    pub version: String,
    /// "new", "locked" or "unlocked".
    pub vault: String,
    pub unlocked_until: Option<DateTime<Utc>>,
    pub unlock_minutes: u32,
    pub secrets: Vec<Secret>,
    pub roles: Vec<Role>,
    pub pending: Vec<Pending>,
    pub port_warning: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Secret {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub project: Option<String>,
    pub base_url: String,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub always_ask: bool,
    pub send: SendAs,
    #[serde(default)]
    pub has_value: Option<bool>,
}

/// How the API expects the secret.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SendAs {
    Bearer,
    Header {
        name: String,
        #[serde(default)]
        prefix: Option<String>,
    },
    Basic {
        username: String,
    },
    Query {
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Role {
    pub id: String,
    pub project: String,
    pub name: String,
    pub grants: BTreeMap<String, Grant>,
    pub terminal: bool,
}

/// "off", "ask" or "allow" for each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Grant {
    #[serde(default)]
    pub read: Level,
    #[serde(default)]
    pub write: Level,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Off,
    Ask,
    Allow,
}

impl Level {
    /// As the three choices "No", "Ask me" and "Yes".
    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn from_index(i: i32) -> Level {
        match i {
            1 => Level::Ask,
            2 => Level::Allow,
            _ => Level::Off,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Ask => "ask",
            Level::Allow => "allow",
        }
    }
}

/// One recorded call.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Event {
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub client: Option<String>,
    pub preset: String,
    pub summary: String,
    pub decision: Option<String>,
    #[serde(default)]
    pub answered_in: Option<String>,
}

/// Addresses come from this list or from the person, never from an agent:
/// a wrong one would send the secret to someone else.
pub const SERVICES: &[(&str, &str, &str, Option<&str>)] = &[
    ("Cloudflare", "cloudflare", "https://api.cloudflare.com/client/v4", None),
    ("DigitalOcean", "digitalocean", "https://api.digitalocean.com/v2", None),
    ("GitHub", "github", "https://api.github.com", None),
    ("GitLab", "gitlab", "https://gitlab.com/api/v4", Some("PRIVATE-TOKEN")),
    ("Linear", "linear", "https://api.linear.app", Some("Authorization")),
    ("Neon", "neon", "https://console.neon.tech/api/v2", None),
    ("Netlify", "netlify", "https://api.netlify.com/api/v1", None),
    ("OpenAI", "openai", "https://api.openai.com/v1", None),
    ("OpenRouter", "openrouter", "https://openrouter.ai/api/v1", None),
    ("Render", "render", "https://api.render.com/v1", None),
    ("Resend", "resend", "https://api.resend.com", None),
    ("Sentry", "sentry", "https://sentry.io/api/0", None),
    ("Supabase (management)", "supabase", "https://api.supabase.com", None),
    ("Vercel", "vercel", "https://api.vercel.com", None),
];

/// The known service an agent asked for by name, if any.
pub fn guess_service(wanted: &str) -> Option<usize> {
    let wanted = wanted.to_lowercase();
    SERVICES.iter().position(|(label, ..)| {
        let first = label.split(' ').next().unwrap_or(label).to_lowercase();
        wanted.contains(&first)
    })
}

/// `base`, or `base-2` and so on when a secret has that name already.
pub fn free_name(secrets: &[Secret], base: &str) -> String {
    let taken = |name: &str| secrets.iter().any(|s| s.name == name);
    let mut name = base.to_string();
    let mut n = 2;
    while taken(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// The secret form, as typed.
#[derive(Default)]
pub struct SecretInput {
    pub name: String,
    pub project: String,
    pub value: Hidden,
    pub address: String,
    pub description: String,
    pub paths: String,
    pub always_ask: bool,
    /// Bearer, header, basic, query.
    pub how: i32,
    pub how_name: String,
    pub prefix: String,
}

/// The arguments of `save_secret`: the entry and the value, if one was typed.
pub fn secret_entry(f: SecretInput) -> (Value, Option<Hidden>) {
    let how_name = f.how_name.trim();
    let send = match f.how {
        1 => {
            let prefix = (!f.prefix.is_empty()).then_some(f.prefix.as_str());
            json!({"type": "header", "name": how_name, "prefix": prefix})
        }
        2 => json!({"type": "basic", "username": how_name}),
        3 => json!({"type": "query", "name": how_name}),
        _ => json!({"type": "bearer"}),
    };
    let project = Some(f.project.trim()).filter(|p| !p.is_empty());
    let paths: Vec<&str> = f.paths.split('\n').map(str::trim).filter(|p| !p.is_empty()).collect();
    let entry = json!({
        "name": f.name.trim(),
        "description": f.description.trim(),
        "project": project,
        "base_url": f.address.trim(),
        "paths": paths,
        "always_ask": f.always_ask,
        "send": send,
    });
    (entry, Some(f.value).filter(|v| !v.is_empty()))
}

/// The roles that may use a secret.
pub fn used_by<'a>(roles: &'a [Role], secret: &str) -> Vec<&'a str> {
    roles
        .iter()
        .filter(|r| r.grants.contains_key(secret))
        .map(|r| r.id.as_str())
        .collect()
}

pub fn access_summary(grants: &BTreeMap<String, Grant>) -> String {
    let word = |level: Level| match level {
        Level::Off => None,
        Level::Ask => Some("ask"),
        Level::Allow => Some("yes"),
    };
    let parts: Vec<String> = grants
        .iter()
        .filter_map(|(name, g)| {
            let bits: Vec<String> = [("read", g.read), ("change", g.write)]
                .into_iter()
                .filter_map(|(what, level)| word(level).map(|w| format!("{what} {w}")))
                .collect();
            (!bits.is_empty()).then(|| format!("{name} ({})", bits.join(", ")))
        })
        .collect();
    if parts.is_empty() {
        "No access".into()
    } else {
        parts.join(", ")
    }
}

fn matches(query: &str, texts: &[&str]) -> bool {
    query.is_empty() || texts.join(" ").to_lowercase().contains(query)
}

/// The secrets that match the search, by name.
pub fn found_secrets<'a>(o: &'a Overview, search: &str) -> Vec<&'a Secret> {
    let query = search.trim().to_lowercase();
    let mut found: Vec<&Secret> = o
        .secrets
        .iter()
        .filter(|s| {
            let project = s.project.as_deref().unwrap_or("global");
            matches(&query, &[&s.name, &s.description, &s.base_url, project])
        })
        .collect();
    found.sort_by_key(|s| (s.name.to_lowercase(), s.name.clone()));
    found
}

pub fn found_roles<'a>(o: &'a Overview, search: &str) -> Vec<&'a Role> {
    let query = search.trim().to_lowercase();
    let mut found: Vec<&Role> = o
        .roles
        .iter()
        .filter(|r| matches(&query, &[&r.id, &access_summary(&r.grants)]))
        .collect();
    found.sort_by_key(|r| (r.id.to_lowercase(), r.id.clone()));
    found
}

pub fn projects(o: &Overview) -> Vec<String> {
    let mut all: Vec<String> = o
        .roles
        .iter()
        .map(|r| r.project.clone())
        .chain(o.secrets.iter().filter_map(|s| s.project.clone()))
        .filter(|p| !p.is_empty())
        .collect();
    all.sort();
    all.dedup();
    all
}

/// Read and change for "Reader", "Builder", "Careful", "Trusted" and
/// "Nothing".
pub const KINDS: [(Level, Level); 5] = [
    (Level::Allow, Level::Off),
    (Level::Allow, Level::Ask),
    (Level::Ask, Level::Ask),
    (Level::Allow, Level::Allow),
    (Level::Off, Level::Off),
];

/// The secrets a role of `project` could have.
pub fn grantable<'a>(secrets: &'a [Secret], project: &str) -> Vec<&'a Secret> {
    secrets
        .iter()
        .filter(|s| s.project.as_deref().is_none_or(|p| p.is_empty() || p == project))
        .collect()
}

/// The `grants` argument: only those that give something.
pub fn grants_value(grants: &BTreeMap<String, Grant>) -> Value {
    let given: Map<String, Value> = grants
        .iter()
        .filter(|(_, g)| g.read != Level::Off || g.write != Level::Off)
        .map(|(name, g)| {
            (name.clone(), json!({"read": g.read.word(), "write": g.write.word()}))
        })
        .collect();
    Value::Object(given)
}

pub fn decision_text(event: &Event) -> String {
    let decision = event.decision.as_deref().unwrap_or("");
    let words = match decision {
        "approved" => "You allowed it",
        "auto" => "Allowed by role",
        "windowed" => "Within your 15 min",
        "denied" => "You denied it",
        "timeout" => "No answer",
        "refused" => "Not allowed",
        "failed" => "Could not ask",
        _ => "Waiting",
    };
    let place = match (decision, event.answered_in.as_deref()) {
        ("approved" | "denied", Some("app")) => " in the app",
        ("approved" | "denied", Some("terminal")) => " in the terminal",
        _ => "",
    };
    format!("{words}{place}")
}

/// "14:05" today, "Mon 14:05" otherwise, in this computer's time.
pub fn when<Z: TimeZone>(time: DateTime<Utc>, now: DateTime<Z>) -> String
where
    Z::Offset: std::fmt::Display,
{
    let time = time.with_timezone(&now.timezone());
    if time.date_naive() == now.date_naive() {
        time.format("%H:%M").to_string()
    } else {
        time.format("%a %H:%M").to_string()
    }
}

pub fn until_text(unlocked_until: Option<DateTime<Utc>>) -> String {
    unlocked_until.map_or(String::new(), |t| {
        format!("Unlocked until {}", when(t, Local::now()))
    })
}

pub fn event_time(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string()
}

/// Who asks.
pub fn asker(q: &Pending) -> String {
    crate::shared::text::asker(q)
}

/// Why the data cannot be shown.
pub fn problem_text(o: &Overview) -> String {
    o.problem
        .clone()
        .unwrap_or_else(|| "The data could not be opened.".into())
}

/// The check before a new password is sent; the core says why one is too weak.
pub fn password_problem(first: &str, again: &str, new: bool) -> Option<&'static str> {
    let short = first.chars().count() < 10;
    let what = match (short, first == again, new) {
        (true, _, false) => "Use at least 10 characters for the new password.",
        (true, _, true) => "Use at least 10 characters.",
        (false, false, false) => "The two new passwords are not the same.",
        (false, false, true) => "The two passwords are not the same.",
        _ => return None,
    };
    Some(what)
}

/// One way to connect an agent.
pub struct Way {
    pub label: &'static str,
    pub hint: &'static str,
    /// Holds the token: wiped when dropped.
    pub code: Hidden,
}

impl Way {
    /// The file it goes into holds the token.
    pub fn ignore_file(&self) -> bool {
        self.hint.contains("config") || self.hint.contains("json")
    }
}

/// The settings for each kind of agent. `token` is a role's, shown this once.
pub fn connect_ways(url: &str, token: &str) -> Vec<Way> {
    let auth = Hidden::new(format!("Bearer {token}"));
    let auth: &str = &auth;
    let pretty = |v: Value| Hidden::new(serde_json::to_string_pretty(&v).unwrap_or_default());
    let way = |label, hint, code: Hidden| Way { label, hint, code };
    vec![
        way(
            "Claude Code (also inside T3 Code)",
            "Run this in the project folder:",
            Hidden::new(format!(
                "claude mcp add --transport http agentkeys {url} --header \"Authorization: {auth}\""
            )),
        ),
        way(
            "Codex (also inside T3 Code)",
            "Put this in .codex/config.toml in the project folder. Codex must trust the project.",
            Hidden::new(format!(
                "[mcp_servers.agentkeys]\nurl = \"{url}\"\nhttp_headers = {{ Authorization = \"{auth}\" }}\ntool_timeout_sec = 150"
            )),
        ),
        way(
            "OpenCode",
            "Put this in opencode.json in the project folder:",
            pretty(json!({"mcp": {"agentkeys": {"type": "remote", "url": url, "oauth": false, "headers": {"Authorization": auth}, "timeout": 150000}}})),
        ),
        way(
            "Antigravity",
            "Put this in .agents/mcp_config.json in the project folder:",
            pretty(json!({"mcpServers": {"agentkeys": {"serverUrl": url, "headers": {"Authorization": auth}}}})),
        ),
        way(
            "Kimi",
            "Run this. Kimi then uses this role in every project:",
            Hidden::new(format!(
                "kimi mcp add --transport http --header \"Authorization:{auth}\" agentkeys {url}"
            )),
        ),
        way(
            "Another agent",
            "Most agents take this MCP setting:",
            pretty(json!({"mcpServers": {"agentkeys": {"type": "http", "url": url, "headers": {"Authorization": auth}}}})),
        ),
    ]
}

/// The lines of one row of the activity.
pub fn event_row(e: &Event) -> [String; 6] {
    [
        event_time(e.created_at),
        line(e.session.as_deref().unwrap_or("")),
        line(e.client.as_deref().unwrap_or("")),
        line(&e.preset),
        block(&e.summary),
        decision_text(e),
    ]
}

/// The key of a question in the window.
pub fn question_key(q: &Pending) -> String {
    format!("q{}", q.id)
}

/// Questions the window shows: all but the unlock ones.
pub fn questions(o: &Overview) -> impl Iterator<Item = &Pending> {
    o.pending
        .iter()
        .filter(|q| !matches!(q.kind, PendingKind::Unlock { .. }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(name: &str, project: Option<&str>) -> Secret {
        Secret {
            name: name.into(),
            description: String::new(),
            project: project.map(Into::into),
            base_url: "https://api.example.com".into(),
            paths: Vec::new(),
            always_ask: false,
            send: SendAs::Bearer,
            has_value: Some(true),
        }
    }

    #[test]
    fn a_form_becomes_the_entry_the_core_reads() {
        let (entry, value) = secret_entry(SecretInput {
            name: " gitlab ".into(),
            project: "  ".into(),
            value: Hidden::new(String::new()),
            address: " https://gitlab.com/api/v4 ".into(),
            paths: "/a\n\n  /b  \n".into(),
            how: 1,
            how_name: " PRIVATE-TOKEN ".into(),
            ..Default::default()
        });
        assert!(value.is_none());
        let entry: agentkeys_broker::SecretEntry = serde_json::from_value(entry).unwrap();
        assert_eq!(entry.name, "gitlab");
        assert_eq!(entry.project, None);
        assert_eq!(entry.paths, ["/a", "/b"]);
        for how in 0..4 {
            let (entry, _) = secret_entry(SecretInput {
                how,
                prefix: "token ".into(),
                ..Default::default()
            });
            serde_json::from_value::<agentkeys_broker::SecretEntry>(entry).unwrap();
        }
    }

    #[test]
    fn grants_without_access_are_left_out() {
        let grants = BTreeMap::from([
            ("a".to_string(), Grant { read: Level::Allow, write: Level::Ask }),
            ("b".to_string(), Grant::default()),
        ]);
        let value = grants_value(&grants);
        assert_eq!(value, json!({"a": {"read": "allow", "write": "ask"}}));
        let read: BTreeMap<String, agentkeys_broker::Grant> =
            serde_json::from_value(value).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(access_summary(&grants), "a (read yes, change ask)");
        assert_eq!(access_summary(&BTreeMap::new()), "No access");
    }

    #[test]
    fn the_service_is_guessed_by_name_and_names_stay_free() {
        assert_eq!(guess_service("Vercel logs"), Some(13));
        assert_eq!(guess_service("supabase"), Some(12));
        assert_eq!(guess_service("https://evil.example"), None);
        let secrets = [secret("github", None), secret("github-2", None)];
        assert_eq!(free_name(&secrets, "github"), "github-3");
        assert_eq!(free_name(&secrets, "neon"), "neon");
    }

    #[test]
    fn a_role_is_offered_global_secrets_and_those_of_its_project() {
        let secrets = [secret("a", None), secret("b", Some("shop")), secret("c", Some("blog"))];
        let names = |p| grantable(&secrets, p).iter().map(|s| s.name.as_str()).collect::<String>();
        assert_eq!(names("shop"), "ab");
        assert_eq!(names(""), "a");
    }

    #[test]
    fn password_checks_come_in_order() {
        assert_eq!(password_problem("short", "x", true), Some("Use at least 10 characters."));
        assert_eq!(
            password_problem("0123456789", "0123456780", true),
            Some("The two passwords are not the same.")
        );
        assert_eq!(password_problem("ü123456789", "ü123456789", false), None);
    }

    #[test]
    fn times_and_decisions_read_as_before() {
        let now: DateTime<Utc> = "2026-12-26T12:00:00Z".parse().unwrap();
        assert_eq!(when("2026-12-26T09:05:00Z".parse().unwrap(), now), "09:05");
        assert_eq!(when("2026-12-27T09:05:00Z".parse().unwrap(), now), "Sun 09:05");
        let mut event = Event {
            created_at: now,
            session: None,
            client: None,
            preset: "github".into(),
            summary: "GET x".into(),
            decision: Some("approved".into()),
            answered_in: Some("terminal".into()),
        };
        assert_eq!(decision_text(&event), "You allowed it in the terminal");
        event.decision = Some("auto".into());
        assert_eq!(decision_text(&event), "Allowed by role");
        event.decision = None;
        assert_eq!(decision_text(&event), "Waiting");
    }

    #[test]
    fn every_way_to_connect_carries_the_token_and_the_address() {
        let ways = connect_ways("http://127.0.0.1:47321/mcp", "ak_123");
        for way in &ways {
            assert!(way.code.contains("Bearer ak_123"), "{}", way.label);
            assert!(way.code.contains("http://127.0.0.1:47321/mcp"), "{}", way.label);
        }
        assert!(ways[1].code.starts_with("[mcp_servers.agentkeys]"));
        let ignored: Vec<bool> = ways.iter().map(Way::ignore_file).collect();
        assert_eq!(ignored, [false, true, true, true, false, false]);
    }
}
