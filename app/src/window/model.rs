//! The rules of the main window, without a window: what each screen shows and
//! what a form sends.

use crate::shared::text::{block, line};
pub(crate) use agentkeys_channel::{Grant, Level};
use agentkeys_channel::{Hidden, Pending, PendingKind};
use chrono::{DateTime, Local, TimeZone, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// What the core says, as `overview` returns it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "what the screens show, not states"
)]
pub(crate) struct Overview {
    pub(crate) ready: bool,
    pub(crate) problem: Option<String>,
    pub(crate) paused: bool,
    pub(crate) changed_outside: bool,
    pub(crate) autostart: bool,
    pub(crate) url: String,
    pub(crate) folder: String,
    pub(crate) version: String,
    /// "new", "locked" or "unlocked".
    pub(crate) vault: String,
    pub(crate) unlocked_until: Option<DateTime<Utc>>,
    pub(crate) unlock_minutes: u32,
    pub(crate) secrets: Vec<Secret>,
    pub(crate) roles: Vec<Role>,
    pub(crate) pending: Vec<Pending>,
    pub(crate) port_warning: bool,
    /// The agent sessions that are connected. None while locked.
    #[serde(default)]
    pub(crate) sessions: Vec<Session>,
    #[serde(default)]
    pub(crate) update: UpdateView,
}

/// What is known about a newer release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub(crate) struct UpdateView {
    pub(crate) check_enabled: bool,
    /// `idle`, `checking`, `up_to_date`, `available`, `downloading`,
    /// `installing` or `error`.
    pub(crate) status: String,
    pub(crate) latest: Option<String>,
    pub(crate) can_install: bool,
    pub(crate) hint: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) dismissed: bool,
}

impl Default for UpdateView {
    fn default() -> Self {
        Self {
            check_enabled: true,
            status: "idle".into(),
            latest: None,
            can_install: false,
            hint: None,
            error: None,
            dismissed: false,
        }
    }
}

impl UpdateView {
    /// Downloading or installing.
    pub(crate) fn applying(&self) -> bool {
        matches!(self.status.as_str(), "downloading" | "installing")
    }

    pub(crate) fn busy(&self) -> bool {
        self.status == "checking" || self.applying()
    }

    /// A newer release is known and can be looked at.
    pub(crate) fn available(&self) -> bool {
        self.latest.is_some() && self.status != "checking"
    }

    /// The line in Settings.
    pub(crate) fn status_line(&self) -> String {
        let version = line(self.latest.as_deref().unwrap_or(""));
        match self.status.as_str() {
            "checking" => "Checking for updates...".into(),
            "up_to_date" => "agentkeys is up to date.".into(),
            "available" => format!("agentkeys {version} is available."),
            "downloading" => format!("Downloading agentkeys {version}..."),
            "installing" => "Installing the update. agentkeys will start again.".into(),
            "error" => format!(
                "Could not update: {}",
                line(self.error.as_deref().unwrap_or("unknown error"))
            ),
            _ => "Not checked since agentkeys started.".into(),
        }
    }

