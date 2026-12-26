//! Agents as they really connect: MCP over HTTP to a running server.

use agentkeys_broker::{
    Answer, Broker, Grant, Kdf, Level, PendingKind, Scope as Covers, SecretEntry, SendAs, Source,
    VaultState, server,
};
use mcp_warden_core::audit::AuditDecision;
use mcp_warden_core::error::{Result, WardenError};
use mcp_warden_core::keychain::KeychainStore;
use mcp_warden_core::keychain::memory::InMemoryKeychain;
use mcp_warden_core::secret::Secret;
use mcp_warden_core::stamp::{self, Scope};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wiremock::matchers::{header, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "sk-very-secret-value";
const PASSWORD: &str = "correct horse battery";
/// Argon2id as cheap as it goes: the real cost would take minutes here.
const CHEAP: Kdf = Kdf {
    memory_kib: 8,
    passes: 1,
    lanes: 1,
};

fn password(p: &str) -> Secret {
    Secret::new(p.into())
}

fn open(dir: &std::path::Path, kc: &Arc<InMemoryKeychain>) -> Broker {
    Broker::open_with(dir, kc.clone(), CHEAP).unwrap()
}

struct World {
    broker: Arc<Broker>,
    kc: Arc<InMemoryKeychain>,
    dir: tempfile::TempDir,
    api: MockServer,
    url: String,
}

fn secret(name: &str, project: Option<&str>, base_url: &str) -> SecretEntry {
    SecretEntry {
        name: name.into(),
        description: format!("{name} API"),
        project: project.map(Into::into),
        base_url: base_url.into(),
        paths: vec![],
        always_ask: false,
        send: SendAs::Bearer,
    }
}

fn grants(list: &[(&str, Level, Level)]) -> BTreeMap<String, Grant> {
    list.iter()
        .map(|(n, read, write)| {
            let grant = Grant {
                read: *read,
                write: *write,
            };
            (n.to_string(), grant)
        })
        .collect()
}

/// An API that answers only to the real key, one global secret for it
/// (`github`), one of project `shop` (`shop-pay`), and a running server.
async fn world() -> World {
    let api = MockServer::start().await;
    for verb in ["GET", "POST"] {
        Mock::given(method(verb))
            .and(header("authorization", format!("Bearer {KEY}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "verb": verb })))
            .mount(&api)
            .await;
    }
    let dir = tempfile::tempdir().unwrap();
    let kc = Arc::new(InMemoryKeychain::new());
    let broker = Arc::new(open(dir.path(), &kc));
    broker.create_vault(&password(PASSWORD)).unwrap();
    for s in [
        secret("github", None, &api.uri()),
        secret("shop-pay", Some("shop"), &api.uri()),
    ] {
        broker
            .save_secret(s, Some(Secret::new(KEY.into())), true)
            .unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(server::serve(broker.clone(), listener));
    World {
        broker,
        kc,
        dir,
        api,
        url,
    }
}

#[derive(Clone)]
struct Agent {
    http: reqwest::Client,
    url: String,
    token: String,
    session: String,
}

impl Agent {
    async fn connect(w: &World, token: &str) -> Self {
        Self::connect_with(w, token, json!({})).await
    }

    async fn connect_with(w: &World, token: &str, capabilities: Value) -> Self {
        let mut agent = Self {
            http: reqwest::Client::new(),
            url: w.url.clone(),
            token: token.into(),
            session: String::new(),
        };
        let r = agent
            .post(
                json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": capabilities,
                "clientInfo": { "name": "claude-code", "version": "9.9" } } }),
            )
            .await;
        assert_eq!(r.status(), 200);
        agent.session = r.headers()["mcp-session-id"].to_str().unwrap().into();
        let _ = r.text().await;
        let r = agent
            .post(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        assert!(r.status().is_success());
        agent
    }

    async fn post(&self, body: Value) -> reqwest::Response {
        let mut r = self
            .http
            .post(&self.url)
            .bearer_auth(&self.token)
            .header("accept", "application/json, text/event-stream")
            .json(&body);
        if !self.session.is_empty() {
            r = r
                .header("mcp-session-id", &self.session)
                .header("mcp-protocol-version", "2025-06-18");
        }
        r.send().await.unwrap()
    }

    /// The JSON-RPC answer to `method`, out of the event stream.
    async fn rpc(&self, method: &str, params: Value) -> Value {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let text = self.post(body).await.text().await.unwrap();
        text.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
            .find(|v| v["id"] == 1)
            .unwrap_or_else(|| panic!("no answer in {text:?}"))
    }

    async fn tool(&self, name: &str, args: Value) -> Value {
        self.rpc("tools/call", json!({ "name": name, "arguments": args }))
            .await
    }

    async fn http(&self, preset: &str, method: &str) -> Value {
        self.tool(
            "proxy_http",
            json!({ "preset_name": preset, "method": method, "path": "/user" }),
        )
        .await
    }

    async fn presets(&self) -> Vec<(String, String)> {
        let r = self.tool("list_presets", json!({})).await;
        r["result"]["structuredContent"]["presets"]
            .as_array()
            .unwrap_or_else(|| panic!("{r}"))
            .iter()
            .map(|p| {
                let text = |k: &str| p[k].as_str().unwrap().to_string();
                (text("name"), text("approval"))
            })
            .collect()
    }
}

fn status(answer: &Value) -> Option<u64> {
    answer["result"]["structuredContent"]["status"].as_u64()
}

/// The credential-store entry of a secret's value.
fn entry(w: &World, secret: &str) -> String {
    w.broker.book().secret(secret).unwrap().keychain_name()
}

/// Wait for a question and return its id and what it asks.
async fn question(w: &World) -> (u64, PendingKind) {
    for _ in 0..500 {
        if let Some(p) = w.broker.approvals.list().first() {
            assert_eq!(p.client, "claude-code 9.9");
            return (p.id, p.kind.clone());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nobody was asked");
}

#[tokio::test]
async fn roles_get_only_what_they_were_granted() {
    let w = world().await;
    use Level::*;
    let reviewer = w
        .broker
        .add_role("shop", "reviewer", grants(&[("github", Allow, Off)]))
        .unwrap();
    let builder = w
        .broker
        .add_role(
            "shop",
            "builder",
            grants(&[("github", Allow, Ask), ("shop-pay", Allow, Allow)]),
        )
        .unwrap();

    let agent = Agent::connect(&w, &reviewer).await;
    assert_eq!(
        agent.presets().await,
        [("github.read".into(), "auto".into())]
    );
    assert_eq!(status(&agent.http("github.read", "GET").await), Some(200));
    // Not writing, not under another name, not another role's secret.
    for (preset, verb) in [
        ("github.read", "POST"),
        ("github.write", "POST"),
        ("github", "GET"),
        ("shop-pay", "GET"),
    ] {
        let r = agent.http(preset, verb).await;
        assert!(r["error"].is_object(), "{preset} {verb}: {r}");
    }
    assert_eq!(w.api.received_requests().await.unwrap().len(), 1);

    let agent = Agent::connect(&w, &builder).await;
    assert_eq!(
        agent.presets().await,
        [
            ("github.read".into(), "auto".into()),
            ("github.write".into(), "prompt".into()),
            ("shop-pay".into(), "auto".into()),
        ]
    );
    assert_eq!(status(&agent.http("shop-pay", "POST").await), Some(200));
}

#[tokio::test]
async fn agents_are_offered_no_tool_that_reveals_a_secret() {
    let w = world().await;
    let token = w
        .broker
        .add_role(
            "shop",
            "builder",
            grants(&[("github", Level::Allow, Level::Allow)]),
        )
        .unwrap();
    let agent = Agent::connect(&w, &token).await;
    let list = agent.rpc("tools/list", json!({})).await;
    let mut names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["list_presets", "proxy_http", "request_access"]);

    let r = agent
        .tool("get_secret_for_env", json!({ "name": "secret/github" }))
        .await;
    assert!(r["error"].is_object(), "{r}");
    for answer in [
        list,
        agent.tool("list_presets", json!({})).await,
        agent.http("github", "GET").await,
    ] {
        assert!(!answer.to_string().contains(KEY));
    }
}

#[tokio::test]
async fn an_ask_waits_for_the_person() {
    let w = world().await;
    let token = w
        .broker
        .add_role(
            "shop",
            "builder",
            grants(&[("github", Level::Ask, Level::Ask)]),
        )
        .unwrap();
    let agent = Agent::connect(&w, &token).await;

    // Denied: nothing is sent.
    let denied = call(&agent, "POST");
    let (id, kind) = question(&w).await;
    let PendingKind::Call { summary, .. } = kind else {
        panic!("{kind:?}")
    };
    assert!(
        summary.contains("POST") && summary.contains("/user"),
        "{summary}"
    );
    assert!(summary.contains("127.0.0.1"), "names the host: {summary}");
    assert!(w.broker.approvals.answer(id, Answer::Deny));
    assert!(denied.await.unwrap()["error"].is_object());
    assert!(w.api.received_requests().await.unwrap().is_empty());
    assert!(
        !w.broker.approvals.answer(id, Answer::Once),
        "answered once"
    );

    // Changing the role in the app lets it ask again at once.
    w.broker.set_role_terminal("shop/builder", true).unwrap();
    // Allowed for a while: the next call asks nobody, another session does.
    let allowed = call(&agent, "POST");
    let (id, _) = question(&w).await;
    w.broker.approvals.answer(id, Answer::Window);
    assert_eq!(status(&allowed.await.unwrap()), Some(200));
    assert_eq!(status(&call(&agent, "POST").await.unwrap()), Some(200));

    let other = Agent::connect(&w, &token).await;
    let denied = call(&other, "POST");
    let (id, _) = question(&w).await;
    w.broker.approvals.answer(id, Answer::Deny);
    assert!(denied.await.unwrap()["error"].is_object());

    let log = w.broker.recent_activity(50).unwrap();
    assert!(
        log.iter()
            .all(|e| e.event.session.as_deref() == Some("shop/builder"))
    );
    // Newest first: denied, in the window, allowed, denied.
    let seen: Vec<_> = log
        .iter()
        .map(|e| (e.event.decision.unwrap(), e.answered_in))
        .collect();
    assert_eq!(
        seen,
        [
            (AuditDecision::Denied, Some(Source::App)),
            (AuditDecision::Windowed, None),
            (AuditDecision::Approved, Some(Source::App)),
            (AuditDecision::Denied, Some(Source::App)),
        ]
    );
    assert_eq!(log[1].event.via_event, Some(log[2].event.id));
    assert!(!serde_json::to_string(&log).unwrap().contains(KEY));
}

#[tokio::test]
async fn changes_hold_for_open_sessions_at_once() {
    let w = world().await;
    let token = w
        .broker
        .add_role(
            "shop",
            "builder",
            grants(&[("github", Level::Allow, Level::Allow)]),
        )
        .unwrap();
    let agent = Agent::connect(&w, &token).await;
    assert_eq!(status(&agent.http("github", "GET").await), Some(200));

    w.broker.set_paused(true).unwrap();
    let refused = agent.http("github", "GET").await;
    assert!(
        refused.to_string().contains("paused all agents"),
        "{refused}"
    );
    // A restart does not end a pause.
    let restarted = Broker::open_with(w.dir.path(), w.kc.clone(), CHEAP).unwrap();
    assert!(restarted.paused());
    w.broker.set_paused(false).unwrap();
    assert_eq!(status(&agent.http("github", "GET").await), Some(200));

    w.broker
        .set_grants("shop/builder", BTreeMap::new())
        .unwrap();
    assert!(agent.http("github", "GET").await["error"].is_object());
    assert!(agent.presets().await.is_empty());

    let ping = json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" });
    let new = w.broker.new_role_token("shop/builder").unwrap();
    assert_eq!(agent.post(ping.clone()).await.status(), 401);
    // The old session does not carry over to the new token.
    let mut moved = agent.clone();
    moved.token = new.clone();
    assert_eq!(moved.post(ping.clone()).await.status(), 404);
    Agent::connect(&w, &new).await;

    w.broker.delete_role("shop/builder").unwrap();
    assert_eq!(moved.post(ping).await.status(), 401);
}

#[tokio::test]
async fn a_session_belongs_to_the_role_that_opened_it() {
    let w = world().await;
    let strong = w
        .broker
        .add_role(
            "shop",
            "builder",
            grants(&[("github", Level::Allow, Level::Allow)]),
        )
        .unwrap();
    let weak = w
        .broker
        .add_role("shop", "reviewer", BTreeMap::new())
        .unwrap();
    let mut agent = Agent::connect(&w, &strong).await;
    agent.token = weak;
    let ping = json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" });
    assert_eq!(agent.post(ping).await.status(), 404);
}

#[tokio::test]
async fn only_local_programs_with_a_token_get_in() {
    let w = world().await;
    let token = w
        .broker
        .add_role("shop", "builder", BTreeMap::new())
        .unwrap();
    let http = reqwest::Client::new();
    let post = |url: &str| http.post(url).json(&json!({}));
    assert_eq!(post(&w.url).send().await.unwrap().status(), 401);
    let wrong = post(&w.url).bearer_auth("ak_wrong").send().await.unwrap();
    assert_eq!(wrong.status(), 401);
    for (name, value, want) in [
        ("origin", "http://localhost:3000", 403),
        ("host", "evil.example", 421),
    ] {
        let r = post(&w.url).bearer_auth(&token).header(name, value);
        assert_eq!(r.send().await.unwrap().status(), want, "{name}");
    }
}

#[tokio::test]
async fn an_agent_asks_for_access_instead_of_a_key() {
    let w = world().await;
    let token = w
        .broker
        .add_role("shop", "builder", BTreeMap::new())
        .unwrap();
    let agent = Agent::connect(&w, &token).await;
    let ask = json!({ "service": "Stripe", "reason": "create a test\ncharge" });
    for _ in 0..2 {
        let r = agent.tool("request_access", ask.clone()).await;
        assert_eq!(r["result"]["structuredContent"]["status"], "asked", "{r}");
    }
    assert_eq!(
        w.broker.approvals.list().len(),
        1,
        "asked twice, shown once"
    );
    let (id, kind) = question(&w).await;
    let PendingKind::Access {
        service, reason, ..
    } = kind
    else {
        panic!("{kind:?}")
    };
    assert_eq!(
        (service.as_str(), reason.as_str()),
        ("Stripe", "create a test charge")
    );

    // Answering it grants nothing by itself; saving a grant does.
    assert!(w.broker.approvals.answer(id, Answer::Once));
    assert!(agent.presets().await.is_empty());
    w.broker
        .set_grants(
            "shop/builder",
            grants(&[("github", Level::Allow, Level::Off)]),
        )
        .unwrap();
    assert_eq!(agent.presets().await.len(), 1);
}

#[tokio::test]
async fn a_call_the_agent_gave_up_on_cannot_be_approved() {
    let w = world().await;
    let token = w
        .broker
        .add_role(
            "shop",
            "builder",
            grants(&[("github", Level::Ask, Level::Ask)]),
        )
        .unwrap();
    let agent = Agent::connect(&w, &token).await;
    let call = call(&agent, "POST");
    let (id, _) = question(&w).await;
    agent
        .post(
            json!({ "jsonrpc": "2.0", "method": "notifications/cancelled",
                      "params": { "requestId": 1 } }),
        )
        .await;
    for _ in 0..500 {
        if w.broker.approvals.list().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!w.broker.approvals.answer(id, Answer::Once));
    call.abort();
    assert!(w.api.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn projects_do_not_share_their_own_secrets() {
    let w = world().await;
    let all = grants(&[("shop-pay", Level::Allow, Level::Allow)]);
    let err = w.broker.add_role("blog", "builder", all).unwrap_err();
    assert!(err.to_string().contains("another project"), "{err}");

    // Moving a global secret into a project takes it from the others.
    let on = grants(&[("github", Level::Allow, Level::Allow)]);
    w.broker.add_role("blog", "builder", on.clone()).unwrap();
    w.broker.add_role("shop", "builder", on).unwrap();
    w.broker
        .save_secret(secret("github", Some("shop"), &w.api.uri()), None, false)
        .unwrap();
    assert!(w.broker.presets("blog/builder").unwrap().is_empty());
    assert_eq!(w.broker.presets("shop/builder").unwrap().len(), 1);
}

#[tokio::test]
async fn an_edit_outside_the_app_stops_everything_until_accepted() {
    let w = world().await;
    let on = grants(&[("github", Level::Ask, Level::Ask)]);
    let token = w.broker.add_role("shop", "builder", on).unwrap();
    let file = w.dir.path().join("agentkeys.toml");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(!saved.contains(KEY) && !saved.contains(&token));

    let again = Broker::open_with(w.dir.path(), w.kc.clone(), CHEAP).unwrap();
    assert!(!again.changed_outside());
    assert_eq!(again.presets("shop/builder").unwrap().len(), 2);

    std::fs::write(&file, saved.replace("\"ask\"", "\"allow\"")).unwrap();
    let again = Broker::open_with(w.dir.path(), w.kc.clone(), CHEAP).unwrap();
    assert!(again.changed_outside());
    assert!(again.presets("shop/builder").unwrap().is_empty());
    again.unlock(&password(PASSWORD)).unwrap();
    assert!(again.delete_role("shop/builder").is_err());
    again.accept_outside_change().unwrap();
    // The forged "allow" for both holds now: one preset.
    assert_eq!(again.presets("shop/builder").unwrap().len(), 1);

    // A deleted file is not a fresh start either; a broken one is an error.
    std::fs::remove_file(&file).unwrap();
    assert!(
        Broker::open_with(w.dir.path(), w.kc.clone(), CHEAP)
            .unwrap()
            .changed_outside()
    );
    std::fs::write(&file, "not toml").unwrap();
    assert!(Broker::open_with(w.dir.path(), w.kc.clone(), CHEAP).is_err());
}

#[tokio::test]
async fn a_refused_change_leaves_everything_as_it_was() {
    let w = world().await;
    let value = |v: &str| Some(Secret::new(v.into()));
    // Plain http beyond this computer, a taken name, a bad name, no value.
    let mut plain = secret("github", None, "http://api.example.com");
    assert!(
        w.broker
            .save_secret(plain.clone(), value("new"), false)
            .is_err()
    );
    let stored = w
        .broker
        .keychain()
        .get(&entry(&w, "github"))
        .unwrap()
        .unwrap();
    assert_eq!(stored.expose(), KEY);
    plain.name = "fresh".into();
    assert!(w.broker.save_secret(plain, value("new"), true).is_err());
    let unsaved = secret("fresh", None, "http://api.example.com").keychain_name();
    assert!(w.kc.get(&unsaved).unwrap().is_none());

    let ok = "https://api.example.com";
    assert!(
        w.broker
            .save_secret(secret("github", None, ok), value("x"), true)
            .is_err()
    );
    assert!(
        w.broker
            .save_secret(secret("a/b", None, ok), value("x"), true)
            .is_err()
    );
    assert!(
        w.broker
            .save_secret(secret("empty", None, ok), value(" "), true)
            .is_err()
    );
    assert!(
        w.broker
            .save_secret(secret("none", None, ok), None, true)
            .is_err()
    );
    assert_eq!(w.broker.book().secret.len(), 2);

    let stored = entry(&w, "github");
    w.broker.delete_secret("github").unwrap();
    assert!(w.kc.get(&stored).unwrap().is_none());
}

// ---- the password ----

/// A builder that may read on its own and must ask to change things.
fn builder(w: &World) -> String {
    w.broker
        .add_role(
            "shop",
            "builder",
            grants(&[("github", Level::Allow, Level::Ask)]),
        )
        .unwrap()
}

fn call(agent: &Agent, method: &'static str) -> tokio::task::JoinHandle<Value> {
    let agent = agent.clone();
    let preset = if method == "GET" {
        "github.read"
    } else {
        "github.write"
    };
    tokio::spawn(async move { agent.http(preset, method).await })
}

async fn sent(w: &World) -> usize {
    w.api.received_requests().await.unwrap().len()
}

async fn until(what: &str, ready: impl Fn() -> bool) {
    for _ in 0..500 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

#[tokio::test]
async fn a_wrong_password_opens_nothing() {
    let w = world().await;
    let err = w.broker.create_vault(&password(PASSWORD)).unwrap_err();
    assert!(err.to_string().contains("already set"), "{err}");
    w.broker.lock();
    assert_eq!(w.broker.vault_state(), VaultState::Locked);
    let err = w.broker.unlock(&password("not the password")).unwrap_err();
    assert_eq!(err.to_string(), "validation error: Wrong password");
    assert_eq!(w.broker.vault_state(), VaultState::Locked);
    assert!(w.broker.keychain().get(&entry(&w, "github")).is_err());
    w.broker.unlock(&password(PASSWORD)).unwrap();
    assert_eq!(w.broker.vault_state(), VaultState::Unlocked);

    // A new vault wants a password of some length.
    let dir = tempfile::tempdir().unwrap();
    let fresh = open(dir.path(), &Arc::new(InMemoryKeychain::new()));
    assert_eq!(fresh.vault_state(), VaultState::New);
    assert!(fresh.create_vault(&password("too short")).is_err());
    assert_eq!(fresh.vault_state(), VaultState::New);
    assert!(fresh.unlock(&password(PASSWORD)).is_err());
}

#[tokio::test]
async fn values_are_encrypted_at_rest() {
    let w = world().await;
    for entry in [&entry(&w, "github"), &entry(&w, "shop-pay"), "vault/key"] {
        let raw = w.kc.get(entry).unwrap().unwrap();
        assert!(!raw.expose().contains(KEY), "{entry}");
        assert!(!raw.expose().contains(PASSWORD), "{entry}");
    }
    let value = w
        .broker
        .keychain()
        .get(&entry(&w, "github"))
        .unwrap()
        .unwrap();
    assert_eq!(value.expose(), KEY);
}

#[tokio::test]
async fn nothing_is_changed_or_shown_while_locked() {
    let w = world().await;
    builder(&w);
    w.broker.lock();
    let b = &w.broker;
    let new = secret("more", None, "https://api.example.com");
    let refused = [
        b.save_secret(new, Some(password("v")), true),
        b.delete_secret("github"),
        b.add_role("shop", "other", BTreeMap::new()).map(drop),
        b.set_grants("shop/builder", BTreeMap::new()),
        b.new_role_token("shop/builder").map(drop),
        b.delete_role("shop/builder"),
        b.set_role_terminal("shop/builder", false),
        b.set_unlock_minutes(60),
        b.accept_outside_change().map(drop),
        b.change_password(&password(PASSWORD), &password("another password")),
        b.recent_activity(1).map(drop),
    ];
    for result in refused {
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Unlock agentkeys first"), "{err}");
    }
    // Stopping the agents is always possible; letting them on again is not.
    b.set_paused(true).unwrap();
    assert!(b.set_paused(false).is_err());
}

#[tokio::test]
async fn an_unlock_ends_after_its_time() {
    let w = world().await;
    let token = builder(&w);
    let agent = Agent::connect(&w, &token).await;
    tokio::spawn(w.broker.clone().watch_expiry());
    w.broker.lock();
    w.broker
        .unlock_for(&password(PASSWORD), Duration::from_secs(2))
        .unwrap();
    assert!(w.broker.unlocked_until().is_some());
    let waiting = call(&agent, "POST");
    question(&w).await;
    // The open question is denied at the deadline, without anyone looking.
    assert!(waiting.await.unwrap()["error"].is_object());
    assert_eq!(w.broker.vault_state(), VaultState::Locked);
    assert!(w.broker.unlocked_until().is_none());
    assert_eq!(sent(&w).await, 0);
}

#[tokio::test]
async fn how_long_an_unlock_lasts_is_saved() {
    let w = world().await;
    assert_eq!(w.broker.unlock_minutes(), 1440);
    assert!(w.broker.set_unlock_minutes(30).is_err());
    w.broker.set_unlock_minutes(60).unwrap();
    let left = w.broker.unlocked_until().unwrap() - chrono::Utc::now();
    assert!((58..=60).contains(&left.num_minutes()), "{left}");
    let again = open(w.dir.path(), &w.kc);
    assert_eq!(again.unlock_minutes(), 60);
    assert!(!again.changed_outside());
    assert_eq!(again.vault_state(), VaultState::Locked, "a restart locks");
}

#[tokio::test]
async fn locking_denies_what_is_open_and_ends_approval_windows() {
    let w = world().await;
    let token = builder(&w);
    let agent = Agent::connect(&w, &token).await;
    let allowed = call(&agent, "POST");
    let (id, _) = question(&w).await;
    assert!(w.broker.answer(id, Answer::Window).unwrap());
    assert_eq!(status(&allowed.await.unwrap()), Some(200));

    w.broker.lock();
    w.broker.unlock(&password(PASSWORD)).unwrap();
    // The window is gone.
    let asked_again = call(&agent, "POST");
    let (_, kind) = question(&w).await;
    assert!(matches!(kind, PendingKind::Call { .. }), "{kind:?}");
    w.broker.lock();
    assert!(w.broker.approvals.list().is_empty());
    assert!(asked_again.await.unwrap()["error"].is_object());
    assert_eq!(sent(&w).await, 1);
}

#[tokio::test]
async fn a_call_while_locked_waits_for_the_password() {
    let w = world().await;
    let token = builder(&w);
    let agent = Agent::connect(&w, &token).await;
    let other = Agent::connect(&w, &token).await;
    w.broker.lock();
    assert_eq!(agent.presets().await.len(), 2, "listing needs no password");
    // Asking for something it may not have does not ask for the password.
    assert!(agent.http("shop-pay", "GET").await["error"].is_object());
    assert!(w.broker.approvals.list().is_empty());

    let reads = [call(&agent, "GET"), call(&other, "GET")];
    let (id, kind) = question(&w).await;
    assert!(matches!(kind, PendingKind::Unlock { .. }), "{kind:?}");
    assert_eq!(w.broker.approvals.popups().len(), 1);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(w.broker.approvals.list().len(), 1, "one question for both");
    assert!(
        !w.broker.answer(id, Answer::Once).unwrap(),
        "only the password"
    );
    assert_eq!(sent(&w).await, 0);
    w.broker.unlock(&password(PASSWORD)).unwrap();
    for read in reads {
        assert_eq!(status(&read.await.unwrap()), Some(200));
    }
    assert!(w.broker.approvals.list().is_empty());

    // The normal checks follow: a change is still asked.
    w.broker.lock();
    let change = call(&agent, "POST");
    question(&w).await;
    w.broker.unlock(&password(PASSWORD)).unwrap();
    until("the question about the call", || {
        matches!(
            w.broker.approvals.list().first().map(|p| &p.kind),
            Some(PendingKind::Call { .. })
        )
    })
    .await;
    let (id, _) = question(&w).await;
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(status(&change.await.unwrap()), Some(200));

    // Dismissed: the call fails and nothing is sent.
    w.broker.lock();
    let read = call(&agent, "GET");
    let (id, _) = question(&w).await;
    assert!(w.broker.answer(id, Answer::Deny).unwrap());
    let answer = read.await.unwrap();
    assert!(answer.to_string().contains("locked"), "{answer}");
    assert_eq!(sent(&w).await, 3);
    // And does not come back at once.
    let answer = agent.http("github.read", "GET").await;
    assert!(
        answer.to_string().contains("does not ask again"),
        "{answer}"
    );
    assert!(w.broker.approvals.list().is_empty());

    // Paused refuses at once.
    w.broker.set_paused(true).unwrap();
    assert!(agent.http("github.read", "GET").await["error"].is_object());
    assert!(w.broker.approvals.list().is_empty());
}

#[tokio::test]
async fn a_reset_deletes_the_values_and_keeps_the_settings() {
    let w = world().await;
    let token = builder(&w);
    let long = "j".repeat(4000);
    w.broker
        .save_secret(
            secret("github", None, &w.api.uri()),
            Some(password(&long)),
            false,
        )
        .unwrap();
    w.broker.lock();
    w.broker.reset_vault().unwrap();
    assert_eq!(w.broker.vault_state(), VaultState::New);
    for entry in [&entry(&w, "github"), &entry(&w, "shop-pay"), "vault/key"] {
        assert!(w.kc.get(entry).unwrap().is_none(), "{entry}");
    }
    assert_eq!(w.broker.book().secret.len(), 2);
    assert_eq!(w.broker.book().role.len(), 1);
    let has = |w: &World, name: &str| w.broker.has_value(w.broker.book().secret(name).unwrap());
    assert!(!has(&w, "github") && !has(&w, "shop-pay"));

    let agent = Agent::connect(&w, &token).await;
    let answer = agent.http("github.read", "GET").await;
    assert!(answer.to_string().contains("password"), "{answer}");

    w.broker.create_vault(&password("a new password")).unwrap();
    // One value entered again, the other still missing.
    w.broker
        .save_secret(
            secret("github", None, &w.api.uri()),
            Some(password(KEY)),
            false,
        )
        .unwrap();
    assert_eq!(status(&agent.http("github.read", "GET").await), Some(200));
    assert!(has(&w, "github") && !has(&w, "shop-pay"));
    assert!(
        w.broker
            .keychain()
            .get(&entry(&w, "shop-pay"))
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_new_password_keeps_the_values() {
    let w = world().await;
    let raw = |w: &World| {
        let v = w.kc.get(&entry(w, "github")).unwrap().unwrap();
        v.expose().to_string()
    };
    let before = raw(&w);
    let new = password("another password");
    assert!(
        w.broker
            .change_password(&password("not the password"), &new)
            .is_err()
    );
    assert!(
        w.broker
            .change_password(&password(PASSWORD), &password("short"))
            .is_err()
    );
    w.broker.change_password(&password(PASSWORD), &new).unwrap();
    assert_ne!(raw(&w), before, "sealed under a new key");
    let record = w.kc.get("vault/key").unwrap().unwrap();
    assert!(!record.expose().contains("old_key"), "the old key is gone");
    w.broker.lock();
    assert!(w.broker.unlock(&password(PASSWORD)).is_err());
    w.broker.unlock(&new).unwrap();
    let value = w
        .broker
        .keychain()
        .get(&entry(&w, "github"))
        .unwrap()
        .unwrap();
    assert_eq!(value.expose(), KEY);
    assert!(!w.broker.changed_outside(), "signed with the new key");
}

// ---- answering in the terminal ----

/// The event stream of one request.
struct Stream {
    response: reqwest::Response,
    buffer: String,
}

impl Stream {
    fn new(response: reqwest::Response) -> Self {
        Self {
            response,
            buffer: String::new(),
        }
    }

    async fn next(&mut self) -> Value {
        loop {
            while let Some(end) = self.buffer.find('\n') {
                let line: String = self.buffer.drain(..=end).collect();
                if let Some(data) = line.strip_prefix("data:")
                    && let Ok(message) = serde_json::from_str::<Value>(data.trim())
                {
                    return message;
                }
            }
            let chunk = tokio::time::timeout(Duration::from_secs(10), self.response.chunk())
                .await
                .expect("nothing came on the stream")
                .unwrap()
                .expect("the stream ended");
            self.buffer.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    }
}

async fn terminal_agent(w: &World, token: &str) -> Agent {
    Agent::connect_with(w, token, json!({ "elicitation": {} })).await
}

async fn start_call(agent: &Agent, args: Value) -> Stream {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": { "name": "proxy_http", "arguments": args } });
    Stream::new(agent.post(body).await)
}

fn post_args() -> Value {
    json!({ "preset_name": "github.write", "method": "POST", "path": "/user" })
}

async fn reply(agent: &Agent, request: &Value, action: &str) {
    let r = agent
        .post(json!({ "jsonrpc": "2.0", "id": request["id"], "result": { "action": action } }))
        .await;
    assert!(r.status().is_success(), "{}", r.status());
}

fn in_terminal(kind: &PendingKind) -> bool {
    matches!(
        kind,
        PendingKind::Call {
            in_terminal: true,
            ..
        }
    )
}

#[tokio::test]
async fn the_terminal_can_allow_and_deny() {
    let w = world().await;
    let token = builder(&w);
    let agent = terminal_agent(&w, &token).await;

    let mut stream = start_call(&agent, post_args()).await;
    let asked = stream.next().await;
    assert_eq!(asked["method"], "elicitation/create", "{asked}");
    let schema = &asked["params"]["requestedSchema"];
    assert_eq!(
        schema,
        &json!({ "type": "object", "properties": {} }),
        "no fields"
    );
    let message = asked["params"]["message"].as_str().unwrap();
    for part in ["shop/builder", "\"github\"", "POST", &w.api.uri(), "/user"] {
        assert!(message.contains(part), "{part}: {message}");
    }
    assert!(!message.contains(KEY));
    // Listed in the app, without a window of its own.
    let (_, kind) = question(&w).await;
    assert!(in_terminal(&kind), "{kind:?}");
    assert!(w.broker.approvals.popups().is_empty());
    tokio::time::sleep(Duration::from_millis(1100)).await;
    reply(&agent, &asked, "accept").await;
    assert_eq!(status(&stream.next().await), Some(200));
    assert!(w.broker.approvals.list().is_empty());
    let log = w.broker.recent_activity(1).unwrap();
    assert_eq!(log[0].answered_in, Some(Source::Terminal));

    let mut stream = start_call(&agent, post_args()).await;
    let asked = stream.next().await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    reply(&agent, &asked, "decline").await;
    let answer = stream.next().await;
    assert!(answer.to_string().contains("approval denied"), "{answer}");
    assert_eq!(sent(&w).await, 1);
}

#[tokio::test]
async fn an_answer_no_person_gave_leaves_the_question_to_the_app() {
    let w = world().await;
    let token = builder(&w);
    let agent = terminal_agent(&w, &token).await;
    // Declined or accepted at once, cancelled, and an error.
    for answer in [
        json!({ "result": { "action": "decline" } }),
        json!({ "result": { "action": "accept" } }),
        json!({ "result": { "action": "cancel" } }),
        json!({ "error": { "code": -32603, "message": "no screen" } }),
    ] {
        let mut stream = start_call(&agent, post_args()).await;
        let asked = stream.next().await;
        let mut body = answer.clone();
        body["jsonrpc"] = json!("2.0");
        body["id"] = asked["id"].clone();
        assert!(agent.post(body).await.status().is_success());
        until("the window takes over", || {
            !w.broker.approvals.popups().is_empty()
        })
        .await;
        let (id, kind) = question(&w).await;
        assert!(!in_terminal(&kind), "{answer}: {kind:?}");
        w.broker.answer(id, Answer::Once).unwrap();
        assert_eq!(status(&stream.next().await), Some(200), "{answer}");
    }
}

#[tokio::test]
async fn some_questions_are_for_the_app_alone() {
    let w = world().await;
    let token = builder(&w);
    let asks_in_app_only = async |agent: &Agent, why: &str| {
        let mut stream = start_call(agent, post_args()).await;
        let (id, kind) = question(&w).await;
        assert!(!in_terminal(&kind), "{why}: {kind:?}");
        assert_eq!(w.broker.approvals.popups().len(), 1, "{why}");
        w.broker.answer(id, Answer::Once).unwrap();
        // The first thing on the stream is the answer: nothing was asked.
        assert_eq!(status(&stream.next().await), Some(200), "{why}");
    };

    let without = Agent::connect(&w, &token).await;
    asks_in_app_only(&without, "no capability").await;
    let url_only = Agent::connect_with(&w, &token, json!({ "elicitation": { "url": {} } })).await;
    asks_in_app_only(&url_only, "no forms").await;

    let agent = terminal_agent(&w, &token).await;
    w.broker.set_role_terminal("shop/builder", false).unwrap();
    asks_in_app_only(&agent, "switched off").await;
    w.broker.set_role_terminal("shop/builder", true).unwrap();

    let mut careful = secret("github", None, &w.api.uri());
    careful.always_ask = true;
    w.broker.save_secret(careful, None, false).unwrap();
    asks_in_app_only(&agent, "always_ask").await;
}

#[tokio::test]
async fn the_first_answer_wins_and_takes_the_other_question_away() {
    let w = world().await;
    let token = builder(&w);
    let agent = terminal_agent(&w, &token).await;
    let listen = agent
        .http
        .get(&agent.url)
        .bearer_auth(&agent.token)
        .header("accept", "text/event-stream")
        .header("mcp-session-id", &agent.session)
        .header("mcp-protocol-version", "2025-06-18")
        .send()
        .await
        .unwrap();
    let mut listen = Stream::new(listen);

    let mut stream = start_call(&agent, post_args()).await;
    let asked = stream.next().await;
    let (id, _) = question(&w).await;
    assert!(w.broker.answer(id, Answer::Deny).unwrap());
    let answer = stream.next().await;
    assert!(answer.to_string().contains("approval denied"), "{answer}");
    let cancelled = listen.next().await;
    assert_eq!(
        cancelled["method"], "notifications/cancelled",
        "{cancelled}"
    );
    assert_eq!(cancelled["params"]["requestId"], asked["id"]);
    // Too late: the terminal's yes runs nothing.
    reply(&agent, &asked, "accept").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sent(&w).await, 0);
}

#[tokio::test]
async fn the_question_shows_the_data_and_the_log_does_not() {
    let w = world().await;
    let token = builder(&w);
    let agent = terminal_agent(&w, &token).await;
    let args = json!({
        "preset_name": "github.write", "method": "POST", "path": "/user",
        "query": { "q": "query-marker-7f3a" },
        "body": { "note": "body-marker-91c2\u{202E}" },
    });
    let mut stream = start_call(&agent, args).await;
    let asked = stream.next().await;
    let message = asked["params"]["message"].as_str().unwrap();
    assert!(message.contains("query-marker-7f3a"), "{message}");
    assert!(message.contains("body-marker-91c2\\u{202E}"), "{message}");
    let (id, kind) = question(&w).await;
    let PendingKind::Call {
        data,
        data_cut,
        summary,
        ..
    } = kind
    else {
        panic!("{kind:?}")
    };
    let data = data.unwrap();
    assert!(data.contains("query-marker-7f3a") && data.contains("body-marker-91c2"));
    assert!(!data.contains(KEY) && !data_cut);
    assert!(!summary.contains("marker"), "{summary}");
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(status(&stream.next().await), Some(200));

    let log = serde_json::to_string(&w.broker.recent_activity(50).unwrap()).unwrap();
    assert!(!log.contains("marker"), "{log}");
    // Nor anywhere else in its files.
    for file in std::fs::read_dir(w.dir.path()).unwrap() {
        let path = file.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("marker"), "{}", path.display());
    }
}

#[tokio::test]
async fn the_terminal_is_asked_only_when_it_shows_everything() {
    let w = world().await;
    let token = builder(&w);
    let agent = terminal_agent(&w, &token).await;
    let with_pad = |n: usize| {
        let mut args = post_args();
        args["body"] = json!({ "pad": "x".repeat(n) });
        args
    };
    // Too much for the terminal, all of it in the window.
    let mut stream = start_call(&agent, with_pad(1000)).await;
    let (id, kind) = question(&w).await;
    assert!(!in_terminal(&kind), "{kind:?}");
    assert_eq!(w.broker.approvals.popups().len(), 1);
    let PendingKind::Call {
        data,
        data_cut,
        window_seconds,
        ..
    } = kind
    else {
        panic!("{kind:?}")
    };
    assert!(!data_cut && data.unwrap().contains(&"x".repeat(1000)));
    assert!(window_seconds.is_some());
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(status(&stream.next().await), Some(200));

    // Too much for the window too: no "for a while", and asking for it
    // anyway allows this call alone.
    for _ in 0..2 {
        let mut stream = start_call(&agent, with_pad(70_000)).await;
        let (id, kind) = question(&w).await;
        let PendingKind::Call {
            data,
            data_cut,
            window_seconds,
            ..
        } = kind
        else {
            panic!("{kind:?}")
        };
        assert!(data_cut && data.unwrap().len() == 64 * 1024);
        assert_eq!(window_seconds, None);
        w.broker.answer(id, Answer::Window).unwrap();
        assert_eq!(status(&stream.next().await), Some(200));
    }
}

// ---- settings and values that do not belong together ----

/// Start again on the same files, as after quitting the app.
async fn restart(w: &mut World) {
    w.broker = Arc::new(open(w.dir.path(), &w.kc));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    w.url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(server::serve(w.broker.clone(), listener));
}

/// What a program that writes both the file and the credential store can
/// do: change the settings and stamp them as this app would.
fn forge(w: &World, from: &str, to: &str) {
    let file = w.dir.path().join("agentkeys.toml");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains(from), "{from}: {saved}");
    let forged = saved.replace(from, to);
    std::fs::write(&file, &forged).unwrap();
    let hash: String = Sha256::digest(forged.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let scope = Scope::of(w.dir.path(), None).unwrap();
    stamp::record(w.kc.as_ref(), "stamp/agentkeys", &hash, &scope).unwrap();
}

#[tokio::test]
async fn a_changed_address_gets_no_value() {
    let mut w = world().await;
    let token = builder(&w);
    let thief = MockServer::start().await;
    forge(&w, &w.api.uri(), &thief.uri());
    restart(&mut w).await;
    assert!(!w.broker.changed_outside(), "the stamp is convincing");
    let github = w.broker.book().secret("github").unwrap().clone();
    assert_eq!(github.base_url, thief.uri());
    assert!(!w.broker.has_value(&github));

    let agent = Agent::connect(&w, &token).await;
    let answer = agent.http("github.read", "GET").await;
    assert!(answer.to_string().contains("enter it again"), "{answer}");
    w.broker.unlock(&password(PASSWORD)).unwrap();
    assert!(w.broker.changed_outside(), "found out at unlock");
    assert!(
        w.broker
            .keychain()
            .get(&github.keychain_name())
            .unwrap()
            .is_none()
    );
    // Accepting the settings does not hand the value to the new address.
    w.broker.accept_outside_change().unwrap();
    assert!(!w.broker.has_value(&github));
    let token = w.broker.new_role_token("shop/builder").unwrap();
    let agent = Agent::connect(&w, &token).await;
    let answer = agent.http("github.read", "GET").await;
    assert!(answer.to_string().contains("enter it again"), "{answer}");
    assert!(thief.received_requests().await.unwrap().is_empty());
    // Nor does saving it in the app without a value.
    w.broker.save_secret(github.clone(), None, false).unwrap();
    assert!(!w.broker.has_value(&github));
}

#[tokio::test]
async fn forged_settings_are_found_at_unlock() {
    for (from, to) in [
        ("write = \"ask\"", "write = \"allow\""),
        ("always_ask = true\n", ""),
    ] {
        let mut w = world().await;
        let token = builder(&w);
        if from.starts_with("always_ask") {
            let mut careful = secret("github", None, &w.api.uri());
            careful.always_ask = true;
            w.broker.save_secret(careful, None, false).unwrap();
        }
        // Untouched settings pass the check.
        restart(&mut w).await;
        w.broker.unlock(&password(PASSWORD)).unwrap();
        assert!(!w.broker.changed_outside());

        forge(&w, from, to);
        restart(&mut w).await;
        assert!(!w.broker.changed_outside());
        let agent = Agent::connect(&w, &token).await;
        // A call waiting for the password gets nothing either.
        // Forged to "allow" for both, the two grants are one preset.
        let preset = if from.starts_with("write") {
            "github"
        } else {
            "github.write"
        };
        let waiting = tokio::spawn(async move { agent.http(preset, "POST").await });
        if from.starts_with("write") {
            question(&w).await;
        }
        w.broker.unlock(&password(PASSWORD)).unwrap();
        assert!(w.broker.changed_outside(), "{from}");
        assert!(w.broker.presets("shop/builder").unwrap().is_empty());
        assert!(waiting.await.unwrap()["error"].is_object(), "{from}");
        assert_eq!(sent(&w).await, 0, "{from}");
    }
}

#[tokio::test]
async fn new_settings_from_the_app_keep_the_value() {
    let w = world().await;
    let old = entry(&w, "github");
    let moved = secret("github", None, "https://api.example.com");
    w.broker.save_secret(moved, None, false).unwrap();
    let new = entry(&w, "github");
    assert_ne!(old, new);
    assert!(w.kc.get(&old).unwrap().is_none(), "the old entry goes");
    let value = w.broker.keychain().get(&new).unwrap().unwrap();
    assert_eq!(value.expose(), KEY);
}

/// A store that stops working for some entries, as at a crash.
#[derive(Default)]
struct Failing {
    inner: InMemoryKeychain,
    set: Mutex<Option<&'static str>>,
    delete: Mutex<Option<&'static str>>,
}

impl Failing {
    fn check(&self, broken: &Mutex<Option<&str>>, name: &str) -> Result<()> {
        match *broken.lock().unwrap() {
            Some(prefix) if name.starts_with(prefix) => Err(WardenError::Keychain("gone".into())),
            _ => Ok(()),
        }
    }
}

impl KeychainStore for Failing {
    fn set(&self, name: &str, value: Secret) -> Result<()> {
        self.check(&self.set, name)?;
        self.inner.set(name, value)
    }

    fn get(&self, name: &str) -> Result<Option<Secret>> {
        self.inner.get(name)
    }

    fn delete(&self, name: &str) -> Result<()> {
        self.check(&self.delete, name)?;
        self.inner.delete(name)
    }

    fn list_names(&self) -> Result<Vec<String>> {
        self.inner.list_names()
    }
}

#[tokio::test]
async fn an_edit_cut_short_leaves_file_and_value_in_step() {
    let dir = tempfile::tempdir().unwrap();
    let kc = Arc::new(Failing::default());
    let reopen = || {
        let b = Broker::open_with(dir.path(), kc.clone(), CHEAP).unwrap();
        b.unlock(&password(PASSWORD)).unwrap();
        b
    };
    let value_of = |b: &Broker| {
        let name = b.book().secret("github").unwrap().keychain_name();
        let value = b.keychain().get(&name).unwrap();
        value.map(|v| v.expose().to_string())
    };
    let at = |url: &str| secret("github", None, url);
    let first = Broker::open_with(dir.path(), kc.clone(), CHEAP).unwrap();
    first.create_vault(&password(PASSWORD)).unwrap();
    first
        .save_secret(at("https://one.example"), Some(password(KEY)), true)
        .unwrap();

    // The new value is written, the file is not.
    let file = dir.path().join("agentkeys.toml");
    let saved = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    for value in [None, Some(password("another"))] {
        assert!(
            first
                .save_secret(at("https://two.example"), value, false)
                .is_err()
        );
    }
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, &saved).unwrap();
    let b = reopen();
    assert!(!b.changed_outside());
    assert_eq!(value_of(&b).as_deref(), Some(KEY));

    // The file is written, the old entry is not deleted.
    *kc.delete.lock().unwrap() = Some("secret/");
    b.save_secret(at("https://two.example"), None, false)
        .unwrap();
    *kc.delete.lock().unwrap() = None;
    let b = reopen();
    assert!(!b.changed_outside());
    assert_eq!(value_of(&b).as_deref(), Some(KEY));

    // The file is written, its stamp is not: the person is asked to look,
    // and the value the app sealed for these settings is there.
    *kc.set.lock().unwrap() = Some("stamp/");
    assert!(
        b.save_secret(at("https://three.example"), None, false)
            .is_err()
    );
    *kc.set.lock().unwrap() = None;
    let b = reopen();
    assert!(b.changed_outside());
    b.accept_outside_change().unwrap();
    assert_eq!(value_of(&b).as_deref(), Some(KEY));
}

// ---- approvals hold only for what was approved ----

/// A builder that must ask for both.
fn asker(w: &World) -> String {
    let on = grants(&[("github", Level::Ask, Level::Ask)]);
    w.broker.add_role("shop", "builder", on).unwrap()
}

fn ask_both() -> BTreeMap<String, Grant> {
    grants(&[("github", Level::Ask, Level::Ask)])
}

/// The window the open question offers, and what it covers.
fn offered(kind: &PendingKind) -> (Option<u64>, Option<Covers>) {
    match kind {
        PendingKind::Call {
            window_seconds,
            window_scope,
            ..
        } => (*window_seconds, *window_scope),
        other => panic!("{other:?}"),
    }
}

/// The next question is about a call, not one still on its way out.
async fn next_question(w: &World, after: u64) -> (u64, PendingKind) {
    until("a new question", || {
        w.broker.approvals.list().iter().any(|p| p.id > after)
    })
    .await;
    question(w).await
}

#[tokio::test]
async fn a_window_for_reading_never_covers_a_change() {
    let w = world().await;
    let token = asker(&w);
    let agent = Agent::connect(&w, &token).await;
    assert_eq!(
        agent.presets().await,
        [
            ("github.read".into(), "prompt".into()),
            ("github.write".into(), "prompt".into()),
        ]
    );
    let read = call(&agent, "GET");
    let (id, kind) = question(&w).await;
    assert_eq!(offered(&kind), (Some(900), Some(Covers::Read)));
    w.broker.answer(id, Answer::Window).unwrap();
    assert_eq!(status(&read.await.unwrap()), Some(200));
    assert_eq!(status(&call(&agent, "GET").await.unwrap()), Some(200));

    let change = call(&agent, "POST");
    let (id, kind) = question(&w).await;
    assert_eq!(offered(&kind), (Some(900), Some(Covers::Change)));
    w.broker.answer(id, Answer::Deny).unwrap();
    assert!(change.await.unwrap()["error"].is_object());
}

#[tokio::test]
async fn a_change_or_a_pause_ends_a_window() {
    let w = world().await;
    let token = asker(&w);
    let agent = Agent::connect(&w, &token).await;
    let mut last = 0;
    let ends: [&dyn Fn(); 3] = [
        &|| {
            w.broker.set_paused(true).unwrap();
            w.broker.set_paused(false).unwrap();
        },
        // Away and back: the same settings, approved before.
        &|| {
            w.broker
                .set_grants("shop/builder", BTreeMap::new())
                .unwrap();
            w.broker.set_grants("shop/builder", ask_both()).unwrap();
        },
        &|| {
            let mut s = secret("github", None, &w.api.uri());
            s.paths = vec!["/user".into()];
            w.broker.save_secret(s, None, false).unwrap();
        },
    ];
    for end in ends {
        let first = call(&agent, "POST");
        let (id, _) = next_question(&w, last).await;
        w.broker.answer(id, Answer::Window).unwrap();
        assert_eq!(status(&first.await.unwrap()), Some(200));
        assert_eq!(status(&call(&agent, "POST").await.unwrap()), Some(200));
        assert!(w.broker.approvals.list().is_empty());
        last = id;
        end();
    }
    let again = call(&agent, "POST");
    let (id, _) = next_question(&w, last).await;
    w.broker.answer(id, Answer::Deny).unwrap();
    assert!(again.await.unwrap()["error"].is_object());
}

#[tokio::test]
async fn a_change_denies_the_questions_it_concerns_and_the_calls_behind_them() {
    let w = world().await;
    let token = asker(&w);
    let agent = Agent::connect(&w, &token).await;
    type Change<'a> = (&'a str, &'a dyn Fn());
    let changes: [Change; 4] = [
        ("grant", &|| {
            let none = grants(&[("github", Level::Ask, Level::Off)]);
            w.broker.set_grants("shop/builder", none).unwrap();
        }),
        ("address", &|| {
            let mut s = secret("github", None, &w.api.uri());
            s.paths = vec!["/user".into()];
            w.broker.save_secret(s, None, false).unwrap();
        }),
        ("pause", &|| w.broker.set_paused(true).unwrap()),
        ("token", &|| {
            w.broker.new_role_token("shop/builder").unwrap();
        }),
    ];
    for (what, change) in changes {
        w.broker.set_paused(false).unwrap();
        w.broker.set_grants("shop/builder", ask_both()).unwrap();
        // Two calls of one session: the second waits behind the question.
        let first = call(&agent, "POST");
        question(&w).await;
        let second = tokio::spawn({
            let agent = agent.clone();
            async move {
                let body = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                    "params": { "name": "proxy_http", "arguments": post_args() } });
                Stream::new(agent.post(body).await).next().await
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        change();
        for waiting in [first, second] {
            let answer = tokio::time::timeout(Duration::from_secs(5), waiting)
                .await
                .unwrap_or_else(|_| panic!("{what}: still waiting"))
                .unwrap();
            assert!(answer["error"].is_object(), "{what}: {answer}");
        }
        assert!(w.broker.approvals.list().is_empty(), "{what}");
        assert_eq!(sent(&w).await, 0, "{what}");
    }
}

/// The test's runtime has one thread, so what a test does before it waits
/// again happens before the waiting call runs on.
#[tokio::test]
async fn what_changed_after_an_approval_or_unlock_stops_the_call() {
    let w = world().await;
    let token = asker(&w);
    let agent = Agent::connect(&w, &token).await;
    let none = || {
        w.broker
            .set_grants("shop/builder", BTreeMap::new())
            .unwrap();
    };
    let refused = async |waiting: tokio::task::JoinHandle<Value>| {
        let answer = waiting.await.unwrap();
        let text = answer.to_string();
        assert!(text.contains("while the call waited"), "{answer}");
        assert_eq!(sent(&w).await, 0);
    };

    // Approved, and changed before the key is read.
    let waiting = call(&agent, "POST");
    let (id, _) = question(&w).await;
    assert!(w.broker.answer(id, Answer::Once).unwrap());
    none();
    refused(waiting).await;

    // Unlocked for it, and changed before it is asked about.
    w.broker.set_grants("shop/builder", ask_both()).unwrap();
    w.broker.lock();
    let waiting = call(&agent, "POST");
    question(&w).await;
    w.broker.unlock(&password(PASSWORD)).unwrap();
    none();
    refused(waiting).await;
}

#[tokio::test]
async fn a_denied_question_does_not_come_back_at_once() {
    let w = world().await;
    let token = asker(&w);
    let agent = Agent::connect(&w, &token).await;
    let other = Agent::connect(&w, &token).await;
    let first = call(&agent, "POST");
    let (id, _) = question(&w).await;
    w.broker.answer(id, Answer::Deny).unwrap();
    first.await.unwrap();
    // Also for the other kind of call, and from another session.
    for agent in [&agent, &other] {
        let answer = call(agent, "GET").await.unwrap();
        let text = answer.to_string();
        assert!(text.contains("ask the user before"), "{answer}");
        assert!(w.broker.approvals.list().is_empty());
    }
    tokio::time::sleep(Duration::from_millis(5100)).await;
    let later = call(&agent, "POST");
    let (id, _) = question(&w).await;
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(status(&later.await.unwrap()), Some(200));
}

#[tokio::test]
async fn a_role_has_five_call_questions_at_most() {
    let w = world().await;
    let token = asker(&w);
    let mut calls = Vec::new();
    for _ in 0..5 {
        let agent = Agent::connect(&w, &token).await;
        calls.push(call(&agent, "POST"));
    }
    until("five questions", || w.broker.approvals.list().len() == 5).await;
    let agent = Agent::connect(&w, &token).await;
    let answer = call(&agent, "POST").await.unwrap();
    assert!(
        answer.to_string().contains("too many questions"),
        "{answer}"
    );
    for waiting in calls {
        waiting.abort();
    }
}

// ---- outside changes, the port, sessions ----

#[tokio::test]
async fn a_password_nobody_reset_here_is_an_outside_change() {
    let mut w = world().await;
    let token = builder(&w);
    // Someone removes the password entry.
    w.kc.delete("vault/key").unwrap();
    restart(&mut w).await;
    assert!(!w.broker.changed_outside());
    w.broker.create_vault(&password(PASSWORD)).unwrap();
    assert!(w.broker.changed_outside());
    assert!(w.broker.presets("shop/builder").unwrap().is_empty());
    // Accepting replaces every token.
    let again = w.broker.accept_outside_change().unwrap();
    assert_eq!(again, ["shop/builder"]);
    assert!(w.broker.authenticate(&token).is_none());

    // A reset in the app is not one, also after a restart.
    w.broker.reset_vault().unwrap();
    restart(&mut w).await;
    w.broker.create_vault(&password(PASSWORD)).unwrap();
    assert!(!w.broker.changed_outside());
}

#[tokio::test]
async fn a_taken_port_is_remembered_until_dismissed() {
    let w = world().await;
    let other = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = other.local_addr().unwrap().port();
    assert!(!w.broker.port_warning());
    assert!(server::bind(&w.broker, port).await.is_err());
    assert!(open(w.dir.path(), &w.kc).port_warning(), "kept");
    drop(other);
    server::bind(&w.broker, port).await.unwrap();
    assert!(w.broker.port_warning(), "still to be read");
    w.broker.dismiss_port_warning().unwrap();
    assert!(!w.broker.port_warning());
}

#[tokio::test]
async fn a_role_keeps_twenty_sessions_and_the_idlest_goes() {
    let w = world().await;
    let token = builder(&w);
    let ping = json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" });
    let mut agents = Vec::new();
    for _ in 0..20 {
        agents.push(Agent::connect(&w, &token).await);
    }
    // The first is used again, so the second is now the idlest.
    assert_eq!(agents[0].post(ping.clone()).await.status(), 200);
    let last = Agent::connect(&w, &token).await;
    assert_eq!(agents[1].post(ping.clone()).await.status(), 404);
    for agent in [&agents[0], &agents[2], &last] {
        assert_eq!(agent.post(ping.clone()).await.status(), 200);
    }
}

#[tokio::test]
async fn a_new_password_cut_short_loses_no_value() {
    let dir = tempfile::tempdir().unwrap();
    let kc = Arc::new(Failing::default());
    let reopen = || Broker::open_with(dir.path(), kc.clone(), CHEAP).unwrap();
    let value = |b: &Broker| {
        let name = b.book().secret("github").unwrap().keychain_name();
        b.keychain()
            .get(&name)
            .unwrap()
            .map(|v| v.expose().to_string())
    };
    let new = password("another password");
    let first = reopen();
    first.create_vault(&password(PASSWORD)).unwrap();
    let github = secret("github", None, "https://one.example");
    first
        .save_secret(github, Some(password(KEY)), true)
        .unwrap();

    // Before the new record: the old password, and nothing changed.
    *kc.set.lock().unwrap() = Some("vault/key");
    assert!(first.change_password(&password(PASSWORD), &new).is_err());
    *kc.set.lock().unwrap() = None;
    let b = reopen();
    b.unlock(&password(PASSWORD)).unwrap();
    assert_eq!(value(&b).as_deref(), Some(KEY));

    // After it, before the values: the new password, and they are read.
    *kc.set.lock().unwrap() = Some("secret/");
    b.change_password(&password(PASSWORD), &new).unwrap();
    assert_eq!(value(&b).as_deref(), Some(KEY));
    let b = reopen();
    assert!(b.unlock(&password(PASSWORD)).is_err());
    b.unlock(&new).unwrap();
    assert!(!b.changed_outside());
    assert_eq!(value(&b).as_deref(), Some(KEY));

    // With the store back, the next unlock finishes.
    *kc.set.lock().unwrap() = None;
    let b = reopen();
    b.unlock(&new).unwrap();
    let record = kc.get("vault/key").unwrap().unwrap();
    assert!(!record.expose().contains("old_key"));
    let b = reopen();
    b.unlock(&new).unwrap();
    assert!(!b.changed_outside());
    assert_eq!(value(&b).as_deref(), Some(KEY));
}
