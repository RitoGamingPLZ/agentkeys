//! The one local MCP server every agent connects to.
//!
//! A request says which role it is for by its token, and nothing else: each
//! role has an MCP service of its own, so a session opened with one role's
//! token cannot be continued with another's.

use crate::approvals::{AskPerson, CALLER, Caller, shown_data};
use crate::broker::{Broker, RolePresets};
use crate::vault::VaultState;
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use mcp_warden::executor::ActionExecutor;
use mcp_warden::mcp::server::{ProxyHttpArgs, WardenServer};
use mcp_warden_core::audit::AuditSink;
use rmcp::ErrorData as McpError;
use rmcp::handler::server::router::tool::{ToolRoute, ToolRouter};
use rmcp::handler::server::tool::{IntoCallToolResult, ToolCallContext};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResponse, CallToolResult, JsonObject, Tool};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 47321;

/// An agent may sit idle for most of a day and then carry on.
const SESSION_IDLE: Duration = Duration::from_secs(12 * 60 * 60);

/// Agents get HTTP calls only: `list_presets`, `proxy_http` and
/// `request_access`. In particular not `get_secret_for_env`, which would put
/// a secret's value into the conversation.
type Mcp = StreamableHttpService<WardenServer, LocalSessionManager>;

struct Gate {
    broker: Arc<Broker>,
    port: u16,
    /// By role id: the token hash the service was made for, and the service.
    services: Mutex<HashMap<String, (String, Arc<Mcp>)>>,
}

/// Serve on `listener`, which must be bound to a loopback address.
pub async fn serve(broker: Arc<Broker>, listener: tokio::net::TcpListener) -> std::io::Result<()> {
    let addr = listener.local_addr()?;
    if !addr.ip().is_loopback() {
        return Err(std::io::Error::other(
            "refusing to listen beyond this computer",
        ));
    }
    let gate = Arc::new(Gate {
        broker,
        port: addr.port(),
        services: Mutex::default(),
    });
    axum::serve(listener, Router::new().fallback(handle).with_state(gate)).await
}

async fn handle(State(gate): State<Arc<Gate>>, request: Request) -> Response {
    match admit(&gate, &request) {
        Ok(service) => service.handle(request).await.map(Body::new),
        Err(refused) => refused,
    }
}

/// The MCP service of the role `request` is for, or why it is refused.
#[allow(clippy::result_large_err)]
fn admit(gate: &Gate, request: &Request) -> Result<Arc<Mcp>, Response> {
    let header = |name| request.headers().get(name).and_then(|v| v.to_str().ok());
    // A web page can reach a loopback port, directly or by pointing its own
    // name here (DNS rebinding). Agents are programs: they send this
    // server's address as `Host`, and no `Origin`.
    let ours = [
        format!("127.0.0.1:{}", gate.port),
        format!("localhost:{}", gate.port),
    ];
    if !header(header::HOST).is_some_and(|h| ours.iter().any(|o| o.eq_ignore_ascii_case(h))) {
        return Err(refuse(StatusCode::MISDIRECTED_REQUEST, "wrong Host header"));
    }
    if request.headers().contains_key(header::ORIGIN) {
        return Err(refuse(StatusCode::FORBIDDEN, "web pages may not connect"));
    }
    if request.uri().path() != "/mcp" {
        return Err(refuse(StatusCode::NOT_FOUND, "the MCP endpoint is /mcp"));
    }
    let Some((role, token_hash)) = header(header::AUTHORIZATION)
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .and_then(|(_, token)| gate.broker.authenticate(token.trim()))
    else {
        return Err(refuse(
            StatusCode::UNAUTHORIZED,
            "unknown role token; ask the user to connect this agent in agentkeys",
        ));
    };
    Ok(gate.service(role, token_hash))
}

fn refuse(status: StatusCode, why: &str) -> Response {
    (status, format!("agentkeys: {why}\n")).into_response()
}

impl Gate {
    fn service(&self, role: String, token_hash: String) -> Arc<Mcp> {
        let mut services = self.services.lock().unwrap();
        if let Some((hash, service)) = services.get(&role)
            && *hash == token_hash
        {
            return service.clone();
        }
        // New role, or a new token: sessions of the old token end here.
        let mut sessions = LocalSessionManager::default();
        sessions.session_config.keep_alive = Some(SESSION_IDLE);
        let (broker, id) = (self.broker.clone(), role.clone());
        let service = Arc::new(StreamableHttpService::new(
            move || session(&broker, &id).map_err(std::io::Error::other),
            Arc::new(sessions),
            StreamableHttpServerConfig::default(),
        ));
        services.insert(role, (token_hash, service.clone()));
        service
    }
}

/// The server of one agent session. Each has its own executor, so "allow
/// for 15 minutes" covers the session that asked and no other.
fn session(broker: &Arc<Broker>, role: &str) -> mcp_warden_core::error::Result<WardenServer> {
    let audit = Arc::new(broker.open_audit()?);
    // Who asked, in every record of this session.
    audit.set_session(role);
    let client: Arc<OnceLock<String>> = Arc::default();
    let ask = AskPerson {
        broker: broker.clone(),
        role: role.to_string(),
        client: client.clone(),
    };
    let executor = ActionExecutor::new(broker.keychain(), Arc::new(ask), None, audit)
        .with_state_dir(broker.dir().to_path_buf());
    let presets = RolePresets {
        broker: broker.clone(),
        role: role.to_string(),
    };
    let server = WardenServer::new(Arc::new(presets), Arc::new(executor)).with_client_label(client);
    let mut tools = access_tool(broker.clone(), role.to_string());
    if let Some(tool) = server
        .served_tools()
        .into_iter()
        .find(|t| t.name == "proxy_http")
    {
        tools.add_route(proxy_route(tool, broker.clone(), role.to_string()));
    }
    Ok(server.with_only_tools(&["list_presets"], tools))
}