    /// The text of the banner; `None`: there is none. A failed install stays
    /// said, as a failed check leaves no version.
    pub(crate) fn banner(&self) -> Option<String> {
        let wanted = !self.dismissed
            && self.latest.is_some()
            && matches!(self.status.as_str(), "available" | "error");
        (wanted || self.applying()).then(|| match &self.hint {
            // Nothing to press here: say what updates this copy.
            Some(hint) if self.status == "available" && !self.can_install => {
                format!("{} {}", self.status_line(), line(hint))
            }
            _ => self.status_line(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Session {
    pub(crate) id: u64,
    /// Its default role, `project/role`.
    pub(crate) role: String,
    /// The agent program, as it named itself. May be empty.
    pub(crate) client: String,
    /// The roles the person added to this session.
    pub(crate) extra: Vec<String>,
    pub(crate) opened_at: DateTime<Utc>,
    pub(crate) used_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Secret {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) description: String,
    #[serde(default)]
    pub(crate) project: Option<String>,
    pub(crate) base_url: String,
    #[serde(default)]
    pub(crate) paths: Vec<String>,
    #[serde(default)]
    pub(crate) always_ask: bool,
    pub(crate) send: SendAs,
    #[serde(default)]
    pub(crate) headers: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) form: bool,
    #[serde(default)]
    pub(crate) has_value: Option<bool>,
}

/// How the API expects the secret.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum SendAs {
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
pub(crate) struct Role {
    pub(crate) id: String,
    pub(crate) project: String,
    pub(crate) name: String,
    pub(crate) grants: BTreeMap<String, Grant>,
    pub(crate) terminal: bool,
    /// Names of roles of the same project that every session also gets.
    #[serde(default)]
    pub(crate) also: Vec<String>,
}

/// As the three choices "No", "Ask me" and "Yes".
pub(crate) fn level_of(index: i32) -> Level {
    match index {
        1 => Level::Ask,
        2 => Level::Allow,
        _ => Level::Off,
    }
}

/// How long ago, roughly.
pub(crate) fn ago(time: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = (now - time).num_seconds().max(0);
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} h ago", seconds / 3600),
        86400..172_800 => "1 day ago".into(),
        _ => format!("{} days ago", seconds / 86400),
    }
}

/// The agent program of a session.
pub(crate) fn client_of(session: &Session) -> String {
    match session.client.as_str() {
        "" => "An agent".into(),
        client => line(client),
    }
}

/// The sessions of a role, the oldest first.
pub(crate) fn sessions_of<'a>(o: &'a Overview, role: &str) -> Vec<&'a Session> {
    let mut found: Vec<&Session> = o.sessions.iter().filter(|s| s.role == role).collect();
    found.sort_by_key(|s| (s.opened_at, s.id));
    found
}

/// Who is connected as a role, in one line.
pub(crate) fn connected_line(sessions: &[&Session], now: DateTime<Utc>) -> String {
    let session = match sessions {
        [] => return "No agent connected".into(),
        [one] => one,
        many => return format!("{} agents connected", many.len()),
    };
    let extra: Vec<String> = session
        .extra
        .iter()
        .map(|id| line(id.split_once('/').map_or(id.as_str(), |(_, name)| name)))
        .collect();
    let extra = if extra.is_empty() {
        String::new()
    } else {
        format!(", + {}", extra.join(", "))
    };
    let used = ago(session.used_at, now);
    format!("{}, used {used}{extra}", client_of(session))
}

/// The other roles of a role's project, by name.
pub(crate) fn siblings<'a>(o: &'a Overview, role: &Role) -> Vec<&'a Role> {
    let mut found: Vec<&Role> = o
        .roles
        .iter()
        .filter(|r| r.project == role.project && r.id != role.id)
        .collect();
    found.sort_by_key(|r| (r.name.to_lowercase(), r.name.clone()));
    found
}

/// One recorded call.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Event {
    pub(crate) created_at: DateTime<Utc>,
    #[serde(default)]
    pub(crate) session: Option<String>,
    #[serde(default)]
    pub(crate) client: Option<String>,
    pub(crate) preset: String,
    pub(crate) summary: String,
    pub(crate) decision: Option<String>,
    /// How the call ended. Only whether it did matters here.
    #[serde(default)]
    pub(crate) outcome: Option<Value>,
    #[serde(default)]
    pub(crate) answered_in: Option<String>,
}

/// A service people know: what choosing it fills in.
pub(crate) struct Service {
    pub(crate) label: &'static str,
    pub(crate) name: &'static str,
    pub(crate) address: &'static str,
    /// The header that takes the secret; `None`: `Authorization: Bearer`.
    pub(crate) header: Option<&'static str>,
    /// A fixed header it wants with every request.
    pub(crate) fixed: Option<(&'static str, &'static str)>,
    /// Bodies are sent as form data.
    pub(crate) form: bool,
}

const fn service(label: &'static str, name: &'static str, address: &'static str) -> Service {
    Service {
        label,
        name,
        address,
        header: None,
        fixed: None,
        form: false,
    }
}

