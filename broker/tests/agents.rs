//! Agents as they really connect: MCP over HTTP to a running server.

use agentkeys_broker::{Answer, Broker, Grant, Level, PendingKind, SecretEntry, SendAs, server};
use mcp_warden_core::keychain::KeychainStore;
use mcp_warden_core::keychain::memory::InMemoryKeychain;
use mcp_warden_core::secret::Secret;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{header, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "sk-very-secret-value";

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
    let broker = Arc::new(Broker::open(dir.path(), kc.clone()).unwrap());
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
        let mut agent = Self {
            http: reqwest::Client::new(),
            url: w.url.clone(),
            token: token.into(),
            session: String::new(),
        };
        let r = agent
            .post(
                json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {},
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
    let call = tokio::spawn({
        let a = agent.clone();
        async move { a.http("github", "POST").await }
    });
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
    assert!(call.await.unwrap()["error"].is_object());
    assert!(w.api.received_requests().await.unwrap().is_empty());
    assert!(
        !w.broker.approvals.answer(id, Answer::Once),
        "answered once"
    );

    // Allowed for a while: the next call asks nobody, another session does.
    let call = tokio::spawn({
        let a = agent.clone();
        async move { a.http("github", "POST").await }
    });
    let (id, _) = question(&w).await;
    w.broker.approvals.answer(id, Answer::Window);
    assert_eq!(status(&call.await.unwrap()), Some(200));
    assert_eq!(status(&agent.http("github", "POST").await), Some(200));

    let other = Agent::connect(&w, &token).await;
    let call = tokio::spawn(async move { other.http("github", "POST").await });
    let (id, _) = question(&w).await;
    w.broker.approvals.answer(id, Answer::Deny);
    assert!(call.await.unwrap()["error"].is_object());

    let log = w.broker.recent_activity(50).unwrap();
    assert!(
        log.iter()
            .all(|e| e.session.as_deref() == Some("shop/builder"))
    );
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
    assert!(agent.http("github", "GET").await["error"].is_object());
    // A restart does not end a pause.
    let restarted = Broker::open(w.dir.path(), w.kc.clone()).unwrap();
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
        ("Stripe", "create a testcharge")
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
    let call = tokio::spawn({
        let a = agent.clone();
        async move { a.http("github", "POST").await }
    });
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

    let again = Broker::open(w.dir.path(), w.kc.clone()).unwrap();
    assert!(!again.changed_outside());
    assert_eq!(again.presets("shop/builder").unwrap().len(), 1);

    std::fs::write(&file, saved.replace("\"ask\"", "\"allow\"")).unwrap();
    let again = Broker::open(w.dir.path(), w.kc.clone()).unwrap();
    assert!(again.changed_outside());
    assert!(again.presets("shop/builder").unwrap().is_empty());
    assert!(again.delete_role("shop/builder").is_err());
    again.accept_outside_change().unwrap();
    assert_eq!(again.presets("shop/builder").unwrap().len(), 1);

    // A deleted file is not a fresh start either; a broken one is an error.
    std::fs::remove_file(&file).unwrap();
    assert!(
        Broker::open(w.dir.path(), w.kc.clone())
            .unwrap()
            .changed_outside()
    );
    std::fs::write(&file, "not toml").unwrap();
    assert!(Broker::open(w.dir.path(), w.kc.clone()).is_err());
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
    let stored = w.kc.get("secret/github").unwrap().unwrap();
    assert_eq!(stored.expose(), KEY);
    plain.name = "fresh".into();
    assert!(w.broker.save_secret(plain, value("new"), true).is_err());
    assert!(w.kc.get("secret/fresh").unwrap().is_none());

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

    w.broker.delete_secret("github").unwrap();
    assert!(w.kc.get("secret/github").unwrap().is_none());
}
