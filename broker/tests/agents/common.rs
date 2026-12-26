//! What the topics share: a broker with a server and an API, and an agent.

pub(crate) use agentkeys_broker::{
    Answer, Broker, Grant, Kdf, Level, PendingKind, Scope as Covers, SecretEntry, SendAs, Source,
    VaultState, server,
};
pub(crate) use mcp_warden_core::audit::AuditDecision;
pub(crate) use mcp_warden_core::error::{Result, WardenError};
pub(crate) use mcp_warden_core::keychain::KeychainStore;
pub(crate) use mcp_warden_core::keychain::memory::InMemoryKeychain;
pub(crate) use mcp_warden_core::secret::Secret;
pub(crate) use mcp_warden_core::stamp::{self, Scope};
pub(crate) use serde_json::{Value, json};
pub(crate) use sha2::{Digest, Sha256};
pub(crate) use std::collections::BTreeMap;
pub(crate) use std::sync::{Arc, Mutex};
pub(crate) use std::time::Duration;
pub(crate) use wiremock::matchers::{header, method, path};
pub(crate) use wiremock::{Mock, MockServer, ResponseTemplate};

pub(crate) const KEY: &str = "sk-very-secret-value";
pub(crate) const PASSWORD: &str = "correct horse battery";
/// Argon2id as cheap as it goes: the real cost would take minutes here.
pub(crate) const CHEAP: Kdf = Kdf {
    memory_kib: 8,
    passes: 1,
    lanes: 1,
};

pub(crate) fn password(p: &str) -> Secret {
    Secret::new(p.into())
}

pub(crate) fn open(dir: &std::path::Path, kc: &Arc<InMemoryKeychain>) -> Broker {
    Broker::open_with(dir, kc.clone(), CHEAP).unwrap()
}

pub(crate) struct World {
    pub(crate) broker: Arc<Broker>,
    pub(crate) kc: Arc<InMemoryKeychain>,
    pub(crate) dir: tempfile::TempDir,
    pub(crate) api: MockServer,
    pub(crate) url: String,
}

pub(crate) fn secret(name: &str, project: Option<&str>, base_url: &str) -> SecretEntry {
    SecretEntry {
        name: name.into(),
        description: format!("{name} API"),
        project: project.map(Into::into),
        base_url: base_url.into(),
        paths: vec![],
        always_ask: false,
        headers: Default::default(),
        form: false,
        send: SendAs::Bearer,
    }
}