/// Addresses come from this list or from the person, never from an agent:
/// a wrong one would send the secret to someone else.
pub(crate) const SERVICES: &[Service] = &[
    Service {
        header: Some("x-api-key"),
        fixed: Some(("anthropic-version", "2026-10-21")),
        ..service("Anthropic", "anthropic", "https://api.anthropic.com")
    },
    service(
        "Cloudflare",
        "cloudflare",
        "https://api.cloudflare.com/client/v4",
    ),
    service(
        "DigitalOcean",
        "digitalocean",
        "https://api.digitalocean.com/v2",
    ),
    service("GitHub", "github", "https://api.github.com"),
    Service {
        header: Some("PRIVATE-TOKEN"),
        ..service("GitLab", "gitlab", "https://gitlab.com/api/v4")
    },
    Service {
        header: Some("Authorization"),
        ..service("Linear", "linear", "https://api.linear.app")
    },
    service("Neon", "neon", "https://console.neon.tech/api/v2"),
    service("Netlify", "netlify", "https://api.netlify.com/api/v1"),
    Service {
        fixed: Some(("Notion-Version", "2026-12-01")),
        ..service("Notion", "notion", "https://api.notion.com")
    },
    service("OpenAI", "openai", "https://api.openai.com/v1"),
    service("OpenRouter", "openrouter", "https://openrouter.ai/api/v1"),
    service("Render", "render", "https://api.render.com/v1"),
    service("Resend", "resend", "https://api.resend.com"),
    service("Sentry", "sentry", "https://sentry.io/api/0"),
    Service {
        form: true,
        ..service("Stripe", "stripe", "https://api.stripe.com")
    },
    service(
        "Supabase (management)",
        "supabase",
        "https://api.supabase.com",
    ),
    service("Vercel", "vercel", "https://api.vercel.com"),
];

/// `name: value` per line, as the form shows the fixed headers.
pub(crate) fn header_lines(headers: &BTreeMap<String, String>) -> String {
    let lines: Vec<String> = headers.iter().map(|(n, v)| format!("{n}: {v}")).collect();
    lines.join("\n")
}

/// The broker checks the names and values when the secret is saved.
fn parse_headers(text: &str) -> Result<BTreeMap<String, String>, &'static str> {
    const WRONG: &str = "Write each header as Name: value, each name once.";
    let mut headers = BTreeMap::new();
    for line in text.split('\n').filter(|l| !l.trim().is_empty()) {
        let (name, value) = line.split_once(':').ok_or(WRONG)?;
        let old = headers.insert(name.trim().to_string(), value.trim().to_string());
        if old.is_some() {
            return Err(WRONG);
        }
    }
    Ok(headers)
}

/// What may be done with an address an agent gave.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Offered {
    /// The person may take it over with a click.
    Use,
    /// It is not where this known service is.
    Foreign(&'static str),
    /// Cut short or not plain to read: to be typed, if it is right.
    Unclear,
}

pub(crate) fn offered_address(url: &str, known: Option<&Service>) -> Offered {
    let parsed = url::Url::parse(url).ok();
    if let Some(service) = known {
        let at = |u: &url::Url| (u.host_str().map(str::to_string), u.port());
        let ours = url::Url::parse(service.address).ok();
        if parsed.as_ref().map(at) != ours.as_ref().map(at) {
            return Offered::Foreign(service.label);
        }
    }
    // The broker cuts a longer one at 200 characters.
    let plain = url.len() < 200 && url.chars().all(|c| c.is_ascii_graphic() && c != '\\');
    let fits = parsed.is_some_and(|u| {
        matches!(u.scheme(), "https" | "http")
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    });
    if plain && fits {
        Offered::Use
    } else {
        Offered::Unclear
    }
}

/// The known service an agent asked for by name, if any.
pub(crate) fn guess_service(wanted: &str) -> Option<usize> {
    let wanted = wanted.to_lowercase();
    SERVICES.iter().position(|s| {
        let first = s.label.split(' ').next().unwrap_or(s.label).to_lowercase();
        wanted.contains(&first)
    })
}

