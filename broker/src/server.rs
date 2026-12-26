//! The one local MCP server every agent connects to.
//!
//! A request says which role it is for by its token, and nothing else: each
//! role has an MCP service of its own, so a session opened with one role's
//! token cannot be continued with another's.

use crate::approvals::{
    AccessRequest, AskPerson, Asked, CALLER, Caller, Note, Source, Windowed, Windows, shown_data,
};
use crate::book::{Book, Level, MAX_ANSWER_BYTES, Role, role_id};
use crate::broker::{Broker, RolePresets, Session};
use crate::vault::VaultState;
use axum::Router;
use axum::body::{Body, HttpBody};
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use mcp_warden::executor::{ActionExecutor, NOT_DECIDED};
use mcp_warden::mcp::server::{ProxyHttpArgs, WardenServer};
use mcp_warden_core::audit::{AuditDecision, AuditEvent, AuditFilter, AuditOutcome, AuditSink};
use mcp_warden_core::error::{Result, WardenError};
use mcp_warden_core::keychain::KeychainStore;
use mcp_warden_core::secret::Secret;
use rmcp::ErrorData as McpError;
use rmcp::handler::server::router::tool::{ToolRoute, ToolRouter};
use rmcp::handler::server::tool::{IntoCallToolResult, ToolCallContext};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResponse, CallToolResult, JsonObject, Tool};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{
    SessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub const DEFAULT_PORT: u16 = 47321;

/// An agent may sit idle for most of a day and then carry on.
const SESSION_IDLE: Duration = Duration::from_hours(12);

/// What a session of a gone token still has to send.
const LAST_ANSWERS: Duration = Duration::from_secs(1);

/// How much of a refused request is still read, and for how long.
const REFUSED_BYTES: usize = 64 * 1024;
const REFUSED_WAIT: Duration = Duration::from_millis(500);

/// What a lock of the server says when a thread panicked while holding it.
const POISONED: &str = "server lock poisoned";

/// The most sessions of one role. Opening one more ends the one idle longest.
const MAX_SESSIONS: usize = 20;

/// Agents get HTTP calls only: `list_presets`, `proxy_http`,
/// `request_access` and `request_role`. In particular not `get_secret_for_env`, which would put
/// a secret's value into the conversation.
type Mcp = StreamableHttpService<WardenServer, LocalSessionManager>;

/// What `POST /show` does: open the app's main window.
pub type Show = Arc<dyn Fn() + Send + Sync>;

/// How often `/show` does it at most.
const SHOW_EVERY: Duration = Duration::from_secs(1);

struct Gate {
    broker: Arc<Broker>,
    port: u16,
    /// By role id.
    services: Mutex<HashMap<String, Arc<Service>>>,
    show: Option<Show>,
    shown: Mutex<Option<Instant>>,
}

/// The MCP server of one role and token, and its open sessions.
struct Service {
    token_hash: String,
    mcp: Mcp,
    sessions: Arc<LocalSessionManager>,
    /// The session ids, the longest idle one first.
    used: Mutex<Vec<String>>,
}

impl Service {
    fn touch(&self, id: &str) {
        let mut used = self.used.lock().expect(POISONED);
        if let Some(at) = used.iter().position(|s| s == id) {
            let id = used.remove(at);
            used.push(id);
        }
    }

    /// Count the new session `id` in, ending the longest idle beyond the
    /// limit.
    async fn opened(&self, id: &str) {
        let known = self.used.lock().expect(POISONED).clone();
        // Ended since: by the agent, or for being idle too long.
        for old in known {
            if !matches!(
                self.sessions.has_session(&old.as_str().into()).await,
                Ok(true)
            ) {
                self.used.lock().expect(POISONED).retain(|s| *s != old);
            }
        }
        let over: Vec<String> = {
            let mut used = self.used.lock().expect(POISONED);
            used.push(id.to_string());
            let extra = used.len().saturating_sub(MAX_SESSIONS);
            used.drain(..extra).collect()
        };
        for old in over {
            self.close(&old).await;
        }
    }

    async fn end(&self) {
        let all = std::mem::take(&mut *self.used.lock().expect(POISONED));
        for id in all {
            self.close(&id).await;
        }
    }

    async fn close(&self, id: &str) {
        if let Err(e) = self.sessions.close_session(&id.into()).await {
            tracing::warn!("could not end a session: {e}");
        }
    }
}

/// Listen on the server's port. A port another program holds is remembered:
/// that program now gets what agents send there.
///
/// # Errors
///
/// The port cannot be listened on.
pub async fn bind(broker: &Broker, port: u16) -> std::io::Result<tokio::net::TcpListener> {
    let bound = tokio::net::TcpListener::bind(("127.0.0.1", port)).await;
    if let Err(e) = &bound
        && e.kind() == std::io::ErrorKind::AddrInUse
    {
        broker.port_taken();
    }
    bound
}

/// Serve on `listener`, which must be bound to a loopback address.
///
/// # Errors
///
/// The address is not a loopback one, or serving fails.
pub async fn serve(broker: Arc<Broker>, listener: tokio::net::TcpListener) -> std::io::Result<()> {
    run(broker, listener, None).await
}

/// [`serve`], and answer `POST /show` by calling `show`: how a second start
/// of the app asks the first for its window. It takes no token and no body
/// and says nothing, so any program on this computer can open the window and
/// do nothing else.
///
/// # Errors
///
/// As [`serve`].
pub async fn serve_with_show(
    broker: Arc<Broker>,
    listener: tokio::net::TcpListener,
    show: Show,
) -> std::io::Result<()> {
    run(broker, listener, Some(show)).await
}

async fn run(
    broker: Arc<Broker>,
    listener: tokio::net::TcpListener,
    show: Option<Show>,
) -> std::io::Result<()> {
    let addr = listener.local_addr()?;
    if !addr.ip().is_loopback() {
        return Err(std::io::Error::other(
            "refusing to listen beyond this computer",
        ));
    }
    let changed = broker.approvals.subscribe();
    let gate = Arc::new(Gate {
        broker,
        port: addr.port(),
        services: Mutex::default(),
        show,
        shown: Mutex::default(),
    });
    let app = Router::new().fallback(handle).with_state(gate.clone());
    // Small answers are sent at once, not held back for more.
    let served = axum::serve(listener, app).tcp_nodelay(true);
    tokio::select! {
        ended = served.into_future() => ended,
        () = end_old_sessions(&gate, changed) => Ok(()),
    }
}

/// End the sessions of a service no request reaches any more, after the calls
/// that wait in them were told no.
fn end_soon(service: Arc<Service>) {
    tokio::spawn(async move {
        tokio::time::sleep(LAST_ANSWERS).await;
        service.end().await;
    });
}

/// End the sessions of a role that is gone or has another token, at once and
/// not only when the next request comes.
async fn end_old_sessions(gate: &Gate, mut changed: watch::Receiver<u64>) {
    while changed.changed().await.is_ok() {
        let book = gate.broker.book();
        let mut old = Vec::new();
        gate.services
            .lock()
            .expect(POISONED)
            .retain(|role, service| {
                let current = book
                    .role(role)
                    .is_some_and(|r| r.token_sha256 == service.token_hash);
                if !current {
                    old.push(service.clone());
                }
                current
            });
        for service in old {
            end_soon(service);
        }
    }
}

async fn handle(State(gate): State<Arc<Gate>>, request: Request) -> Response {
    let service = match admit(&gate, &request) {
        Ok(service) => service,
        Err(refused) => {
            read_rest(request).await;
            return *refused;
        }
    };
    let session = |headers: &axum::http::HeaderMap| {
        let id = headers.get("mcp-session-id")?.to_str().ok()?;
        Some(id.to_string())
    };
    let asked_for = session(request.headers());
    if let Some(id) = &asked_for {
        service.touch(id);
    }
    let response = service.mcp.handle(request).await.map(Body::new);
    if asked_for.is_none()
        && let Some(id) = session(response.headers())
    {
        service.opened(&id).await;
        // It has said who it is now: there is one more session to list.
        gate.broker.notify();
    }
    response
}

/// Read what is left of a refused request, if it is short and comes at once.
/// Closing a connection with unread data resets it, and the caller may then
/// never see why it was refused (seen on Windows).
async fn read_rest(request: Request) {
    let rest = axum::body::to_bytes(request.into_body(), REFUSED_BYTES);
    let _ = tokio::time::timeout(REFUSED_WAIT, rest).await;
}

/// The MCP service of the role `request` is for, or why it is refused.
fn admit(gate: &Gate, request: &Request) -> std::result::Result<Arc<Service>, Box<Response>> {
    let header = |name| request.headers().get(name).and_then(|v| v.to_str().ok());
    // A web page can reach a loopback port, directly or by pointing its own
    // name here (DNS rebinding). Agents are programs: they send this
    // server's address as `Host`, and no `Origin`.
    let ours = [
        format!("127.0.0.1:{}", gate.port),
        format!("localhost:{}", gate.port),
    ];
    if !header(header::HOST).is_some_and(|h| ours.iter().any(|o| o.eq_ignore_ascii_case(h))) {
        let why = refuse(StatusCode::MISDIRECTED_REQUEST, "wrong Host header");
        return Err(why.into());
    }
    if request.headers().contains_key(header::ORIGIN) {
        return Err(refuse(StatusCode::FORBIDDEN, "web pages may not connect").into());
    }
    if request.uri().path() == "/show" {
        return Err(gate.show(request).into());
    }
    if request.uri().path() != "/mcp" {
        return Err(refuse(StatusCode::NOT_FOUND, "the MCP endpoint is /mcp").into());
    }
    let Some((role, token_hash)) = header(header::AUTHORIZATION)
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .and_then(|(_, token)| gate.broker.authenticate(token.trim()))
    else {
        return Err(refuse(
            StatusCode::UNAUTHORIZED,
            "unknown role token; ask the user to connect this agent in agentkeys",
        )
        .into());
    };
    Ok(gate.service(role, token_hash))
}

fn refuse(status: StatusCode, why: &str) -> Response {
    (status, format!("agentkeys: {why}\n")).into_response()
}

impl Gate {
    fn show(&self, request: &Request) -> Response {
        let Some(show) = &self.show else {
            return refuse(StatusCode::NOT_FOUND, "the MCP endpoint is /mcp");
        };
        if request.method() != Method::POST {
            return refuse(StatusCode::METHOD_NOT_ALLOWED, "use POST");
        }
        if request.body().size_hint().exact() != Some(0) {
            return refuse(StatusCode::BAD_REQUEST, "no body is taken");
        }
        let mut shown = self.shown.lock().expect(POISONED);
        if shown.is_some_and(|t| t.elapsed() < SHOW_EVERY) {
            return refuse(StatusCode::TOO_MANY_REQUESTS, "asked just now");
        }
        *shown = Some(Instant::now());
        show();
        StatusCode::NO_CONTENT.into_response()
    }

    fn service(&self, role: String, token_hash: String) -> Arc<Service> {
        let mut services = self.services.lock().expect(POISONED);
        if let Some(service) = services.get(&role)
            && service.token_hash == token_hash
        {
            return service.clone();
        }
        // New role, or a new token: sessions of the old token end.
        let mut sessions = LocalSessionManager::default();
        sessions.session_config.keep_alive = Some(SESSION_IDLE);
        let sessions = Arc::new(sessions);
        let (broker, id, hash) = (self.broker.clone(), role.clone(), token_hash.clone());
        let mcp = StreamableHttpService::new(
            move || session(&broker, &id, &hash).map_err(std::io::Error::other),
            sessions.clone(),
            StreamableHttpServerConfig::default(),
        );
        let service = Arc::new(Service {
            token_hash,
            mcp,
            sessions,
            used: Mutex::default(),
        });
        if let Some(old) = services.insert(role, service.clone()) {
            end_soon(old);
        }
        service
    }
}

/// The server of one agent session. Each has its own executor, so "allow
/// for 15 minutes" covers the session that asked and no other.
fn session(broker: &Arc<Broker>, role: &str, token_hash: &str) -> Result<WardenServer> {
    let session = broker.new_session(role, token_hash);
    let audit = Arc::new(SessionAudit {
        log: Box::new(broker.open_audit()?),
        broker: broker.clone(),
        session: session.clone(),
    });
    let ask = AskPerson {
        broker: broker.clone(),
        session: session.clone(),
        windows: Windows::default(),
    };
    let keychain = SessionKeychain {
        store: broker.keychain(),
        broker: broker.clone(),
        session: session.clone(),
    };
    let executor = ActionExecutor::new(Arc::new(keychain), Arc::new(ask), None, audit.clone())
        .with_state_dir(broker.dir().to_path_buf());
    let presets = RolePresets {
        broker: broker.clone(),
        session: session.clone(),
    };
    let server = WardenServer::new(Arc::new(presets), Arc::new(executor))
        .with_client_label(session.client.clone());
    let mut tools = access_tool(broker.clone(), session.clone());
    tools.add_route(role_route(broker.clone(), session.clone(), audit));
    if let Some(tool) = server
        .served_tools()
        .into_iter()
        .find(|t| t.name == "proxy_http")
    {
        tools.add_route(proxy_route(tool, broker.clone(), session));
    }
    Ok(server.with_only_tools(&["list_presets"], tools))
}

/// The credential store as one session's executor sees it. A value is read
/// just before it is sent, after any wait for the person: the call must
/// still be allowed what it was allowed when it arrived.
struct SessionKeychain {
    store: Arc<dyn KeychainStore>,
    broker: Arc<Broker>,
    session: Arc<Session>,
}

impl SessionKeychain {
    fn check(&self) -> Result<()> {
        let unchanged = CALLER.try_with(|c| {
            let now = self.broker.ticket(&self.session, &c.preset);
            now.is_some() && now == c.ticket
        });
        if unchanged == Ok(true) {
            return Ok(());
        }
        Err(WardenError::Executor(
            "the user changed or stopped this access while the call waited; nothing was sent"
                .into(),
        ))
    }
}

impl KeychainStore for SessionKeychain {
    fn set(&self, name: &str, value: Secret) -> Result<()> {
        self.store.set(name, value)
    }

    fn get(&self, name: &str) -> Result<Option<Secret>> {
        if name.starts_with("secret/") {
            self.check()?;
        }
        self.store.get(name)
    }

    fn delete(&self, name: &str) -> Result<()> {
        self.store.delete(name)
    }

    fn list_names(&self) -> Result<Vec<String>> {
        self.store.list_names()
    }
}

/// The audit log as one session's executor sees it. It adds what only the
/// broker knows about a decision: a call that ran in an approval window of
/// ours, and where a person answered.
struct SessionAudit {
    log: Box<dyn AuditSink>,
    broker: Arc<Broker>,
    session: Arc<Session>,
}

impl AuditSink for SessionAudit {
    fn record_decision(&self, id: i64, decision: AuditDecision) -> Result<()> {
        let note = CALLER
            .try_with(|c| std::mem::take(&mut *c.note.lock().expect(POISONED)))
            .unwrap_or_else(|_| Note::default());
        if let Some(source) = note.answered {
            self.broker.answered(id, source);
        }
        match note.window {
            Some(Windowed::Reused(event)) if decision == AuditDecision::Approved => {
                return self.log.record_windowed(id, event);
            }
            // Before the record, so that a call behind this one finds it.
            Some(Windowed::Opens(windows, preset, window))
                if decision == AuditDecision::Approved =>
            {
                windows.lock().expect(POISONED).insert(preset, (window, id));
            }
            _ => {}
        }
        self.log.record_decision(id, decision)
    }

    fn record_pending(&self, preset: &str, action: &str, summary: &str) -> Result<i64> {
        // Who asked, with the roles it has at this moment.
        self.log
            .set_session(&self.broker.session_label(&self.session));
        self.log.record_pending(preset, action, summary)
    }

    fn record_outcome(&self, id: i64, outcome: AuditOutcome) -> Result<()> {
        self.log.record_outcome(id, outcome)
    }

    fn record_windowed(&self, id: i64, via_event_id: i64) -> Result<()> {
        self.log.record_windowed(id, via_event_id)
    }

    fn recent(&self, limit: usize) -> Result<Vec<AuditEvent>> {
        self.log.recent(limit)
    }

    fn since(&self, ts: DateTime<Utc>) -> Result<Vec<AuditEvent>> {
        self.log.since(ts)
    }

    fn query(&self, filter: &AuditFilter) -> Result<Vec<AuditEvent>> {
        self.log.query(filter)
    }

    fn set_session(&self, id: &str) {
        self.log.set_session(id);
    }

    fn set_client(&self, client: &str) {
        self.log.set_client(client);
    }
}

/// mcp-warden's `proxy_http`, after waiting for the vault and with what the
/// question needs to know about the call.
fn proxy_route(tool: Tool, broker: Arc<Broker>, session: Arc<Session>) -> ToolRoute<WardenServer> {
    ToolRoute::new_dyn(tool, move |ctx: ToolCallContext<'_, WardenServer>| {
        let (broker, session) = (broker.clone(), session.clone());
        Box::pin(async move { proxy(&broker, &session, ctx).await })
    })
}