pub(crate) fn grants(list: &[(&str, Level, Level)]) -> BTreeMap<String, Grant> {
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
pub(crate) async fn world() -> World {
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
pub(crate) struct Agent {
    pub(crate) http: reqwest::Client,
    pub(crate) url: String,
    pub(crate) token: String,
    pub(crate) session: String,
}

impl Agent {
    pub(crate) async fn connect(w: &World, token: &str) -> Self {
        Self::connect_with(w, token, json!({})).await
    }

    pub(crate) async fn connect_with(w: &World, token: &str, capabilities: Value) -> Self {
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

    pub(crate) async fn post(&self, body: Value) -> reqwest::Response {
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
    pub(crate) async fn rpc(&self, method: &str, params: Value) -> Value {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let text = self.post(body).await.text().await.unwrap();
        text.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
            .find(|v| v["id"] == 1)
            .unwrap_or_else(|| panic!("no answer in {text:?}"))
    }

    pub(crate) async fn tool(&self, name: &str, args: Value) -> Value {
        self.rpc("tools/call", json!({ "name": name, "arguments": args }))
            .await
    }

    pub(crate) async fn http(&self, preset: &str, method: &str) -> Value {
        self.tool(
            "proxy_http",
            json!({ "preset_name": preset, "method": method, "path": "/user" }),
        )
        .await
    }

    pub(crate) async fn presets(&self) -> Vec<(String, String)> {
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

pub(crate) fn status(answer: &Value) -> Option<u64> {
    answer["result"]["structuredContent"]["status"].as_u64()
}

/// The credential-store entry of a secret's value.
pub(crate) fn entry(w: &World, secret: &str) -> String {
    w.broker.book().secret(secret).unwrap().keychain_name()
}

/// How many times 10 ms something may take to happen: long, for a busy
/// computer. A test that works does not wait for it.
pub(crate) const PATIENCE: u32 = 6000;

/// Wait for a question and return its id and what it asks.
pub(crate) async fn question(w: &World) -> (u64, PendingKind) {
    for _ in 0..PATIENCE {
        if let Some(p) = w.broker.approvals.list().first() {
            assert_eq!(p.client, "claude-code 9.9");
            return (p.id, p.kind.clone());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nobody was asked");
}
/// A builder that may read on its own and must ask to change things.
pub(crate) fn builder(w: &World) -> String {
    w.broker
        .add_role(
            "shop",
            "builder",
            grants(&[("github", Level::Allow, Level::Ask)]),
        )
        .unwrap()
}

pub(crate) fn call(agent: &Agent, method: &'static str) -> tokio::task::JoinHandle<Value> {
    let agent = agent.clone();
    let preset = if method == "GET" {
        "github.read"
    } else {
        "github.write"
    };
    tokio::spawn(async move { agent.http(preset, method).await })
}

pub(crate) async fn sent(w: &World) -> usize {
    w.api.received_requests().await.unwrap().len()
}

pub(crate) async fn until(what: &str, ready: impl Fn() -> bool) {
    for _ in 0..PATIENCE {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

/// The event stream of one request.
pub(crate) struct Stream {
    pub(crate) response: reqwest::Response,
    pub(crate) buffer: String,
}

impl Stream {
    pub(crate) fn new(response: reqwest::Response) -> Self {
        Self {
            response,
            buffer: String::new(),
        }
    }

    pub(crate) async fn next(&mut self) -> Value {
        loop {
            while let Some(end) = self.buffer.find('\n') {
                let line: String = self.buffer.drain(..=end).collect();
                if let Some(data) = line.strip_prefix("data:")
                    && let Ok(message) = serde_json::from_str::<Value>(data.trim())
                {
                    return message;
                }
            }
            let chunk = tokio::time::timeout(Duration::from_secs(60), self.response.chunk())
                .await
                .expect("nothing came on the stream")
                .unwrap()
                .expect("the stream ended");
            self.buffer.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    }
}

pub(crate) async fn terminal_agent(w: &World, token: &str) -> Agent {
    Agent::connect_with(w, token, json!({ "elicitation": {} })).await
}

pub(crate) async fn start_call(agent: &Agent, args: Value) -> Stream {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": { "name": "proxy_http", "arguments": args } });
    Stream::new(agent.post(body).await)
}

pub(crate) fn post_args() -> Value {
    json!({ "preset_name": "github.write", "method": "POST", "path": "/user" })
}

pub(crate) async fn reply(agent: &Agent, request: &Value, action: &str) {
    let r = agent
        .post(json!({ "jsonrpc": "2.0", "id": request["id"], "result": { "action": action } }))
        .await;
    assert!(r.status().is_success(), "{}", r.status());
}

pub(crate) fn in_terminal(kind: &PendingKind) -> bool {
    matches!(
        kind,
        PendingKind::Call {
            in_terminal: true,
            ..
        }
    )
}
/// Start again on the same files, as after quitting the app.
pub(crate) async fn restart(w: &mut World) {
    w.broker = Arc::new(open(w.dir.path(), &w.kc));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    w.url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(server::serve(w.broker.clone(), listener));
}

/// A store that stops working for some entries, as at a crash.
#[derive(Default)]
pub(crate) struct Failing {
    pub(crate) inner: InMemoryKeychain,
    pub(crate) set: Mutex<Option<&'static str>>,
    pub(crate) delete: Mutex<Option<&'static str>>,
    pub(crate) get: Mutex<Option<&'static str>>,
}

impl Failing {
    pub(crate) fn check(&self, broken: &Mutex<Option<&str>>, name: &str) -> Result<()> {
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
        self.check(&self.get, name)?;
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

/// A builder that must ask for both.
pub(crate) fn asker(w: &World) -> String {
    let on = grants(&[("github", Level::Ask, Level::Ask)]);
    w.broker.add_role("shop", "builder", on).unwrap()
}

pub(crate) fn ask_both() -> BTreeMap<String, Grant> {
    grants(&[("github", Level::Ask, Level::Ask)])
}

/// The window the open question offers, and what it covers.
pub(crate) fn offered(kind: &PendingKind) -> (Option<u64>, Option<Covers>) {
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
pub(crate) async fn next_question(w: &World, after: u64) -> (u64, PendingKind) {
    until("a new question", || {
        w.broker.approvals.list().iter().any(|p| p.id > after)
    })
    .await;
    question(w).await
}