/// `base`, or `base-2` and so on when a secret has that name already.
pub(crate) fn free_name(secrets: &[Secret], base: &str) -> String {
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
pub(crate) struct SecretInput {
    pub(crate) name: String,
    pub(crate) project: String,
    pub(crate) value: Hidden,
    pub(crate) address: String,
    pub(crate) description: String,
    pub(crate) paths: String,
    pub(crate) always_ask: bool,
    /// Bearer, header, basic, query.
    pub(crate) how: i32,
    pub(crate) how_name: String,
    pub(crate) prefix: String,
    /// Fixed headers, `name: value` per line.
    pub(crate) headers: String,
    /// Bodies go as form data.
    pub(crate) form: bool,
}

/// The arguments of `save_secret`: the entry and the value, if one was typed.
pub(crate) fn secret_entry(f: SecretInput) -> Result<(Value, Option<Hidden>), &'static str> {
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
    let paths: Vec<&str> = f
        .paths
        .split('\n')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let entry = json!({
        "name": f.name.trim(),
        "description": f.description.trim(),
        "project": project,
        "base_url": f.address.trim(),
        "paths": paths,
        "always_ask": f.always_ask,
        "send": send,
        "headers": parse_headers(&f.headers)?,
        "form": f.form,
    });
    Ok((entry, Some(f.value).filter(|v| !v.is_empty())))
}

/// The roles that may use a secret.
pub(crate) fn used_by<'a>(roles: &'a [Role], secret: &str) -> Vec<&'a str> {
    let also = |r: &Role, o: &Role| r.project == o.project && r.also.contains(&o.name);
    let own = |r: &Role| r.grants.contains_key(secret);
    roles
        .iter()
        .filter(|r| own(r) || roles.iter().any(|o| also(r, o) && own(o)))
        .map(|r| r.id.as_str())
        .collect()
}

const NO_ACCESS: &str = "No access";

/// What the role itself may do, and the roles it also gets.
pub(crate) fn role_access(role: &Role) -> String {
    let own = access_summary(&role.grants);
    match role.also.as_slice() {
        [] => own,
        also if own == NO_ACCESS => format!("+ {}", also.join(", ")),
        also => format!("{own}, + {}", also.join(", ")),
    }
}

fn access_summary(grants: &BTreeMap<String, Grant>) -> String {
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
        NO_ACCESS.into()
    } else {
        parts.join(", ")
    }
}

fn matches(query: &str, texts: &[&str]) -> bool {
    query.is_empty() || texts.join(" ").to_lowercase().contains(query)
}

/// The secrets that match the search, by name.
pub(crate) fn found_secrets<'a>(o: &'a Overview, search: &str) -> Vec<&'a Secret> {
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

pub(crate) fn found_roles<'a>(o: &'a Overview, search: &str) -> Vec<&'a Role> {
    let query = search.trim().to_lowercase();
    let mut found: Vec<&Role> = o
        .roles
        .iter()
        .filter(|r| matches(&query, &[&r.id, &role_access(r)]))
        .collect();
    found.sort_by_key(|r| (r.id.to_lowercase(), r.id.clone()));
    found
}

pub(crate) fn projects(o: &Overview) -> Vec<String> {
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
pub(crate) const KINDS: [(Level, Level); 5] = [
    (Level::Allow, Level::Off),
    (Level::Allow, Level::Ask),
    (Level::Ask, Level::Ask),
    (Level::Allow, Level::Allow),
    (Level::Off, Level::Off),
];

/// The secrets a role of `project` could have.
pub(crate) fn grantable<'a>(secrets: &'a [Secret], project: &str) -> Vec<&'a Secret> {
    secrets
        .iter()
        .filter(|s| {
            s.project
                .as_deref()
                .is_none_or(|p| p.is_empty() || p == project)
        })
        .collect()
}

/// The `grants` argument: only those that give something.
pub(crate) fn grants_value(grants: &BTreeMap<String, Grant>) -> Value {
    let given: Map<String, Value> = grants
        .iter()
        .filter(|(_, g)| g.read != Level::Off || g.write != Level::Off)
        .map(|(name, g)| (name.clone(), json!(g)))
        .collect();
    Value::Object(given)
}