async fn proxy(
    broker: &Broker,
    session: &Session,
    ctx: ToolCallContext<'_, WardenServer>,
) -> std::result::Result<CallToolResponse, McpError> {
    session.touch();
    let role = session.role.as_str();
    let server = ctx.service;
    let arguments = Value::Object(ctx.arguments.unwrap_or_default());
    let args: ProxyHttpArgs = serde_json::from_value(arguments).map_err(|e| {
        McpError::invalid_params(format!("failed to deserialize parameters: {e}"), None)
    })?;
    // A call the role could never make, or a paused agentkeys, is refused at
    // once: only a call that could run is worth asking for the password.
    // What the call is allowed now is what it may still be allowed later.
    let ticket = broker.ticket(session, &args.preset_name);
    let could_run = ticket.is_some();
    let mut waited = false;
    let refuse = |why: String| {
        let summary = mcp_warden::executor::summary::http(&args.method, None, &args.path);
        let err = WardenError::Executor(why.clone());
        server
            .executor
            .record_refused(&args.preset_name, "proxy_http", &summary, &err);
        McpError::invalid_request(why, None)
    };
    // Say why, or the agent takes it that the secret is gone.
    if !broker.serving() {
        return Err(refuse(not_serving(broker)));
    }
    if could_run {
        if broker.vault_state() == VaultState::New {
            return Err(refuse(
                "the user has not set a password in agentkeys yet".into(),
            ));
        }
        // `<secret>`, `<secret>.read` or `<secret>.write`.
        let secret = args.preset_name.split('.').next().unwrap_or_default();
        let entry = broker.book().secret(secret).cloned();
        match entry.map(|s| broker.has_value(&s)).transpose() {
            Ok(Some(true)) => {}
            Ok(_) => {
                return Err(refuse(format!(
                    "agentkeys has no value for the secret \"{secret}\"; the user must enter \
                     it again in agentkeys"
                )));
            }
            Err(e) => {
                return Err(refuse(format!(
                    "agentkeys could not read the credential store of this computer ({e}); \
                     nothing was sent"
                )));
            }
        }
        if broker.vault_state() == VaultState::Locked {
            waited = true;
            broker
                .wait_unlock(role, server.client_name(), secret)
                .await
                .map_err(|e| refuse(e.to_string()))?;
            if broker.ticket(session, &args.preset_name) != ticket {
                return Err(refuse(
                    "the user changed or stopped this access while the call waited; nothing \
                     was sent"
                        .into(),
                ));
            }
        }
    }
    let caller = Caller {
        peer: ctx.request_context.peer.clone(),
        data: shown_data(args.query.as_ref(), args.body.as_ref()),
        has_body: args.body.is_some(),
        waited,
        preset: args.preset_name.clone(),
        ticket,
        note: Arc::default(),
    };
    CALLER
        .scope(caller, server.proxy_http(Parameters(args)))
        .await
        .map(|mut answer| {
            // mcp-warden leaves out a body that is too large. Its words name
            // a preset setting the agent does not know.
            if let Some(notice) = &mut answer.0.notice
                && notice.contains("max_response_bytes")
            {
                *notice = format!(
                    "the answer is larger than {} KiB, so agentkeys left all of it out: \
                     this is not an empty answer. The request was sent and got the status \
                     shown here, so do not repeat a change. To read the data, ask for less \
                     at a time, for example a smaller page.",
                    MAX_ANSWER_BYTES / 1024
                );
            }
            answer
        })
        .into_call_tool_result()
}