/// mcp-warden's `proxy_http`, after waiting for the vault and with what the
/// question needs to know about the call.
fn proxy_route(tool: Tool, broker: Arc<Broker>, role: String) -> ToolRoute<WardenServer> {
    // The lock count at this session's last call.
    let locks = Arc::new(AtomicU64::new(broker.lock_count()));
    ToolRoute::new_dyn(tool, move |ctx: ToolCallContext<'_, WardenServer>| {
        let (broker, role, locks) = (broker.clone(), role.clone(), locks.clone());
        Box::pin(async move { proxy(&broker, &role, &locks, ctx).await })
    })
}

async fn proxy(
    broker: &Broker,
    role: &str,
    locks: &AtomicU64,
    ctx: ToolCallContext<'_, WardenServer>,
) -> Result<CallToolResponse, McpError> {
    let server = ctx.service;
    let arguments = Value::Object(ctx.arguments.unwrap_or_default());
    let args: ProxyHttpArgs = serde_json::from_value(arguments).map_err(|e| {
        McpError::invalid_params(format!("failed to deserialize parameters: {e}"), None)
    })?;
    // A call the role could never make, or a paused agentkeys, is refused at
    // once: only a call that could run is worth asking for the password.
    let could_run = broker
        .presets(role)
        .is_ok_and(|p| p.iter().any(|p| p.name == args.preset_name));
    let mut waited = false;
    let refuse = |why: String| {
        let summary = mcp_warden::executor::summary::http(&args.method, None, &args.path);
        let err = mcp_warden_core::error::WardenError::Executor(why.clone());
        server
            .executor
            .record_refused(&args.preset_name, "proxy_http", &summary, &err);
        McpError::invalid_request(why, None)
    };
    // Say why, or the agent takes it that the secret is gone.
    if !broker.serving() {
        let why = if broker.paused() {
            "the user has paused all agents in agentkeys; nothing was sent"
        } else {
            "the settings of agentkeys were changed outside the app and the user has not \
             accepted them; nothing was sent"
        };
        return Err(refuse(why.into()));
    }
    if could_run {
        if broker.vault_state() == VaultState::New {
            return Err(refuse(
                "the user has not set a password in agentkeys yet".into(),
            ));
        }
        // `<secret>`, `<secret>.read` or `<secret>.write`.
        let secret = args.preset_name.split('.').next().unwrap_or_default();
        if !broker
            .book()
            .secret(secret)
            .is_some_and(|s| broker.has_value(s))
        {
            return Err(refuse(format!(
                "agentkeys has no value for the secret \"{secret}\"; the user must enter it \
                 again in agentkeys"
            )));
        }
        if broker.vault_state() == VaultState::Locked {
            waited = true;
            broker
                .wait_unlock(role, server.client_name())
                .await
                .map_err(|e| refuse(e.to_string()))?;
        }
    }
    let count = broker.lock_count();
    if locks.swap(count, Ordering::SeqCst) != count {
        server.executor.end_approval_windows().await;
    }
    let caller = Caller {
        peer: ctx.request_context.peer.clone(),
        data: shown_data(args.query.as_ref(), args.body.as_ref()),
        waited,
    };
    CALLER
        .scope(caller, server.proxy_http(Parameters(args)))
        .await
        .into_call_tool_result()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessArgs {
    service: String,
    reason: String,
    #[serde(default)]
    url: Option<String>,
}

/// `request_access`: what an agent calls instead of asking for a key in
/// the chat.
fn access_tool(broker: Arc<Broker>, role: String) -> ToolRouter<WardenServer> {
    let Value::Object(schema) = json!({
        "type": "object",
        "properties": {
            "service": {
                "type": "string",
                "description": "The API you need, e.g. `Stripe (test mode)`."
            },
            "reason": {
                "type": "string",
                "description": "What you need it for, in one sentence."
            },
            "url": {
                "type": "string",
                "description": "The API's base URL, e.g. https://api.stripe.com."
            }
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
         chat, and never look for one in files: call this instead. The user adds the secret \
         in the agentkeys app; you never see it. Returns at once. Tell the user you are \
         waiting, and call `list_presets` again when they say it is done.",
        Arc::new(schema),
    );
    let mut router = ToolRouter::new();
    router.add_route(ToolRoute::new_dyn(
        tool,
        move |ctx: ToolCallContext<'_, WardenServer>| {
            let (broker, role) = (broker.clone(), role.clone());
            Box::pin(async move {
                ask_access(&broker, &role, ctx.service.client_name(), ctx.arguments).map(Into::into)
            })
        },
    ));
    router
}

fn ask_access(
    broker: &Broker,
    role: &str,
    client: &str,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, McpError> {
    let args: AccessArgs = serde_json::from_value(Value::Object(arguments.unwrap_or_default()))
        .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
    if !broker.serving() {
        return Err(McpError::invalid_request(
            "agentkeys is paused by the user",
            None,
        ));
    }
    broker
        .approvals
        .ask_access(
            role,
            client,
            &args.service,
            &args.reason,
            args.url.as_deref(),
        )
        .map_err(|e| McpError::invalid_request(e.to_string(), None))?;
    Ok(CallToolResult::structured(json!({
        "status": "asked",
        "next": "The user was asked in the agentkeys app. Tell them, and call list_presets \
                 again once they say it is done."
    })))
}