pub(crate) fn decision_text(event: &Event) -> String {
    let decision = event.decision.as_deref().unwrap_or("");
    let words = match decision {
        "approved" => "You allowed it",
        "auto" => "Allowed by role",
        "windowed" => "Within your 15 min",
        "denied" => "You denied it",
        "timeout" => "No answer",
        "refused" => "Not allowed",
        "failed" => "Could not ask",
        // Ended before anyone answered.
        _ if event.outcome.is_some() => "Cancelled",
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
pub(crate) fn when<Z: TimeZone>(time: DateTime<Utc>, now: &DateTime<Z>) -> String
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

pub(crate) fn until_text(unlocked_until: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    unlocked_until.map_or(String::new(), |t| {
        format!("Unlocked until {}", when(t, &now.with_timezone(&Local)))
    })
}

pub(crate) fn event_time(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

/// Who asks.
pub(crate) fn asker(q: &Pending) -> String {
    crate::shared::text::asker(q)
}

/// Why the data cannot be shown.
pub(crate) fn problem_text(o: &Overview) -> String {
    o.problem
        .clone()
        .unwrap_or_else(|| "The data could not be opened.".into())
}

/// The check before a new password is sent; the core says why one is too weak.
pub(crate) fn password_problem(first: &str, again: &str, new: bool) -> Option<&'static str> {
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
pub(crate) struct Way {
    pub(crate) label: &'static str,
    pub(crate) hint: &'static str,
    /// Holds the token, unless the agent reads it from `env`: wiped when
    /// dropped.
    pub(crate) code: Hidden,
    /// The file it goes into holds the token and belongs in `.gitignore`.
    pub(crate) ignore_file: bool,
    /// The `.env` file that takes the token, and the line for it.
    pub(crate) env: Option<(&'static str, Hidden)>,
}

/// The settings for each kind of agent. `token` is a role's, shown this once.
pub(crate) fn connect_ways(url: &str, token: &str) -> Vec<Way> {
    let auth = Hidden::new(format!("Bearer {token}"));
    let auth: &str = &auth;
    let headers = json!({"Authorization": auth});
    let pretty = |v: Value| Hidden::new(serde_json::to_string_pretty(&v).unwrap_or_default());
    let way = |label, hint, code: Hidden| Way {
        label,
        hint,
        code,
        ignore_file: false,
        env: None,
    };
    let in_project = |label, hint, code: Hidden| Way {
        ignore_file: true,
        ..way(label, hint, code)
    };
    // For the two agents whose config can read the token from an .env file.
    let from_env = |label, hint, code: Hidden, file| Way {
        env: Some((file, Hidden::new(format!("AGENTKEYS_TOKEN={token}")))),
        ..way(label, hint, code)
    };
    vec![
        way(
            "Claude Code (also inside T3 Code)",
            "Run this in the project folder:",
            Hidden::new(format!(
                "claude mcp add --transport http agentkeys {url} --header \"Authorization: {auth}\""
            )),
        ),
        in_project(
            "Codex (also inside T3 Code)",
            "Put this in .codex/config.toml in the project folder. Codex must trust the project.",
            Hidden::new(format!(
                "[mcp_servers.agentkeys]\nurl = \"{url}\"\nhttp_headers = {{ Authorization = \"{auth}\" }}\ntool_timeout_sec = 150"
            )),
        ),
        way(
            "VS Code (Copilot)",
            "Save as ~/.copilot/mcp-config.json. This file of yours keeps the token, so all your projects act as this role.",
            pretty(
                json!({"mcpServers": {"agentkeys": {"type": "http", "url": url, "headers": headers, "tools": ["*"]}}}),
            ),
        ),
        way(
            "Zed",
            "Run \"zed: open settings file\" and merge this in. Your settings keep the token, so all your projects act as this role.",
            pretty(json!({"context_servers": {"agentkeys": {"url": url, "headers": headers}}})),
        ),
        from_env(
            "Continue",
            "Save as .continue/mcpServers/agentkeys.yaml in the project folder:",
            Hidden::new(format!(
                "name: agentkeys\nversion: 0.0.1\nschema: v1\nmcpServers:\n  - name: agentkeys\n    type: streamable-http\n    url: {url}\n    requestOptions:\n      headers:\n        Authorization: \"Bearer ${{{{ secrets.AGENTKEYS_TOKEN }}}}\""
            )),
            ".continue/.env",
        ),
        in_project(
            "Roo Code",
            "Save as .roo/mcp.json in the project folder:",
            pretty(
                json!({"mcpServers": {"agentkeys": {"type": "streamable-http", "url": url, "headers": headers}}}),
            ),
        ),
        from_env(
            "Gemini CLI",
            "Save as .gemini/settings.json in the project folder:",
            pretty(
                json!({"mcpServers": {"agentkeys": {"httpUrl": url, "headers": {"Authorization": "Bearer ${AGENTKEYS_TOKEN}"}}}}),
            ),
            ".gemini/.env",
        ),
        in_project(
            "OpenCode",
            "Put this in opencode.json in the project folder:",
            pretty(
                json!({"mcp": {"agentkeys": {"type": "remote", "url": url, "oauth": false, "headers": headers, "timeout": 150_000}}}),
            ),
        ),
        in_project(
            "Antigravity",
            "Put this in .agents/mcp_config.json in the project folder:",
            pretty(json!({"mcpServers": {"agentkeys": {"serverUrl": url, "headers": headers}}})),
        ),
        in_project(
            "Kimi Code",
            "Put this in .kimi-code/mcp.json in the project folder:",
            pretty(json!({"mcpServers": {"agentkeys": {"url": url, "headers": headers}}})),
        ),
        in_project(
            "Another agent",
            "Most agents take this MCP setting:",
            pretty(
                json!({"mcpServers": {"agentkeys": {"type": "http", "url": url, "headers": headers}}}),
            ),
        ),
    ]
}

/// The lines of one row of the activity.
pub(crate) fn event_row(e: &Event) -> [String; 6] {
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
pub(crate) fn question_key(q: &Pending) -> String {
    format!("q{}", q.id)
}

/// Questions the window shows: all but the unlock ones.
pub(crate) fn questions(o: &Overview) -> impl Iterator<Item = &Pending> {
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
            headers: BTreeMap::new(),
            form: false,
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
            headers: " X-One :  1:2 \n\nX-Two: b".into(),
            form: true,
            ..Default::default()
        })
        .unwrap();
        assert!(value.is_none());
        let entry: agentkeys_broker::SecretEntry = serde_json::from_value(entry).unwrap();
        assert_eq!(entry.name, "gitlab");
        assert_eq!(entry.project, None);
        assert_eq!(entry.paths, ["/a", "/b"]);
        assert!(entry.form);
        let headers = BTreeMap::from([("X-One", "1:2"), ("X-Two", "b")])
            .into_iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(entry.headers, headers);
        assert_eq!(header_lines(&headers), "X-One: 1:2\nX-Two: b");
        for wrong in ["no colon", "a: 1\na: 2"] {
            let input = SecretInput {
                headers: wrong.into(),
                ..Default::default()
            };
            assert!(secret_entry(input).is_err(), "{wrong}");
        }
        for how in 0..4 {
            let (entry, _) = secret_entry(SecretInput {
                how,
                prefix: "token ".into(),
                ..Default::default()
            })
            .unwrap();
            serde_json::from_value::<agentkeys_broker::SecretEntry>(entry).unwrap();
        }
    }

    #[test]
    fn grants_without_access_are_left_out() {
        let grants = BTreeMap::from([
            (
                "a".to_string(),
                Grant {
                    read: Level::Allow,
                    write: Level::Ask,
                },
            ),
            ("b".to_string(), Grant::default()),
        ]);
        let value = grants_value(&grants);
        assert_eq!(value, json!({"a": {"read": "allow", "write": "ask"}}));
        let read: BTreeMap<String, agentkeys_broker::Grant> =
            serde_json::from_value(value).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(access_summary(&grants), "a (read yes, change ask)");
        assert_eq!(access_summary(&BTreeMap::new()), "No access");
        let role = |name: &str, grants: Value, also: Value| -> Role {
            serde_json::from_value(json!({"id": format!("shop/{name}"), "project": "shop",
                "name": name, "grants": grants, "terminal": true, "also": also}))
            .unwrap()
        };
        let roles = [
            role("reader", json!({}), json!(["builder"])),
            role("builder", json!({"a": {"read": "allow"}}), json!([])),
            role("nobody", json!({}), json!([])),
        ];
        assert_eq!(role_access(&roles[0]), "+ builder");
        assert_eq!(role_access(&roles[1]), "a (read yes)");
        assert_eq!(used_by(&roles, "a"), ["shop/reader", "shop/builder"]);
    }

    #[test]
    fn the_service_is_guessed_by_name_and_names_stay_free() {
        assert_eq!(guess_service("Vercel logs"), Some(16));
        assert_eq!(guess_service("supabase"), Some(15));
        assert_eq!(guess_service("https://evil.example"), None);
        let secrets = [secret("github", None), secret("github-2", None)];
        assert_eq!(free_name(&secrets, "github"), "github-3");
        assert_eq!(free_name(&secrets, "neon"), "neon");
    }

    #[test]
    fn an_address_of_an_agent_is_offered_only_where_it_can_be_trusted_to_be_read() {
        let github = guess_service("GitHub").map(|i| &SERVICES[i]);
        let ours = |url| offered_address(url, github);
        assert_eq!(ours("https://api.github.com/repos"), Offered::Use);
        for url in [
            "https://api.github.com.evil.example",
            "https://api.github.com@evil.example",
            "https://api.github.com:8443",
            "api.github.com",
        ] {
            assert_eq!(ours(url), Offered::Foreign("GitHub"), "{url}");
        }
        let any = |url| offered_address(url, None);
        assert_eq!(any("https://api.acme.example/v1"), Offered::Use);
        let cut = format!("https://api.acme.example/{}", "a".repeat(175));
        for url in [
            cut.as_str(),
            "https://\u{202E}acme.example",
            "https://аpi.example",
            "https://a@acme.example",
            "https://acme.example?k=1",
            "file:///etc/passwd",
            "acme",
        ] {
            assert_eq!(any(url), Offered::Unclear, "{url}");
        }
    }

    #[test]
    fn a_role_is_offered_global_secrets_and_those_of_its_project() {
        let secrets = [
            secret("a", None),
            secret("b", Some("shop")),
            secret("c", Some("blog")),
        ];
        let names = |p| {
            grantable(&secrets, p)
                .iter()
                .map(|s| s.name.as_str())
                .collect::<String>()
        };
        assert_eq!(names("shop"), "ab");
        assert_eq!(names(""), "a");
    }

    #[test]
    fn password_checks_come_in_order() {
        assert_eq!(
            password_problem("short", "x", true),
            Some("Use at least 10 characters.")
        );
        assert_eq!(
            password_problem("0123456789", "0123456780", true),
            Some("The two passwords are not the same.")
        );
        assert_eq!(password_problem("ü123456789", "ü123456789", false), None);
    }

    #[test]
    fn times_and_decisions_read_as_before() {
        let now: DateTime<Utc> = "2026-12-26T12:00:00Z".parse().unwrap();
        assert_eq!(when("2026-12-26T09:05:00Z".parse().unwrap(), &now), "09:05");
        assert_eq!(
            when("2026-12-27T09:05:00Z".parse().unwrap(), &now),
            "Sun 09:05"
        );
        let mut event = Event {
            created_at: now,
            session: None,
            client: None,
            preset: "github".into(),
            summary: "GET x".into(),
            decision: Some("approved".into()),
            outcome: None,
            answered_in: Some("terminal".into()),
        };
        assert_eq!(decision_text(&event), "You allowed it in the terminal");
        event.decision = Some("auto".into());
        assert_eq!(decision_text(&event), "Allowed by role");
        event.decision = None;
        assert_eq!(decision_text(&event), "Waiting");
        event.outcome = Some(json!({}));
        assert_eq!(decision_text(&event), "Cancelled");
    }

    #[test]
    fn every_way_to_connect_has_the_address_and_the_token_only_where_it_belongs() {
        let url = "http://127.0.0.1:47321/mcp";
        let ways = connect_ways(url, "ak_123");
        for way in &ways {
            assert!(way.code.contains(url), "{}", way.label);
            match &way.env {
                Some((file, line)) => {
                    assert!(!way.code.contains("ak_123"), "{}", way.label);
                    assert!(way.code.contains("AGENTKEYS_TOKEN"), "{}", way.label);
                    assert_eq!(line.as_str(), "AGENTKEYS_TOKEN=ak_123");
                    assert!(file.ends_with("/.env"));
                }
                None => assert!(way.code.contains("Bearer ak_123"), "{}", way.label),
            }
            if way.code.starts_with('{') {
                serde_json::from_str::<Value>(&way.code).unwrap();
            }
        }
        assert!(ways[1].code.starts_with("[mcp_servers.agentkeys]"));
        assert!(
            ways[4]
                .code
                .contains("\"Bearer ${{ secrets.AGENTKEYS_TOKEN }}\"")
        );
        let env: Vec<&str> = ways
            .iter()
            .filter(|w| w.env.is_some())
            .map(|w| w.label)
            .collect();
        assert_eq!(env, ["Continue", "Gemini CLI"]);
    }
}