/// Why agents get nothing right now.
fn not_serving(broker: &Broker) -> String {
    if broker.paused() {
        "the user has paused all agents in agentkeys; nothing was sent".into()
    } else {
        "the settings of agentkeys were changed outside the app and the user has not accepted \
         them; nothing was sent"
            .into()
    }
}

/// `request_access`: what an agent calls instead of asking for a key in
/// the chat.
fn access_tool(broker: Arc<Broker>, session: Arc<Session>) -> ToolRouter<WardenServer> {
    let text = |what: &str| json!({ "type": "string", "description": what });
    let one_of = |values: &[&str], what: &str| json!({ "type": "string", "enum": values, "description": what });
    let Value::Object(schema) = json!({
        "type": "object",
        "properties": {
            "service": text("The API you need, e.g. `Stripe (test mode)`."),
            "reason": text("What you need it for, in one sentence."),
            "url": text("The API's base URL, e.g. https://api.stripe.com."),
            "name": text(
                "A short name for the secret, e.g. `stripe-test`: lowercase letters, digits, \
                 - and _."
            ),
            "needs": one_of(
                &["read", "change"],
                "`read` (GET, the default) or `change` (also POST, PUT, PATCH, DELETE)."
            ),
            "auth": one_of(
                &["bearer", "header", "basic", "query"],
                "How the API expects the key: `Authorization: Bearer`, another header, HTTP \
                 Basic or in the address."
            ),
            "auth_name": text(
                "The header name, user name or parameter name that goes with `auth`."
            )
        },
        "required": ["service", "reason"],
        "additionalProperties": false
    }) else {
        unreachable!("json! of an object literal is an object")
    };
    let tool = Tool::new(
        "request_access",
        "Ask the user for access to an API that `list_presets` does not show, or for more \
         access than it shows. NEVER ask the user to paste a key, token or password into the \
         chat, and never look for one in files: call this instead. No argument takes a key: \
         never put one in any of them. The user adds the secret in the agentkeys app; you \
         never see it. Waits for the answer. On `waiting`, tell the user you are waiting and \
         call again with the same service to go on waiting, or call `list_presets` when they \
         say it is done.",
        Arc::new(schema),
    );
    let mut router = ToolRouter::new();
    router.add_route(ToolRoute::new_dyn(
        tool,
        move |ctx: ToolCallContext<'_, WardenServer>| {
            let (broker, session) = (broker.clone(), session.clone());
            Box::pin(async move {
                ask_access(&broker, &session, ctx.arguments)
                    .await
                    .map(Into::into)
            })
        },
    ));
    router
}

async fn ask_access(
    broker: &Broker,
    session: &Session,
    arguments: Option<JsonObject>,
) -> std::result::Result<CallToolResult, McpError> {
    session.touch();
    let args: AccessRequest = serde_json::from_value(Value::Object(arguments.unwrap_or_default()))
        .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
    if !broker.serving() {
        return Err(McpError::invalid_request(not_serving(broker), None));
    }
    let mut answered = broker
        .approvals
        .ask_access(
            &session.role,
            Some(session.id),
            session.client.get().map_or("", String::as_str),
            args,
        )
        .map_err(|e| McpError::invalid_request(e.to_string(), None))?;
    // Giving up, or a cancelled call, leaves the question open.
    let said = tokio::time::timeout(
        broker.approvals.access_wait(),
        answered.wait_for(Option::is_some),
    )
    .await
    .map(|seen| seen.ok().and_then(|said| *said));
    let (status, next) = match said {
        Ok(Some(Asked::Granted)) => (
            "granted",
            "The user added the secret and gave you access. Call list_presets to see it.",
        ),
        Ok(Some(Asked::Done)) => (
            "done",
            "The user says it is done. Call list_presets to see what you may do now.",
        ),
        Ok(Some(Asked::Denied)) => (
            "denied",
            "The user did not give this access. Do not try again; ask them how to go on.",
        ),
        Err(_) => (
            "waiting",
            "The user did not answer yet. Tell them you are waiting. Call request_access \
             again with the same service to go on waiting, or list_presets when they say it \
             is done.",
        ),
        // agentkeys took the question back.
        Ok(None) if !broker.serving() => {
            return Err(McpError::invalid_request(not_serving(broker), None));
        }
        Ok(None) => {
            return Err(McpError::invalid_request(
                "agentkeys dropped this request; ask the user before you try again",
                None,
            ));
        }
    };
    Ok(CallToolResult::structured(
        json!({ "status": status, "next": next }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleArgs {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

/// `request_role`: what an agent calls when its task needs another role of
/// its project. Only the person gives one, and never in the agent's terminal.
fn role_route(
    broker: Arc<Broker>,
    session: Arc<Session>,
    audit: Arc<SessionAudit>,
) -> ToolRoute<WardenServer> {
    let Value::Object(schema) = json!({
        "type": "object",
        "properties": {
            "role": {
                "type": "string",
                "description": "The role you need, e.g. `deployer`. Leave out to list the roles."
            },
            "reason": {
                "type": "string",
                "description": "What your task needs it for, in one sentence."
            }
        },
        "additionalProperties": false
    }) else {
        unreachable!("json! of an object literal is an object")
    };
    let tool = Tool::new(
        "request_role",
        format!(
            "You are `{}`. Call this when a task needs more access than `list_presets` shows: \
             it asks the user for another role of your project, for this session only, and \
             waits for the answer. Without `role` it lists the roles and what each may do, and \
             asks nobody. NEVER ask the user to paste a key, token or password into the chat.",
            session.role
        ),
        Arc::new(schema),
    );
    ToolRoute::new_dyn(tool, move |ctx: ToolCallContext<'_, WardenServer>| {
        let (broker, session, audit) = (broker.clone(), session.clone(), audit.clone());
        Box::pin(async move {
            ask_role(&broker, &session, &audit, ctx.arguments)
                .await
                .map(Into::into)
        })
    })
}

/// The other roles of the default role's project and what each may do.
fn offered(book: &Book, default: &Role) -> Vec<Value> {
    book.role
        .iter()
        .filter(|r| r.project == default.project && r.name != default.name)
        .map(|r| json!({ "role": r.id(), "secrets": book.reached(r) }))
        .collect()
}

/// The session's default role as it is now, unless agents get nothing.
fn default_role(broker: &Broker, session: &Session) -> std::result::Result<(Book, Role), McpError> {
    if !broker.serving() {
        return Err(McpError::invalid_request(not_serving(broker), None));
    }
    let book = broker.book();
    let role = book
        .role(&session.role)
        .filter(|r| r.token_sha256 == session.token_hash)
        .cloned()
        .ok_or_else(|| McpError::invalid_request("this role no longer exists", None))?;
    Ok((book, role))
}

/// The audit event of a role question until it is answered. Dropped before
/// that, it says that nobody decided.
struct Undecided<'a>(&'a SessionAudit, Option<i64>);

impl Drop for Undecided<'_> {
    fn drop(&mut self) {
        let Some(event) = self.1.take() else {
            return;
        };
        let message = NOT_DECIDED.to_string();
        if let Err(e) = self.0.record_outcome(event, AuditOutcome::Err { message }) {
            tracing::warn!("could not record that a call ended: {e}");
        }
    }
}

/// What `request_role` says when the session needs no more.
const HELD: &str = "You have this role already. Call list_presets to see what you may do.";

fn answered(status: &str, next: &str) -> CallToolResult {
    CallToolResult::structured(json!({ "status": status, "next": next }))
}

fn refused(e: impl std::fmt::Display) -> McpError {
    McpError::invalid_request(e.to_string(), None)
}

/// The session has the role `role`, by id `wanted`, without asking.
fn holds_role(
    broker: &Broker,
    session: &Session,
    default: &Role,
    role: &Role,
    wanted: &str,
) -> bool {
    wanted == session.role
        || default.also.contains(&role.name)
        || broker.extras(session).iter().any(|id| id == wanted)
}

/// The answer to a role that the project does not have: the ones it has.
fn no_such_role(book: &Book, default: &Role) -> McpError {
    let level = |l: Level| format!("{l:?}").to_lowercase();
    let list: Vec<String> = book
        .role
        .iter()
        .filter(|r| r.project == default.project && r.name != default.name)
        .map(|r| {
            let secrets: Vec<String> = book
                .reached(r)
                .iter()
                .map(|(n, g)| format!("{n}: read {}, write {}", level(g.read), level(g.write)))
                .collect();
            format!("{} ({})", r.name, secrets.join("; "))
        })
        .collect();
    McpError::invalid_params(
        format!(
            "your project \"{}\" has no such role. Its other roles: {}",
            default.project,
            if list.is_empty() {
                "none".to_string()
            } else {
                list.join(", ")
            }
        ),
        None,
    )
}

/// A role is only asked for while unlocked: wait for that.
async fn unlocked_for_role(
    broker: &Broker,
    session: &Session,
    cooling: &str,
) -> std::result::Result<(), McpError> {
    match broker.vault_state() {
        VaultState::New => Err(refused("the user has not set a password in agentkeys yet")),
        VaultState::Locked => {
            let client = session.client.get().map_or("", String::as_str);
            broker
                .wait_unlock(&session.role, client, cooling)
                .await
                .map_err(refused)
        }
        VaultState::Unlocked => Ok(()),
    }
}

/// Put the question to the person, keep what came of it in the audit log and
/// tell the agent.
async fn put_role_question(
    broker: &Broker,
    session: &Arc<Session>,
    audit: &SessionAudit,
    wanted: &str,
    reason: &str,
    cooling: &str,
) -> std::result::Result<CallToolResult, McpError> {
    // As it is after the wait.
    let epoch = broker.epoch();
    let (book, default) = default_role(broker, session)?;
    let Some(role) = book.role(wanted) else {
        return Err(refused("this role no longer exists"));
    };
    if holds_role(broker, session, &default, role, wanted) {
        return Ok(answered("granted", HELD));
    }
    let grants = book.reached(role);
    let event = audit
        .record_pending(wanted, "request_role", &format!("role {wanted}"))
        .map_err(refused)?;
    let holds = || {
        broker.vault_state() == VaultState::Unlocked && broker.serving() && broker.epoch() == epoch
    };
    // Ends the event if the agent gives up on the call.
    let mut undecided = Undecided(audit, Some(event));
    let said = broker
        .approvals
        .ask_role(session, wanted, reason, grants, holds)
        .await;
    undecided.1 = None;
    let (decision, source) = match &said {
        Ok(Some((true, source))) => (AuditDecision::Approved, *source),
        Ok(Some((false, source))) => (AuditDecision::Denied, *source),
        Ok(None) => (AuditDecision::Timeout, None),
        Err(_) => (AuditDecision::Failed, None),
    };
    if source == Some(Source::App) {
        broker.answered(event, Source::App);
    }
    audit.record_decision(event, decision).map_err(refused)?;
    said.map_err(refused)?;
    // No strike when agentkeys itself took the question back.
    if decision == AuditDecision::Timeout || (decision == AuditDecision::Denied && source.is_some())
    {
        broker.approvals.struck(&session.role, cooling);
    }
    match decision {
        AuditDecision::Approved => {
            broker.approvals.forgive(&session.role, Some(cooling));
            Ok(answered(
                "granted",
                "Call list_presets again: it shows what you may do now. Preset names can \
                 have changed.",
            ))
        }
        AuditDecision::Timeout => Ok(answered(
            "timeout",
            "The user did not answer. Tell them you are waiting and ask before you try again.",
        )),
        _ => Ok(answered(
            "denied",
            "The user did not give this role. Do not try again; ask them how to go on.",
        )),
    }
}

async fn ask_role(
    broker: &Broker,
    session: &Arc<Session>,
    audit: &SessionAudit,
    arguments: Option<JsonObject>,
) -> std::result::Result<CallToolResult, McpError> {
    session.touch();
    let args: RoleArgs = serde_json::from_value(Value::Object(arguments.unwrap_or_default()))
        .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
    let (book, default) = default_role(broker, session)?;
    let asked = args.role.as_deref().unwrap_or_default();
    if asked.is_empty() {
        return Ok(CallToolResult::structured(json!({
            "role": default.id(),
            "extra": broker.extras(session),
            "available": offered(&book, &default),
        })));
    }
    let wanted = if asked.contains('/') {
        asked.to_string()
    } else {
        role_id(&default.project, asked)
    };
    let Some(role) = book.role(&wanted).filter(|r| r.project == default.project) else {
        return Err(no_such_role(&book, &default));
    };
    if holds_role(broker, session, &default, role, &wanted) {
        return Ok(answered("granted", HELD));
    }
    let reason = args.reason.as_deref().unwrap_or_default();
    if reason.trim().is_empty() {
        return Err(McpError::invalid_params(
            "say in `reason` what the role is needed for",
            None,
        ));
    }
    // No secret's name has a ':'.
    let cooling = format!("role:{}", role.name);
    if let Some(seconds) = broker.approvals.cooling(&session.role, &cooling) {
        return Err(McpError::invalid_request(
            format!(
                "the user did not give this role a moment ago, so agentkeys does not ask again \
                 for {seconds} s; ask the user before you try again"
            ),
            None,
        ));
    }
    unlocked_for_role(broker, session, &cooling).await?;
    put_role_question(broker, session, audit, &wanted, reason, &cooling).await
}
