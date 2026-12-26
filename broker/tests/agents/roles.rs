//! A session asks for another role of its project, and the person gives it.

use crate::common::*;
use tokio::task::JoinHandle;

const DEPLOYER: &str = "shop/deployer";

/// `shop/reader` reads, `shop/deployer` changes too and has the payments.
/// `blog/writer` is of another project. Returns the reader's token.
fn roles(w: &World) -> String {
    let add = |project: &str, name: &str, on: &[(&str, Level, Level)]| {
        w.broker.add_role(project, name, grants(on)).unwrap()
    };
    add(
        "shop",
        "deployer",
        &[
            ("github", Level::Off, Level::Allow),
            ("shop-pay", Level::Allow, Level::Off),
        ],
    );
    add("blog", "writer", &[("github", Level::Allow, Level::Allow)]);
    add("shop", "reader", &[("github", Level::Allow, Level::Off)])
}

fn ask(agent: &Agent, role: &str) -> JoinHandle<Value> {
    let agent = agent.clone();
    let args = json!({ "role": role, "reason": "to deploy" });
    tokio::spawn(async move { agent.tool("request_role", args).await })
}

fn said(answer: &Value) -> &str {
    answer["result"]["structuredContent"]["status"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"))
}

async fn give(w: &World, agent: &Agent, how: Answer) -> Value {
    let asking = ask(agent, "deployer");
    let (id, _) = question(w).await;
    assert!(w.broker.answer(id, how).unwrap());
    asking.await.unwrap()
}

fn read_only() -> Vec<(String, String)> {
    vec![("github.read".into(), "auto".into())]
}

fn with_deployer() -> Vec<(String, String)> {
    vec![
        ("github".into(), "auto".into()),
        ("shop-pay.read".into(), "auto".into()),
    ]
}

fn extras(w: &World) -> Vec<Vec<String>> {
    w.broker.sessions().into_iter().map(|s| s.extra).collect()
}

async fn end(w: &World, agent: &Agent) {
    let r = agent
        .http
        .delete(&w.url)
        .bearer_auth(&agent.token)
        .header("mcp-session-id", &agent.session)
        .header("mcp-protocol-version", "2025-06-18")
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
}

#[tokio::test]
async fn a_session_has_its_default_role_until_it_is_given_more() {
    let w = world().await;
    let token = roles(&w);
    let agent = Agent::connect(&w, &token).await;
    let other = Agent::connect(&w, &token).await;
    assert_eq!(agent.presets().await, read_only());

    let tools = agent.rpc("tools/list", json!({})).await;
    assert!(tools.to_string().contains("You are `shop/reader`"));
    let list = agent.tool("request_role", json!({})).await;
    let list = &list["result"]["structuredContent"];
    assert_eq!(list["role"], "shop/reader");
    assert_eq!(list["extra"], json!([]));
    assert_eq!(
        list["available"],
        json!([{ "role": DEPLOYER, "secrets": {
            "github": { "read": "off", "write": "allow" },
            "shop-pay": { "read": "allow", "write": "off" } } }])
    );
    assert_eq!(said(&ask(&agent, "reader").await.unwrap()), "granted");
    for role in ["blog/writer", "writer", "shop/nobody"] {
        let answer = ask(&agent, role).await.unwrap();
        let why = answer["error"]["message"].as_str().unwrap();
        assert!(
            why.contains("deployer (github: read off, write allow; shop-pay: read allow"),
            "{why}"
        );
    }
    assert!(w.broker.approvals.list().is_empty());

    let asking = ask(&agent, DEPLOYER);
    let (id, kind) = question(&w).await;
    let PendingKind::Role {
        wanted,
        reason,
        grants: shown,
        ..
    } = kind
    else {
        panic!("{kind:?}");
    };
    assert_eq!((wanted.as_str(), reason.as_str()), (DEPLOYER, "to deploy"));
    assert_eq!(shown, w.broker.book().role(DEPLOYER).unwrap().grants);
    let session = w.broker.approvals.list()[0].session.unwrap();
    assert_ne!(w.broker.approvals.popups().len(), 0);
    // Only the broker gives a role, and never "for a while".
    assert!(!w.broker.approvals.answer(id, Answer::Once));
    assert!(w.broker.answer(id, Answer::Window).is_err());
    assert!(w.broker.answer(id, Answer::Once).unwrap());
    assert_eq!(said(&asking.await.unwrap()), "granted");

    assert_eq!(agent.presets().await, with_deployer());
    assert_eq!(status(&agent.http("github", "POST").await), Some(200));
    assert_eq!(other.presets().await, read_only());
    assert!(other.http("github", "POST").await["error"].is_object());
    let sessions = w.broker.sessions();
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].id, session);
    assert_eq!(sessions[0].client, "claude-code 9.9");
    assert_eq!(sessions[0].extra, [DEPLOYER]);
    assert_eq!(sessions[1].extra.len(), 0);
    // Held by now: nobody is asked again.
    assert_eq!(said(&ask(&agent, "deployer").await.unwrap()), "granted");
    assert!(w.broker.approvals.list().is_empty());

    let log: Vec<_> = w.broker.recent_activity(20).unwrap();
    let asked = log
        .iter()
        .find(|e| e.event.action == "request_role")
        .unwrap();
    assert_eq!(asked.event.preset, DEPLOYER);
    assert_eq!(asked.event.decision, Some(AuditDecision::Approved));
    assert_eq!(asked.answered_in, Some(Source::App));
    assert!(!format!("{log:?}").contains("to deploy"));
    let call = log
        .iter()
        .find(|e| e.event.preset == "github" && e.event.decision == Some(AuditDecision::Auto))
        .unwrap();
    assert_eq!(call.event.session.as_deref(), Some("shop/reader+deployer"));

    // The person can take it back.
    w.broker.set_session_roles(session, vec![]).unwrap();
    assert_eq!(agent.presets().await, read_only());
    for wrong in ["blog/writer", "shop/reader", "shop/nobody"] {
        assert!(
            w.broker
                .set_session_roles(session, vec![wrong.into()])
                .is_err(),
            "{wrong}"
        );
    }
    w.broker
        .set_session_roles(session, vec![DEPLOYER.into()])
        .unwrap();
    assert_eq!(agent.presets().await, with_deployer());
    w.broker.delete_role(DEPLOYER).unwrap();
    assert_eq!(extras(&w), [Vec::<String>::new(), vec![]]);
    assert_eq!(agent.presets().await, read_only());
}

#[tokio::test]
async fn a_denied_or_cancelled_request_gives_nothing() {
    let w = world().await;
    let token = roles(&w);
    let agent = Agent::connect(&w, &token).await;
    assert_eq!(said(&give(&w, &agent, Answer::Deny).await), "denied");
    let again = ask(&agent, "deployer").await.unwrap();
    assert!(again.to_string().contains("ask the user before"), "{again}");
    assert!(w.broker.approvals.list().is_empty());
    w.broker
        .approvals
        .advance_clock(Duration::from_millis(5100));

    let asking = ask(&agent, "deployer");
    let (id, _) = question(&w).await;
    // Once on the screen, however often this session asks.
    let body = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
        "name": "request_role", "arguments": { "role": "deployer", "reason": "again" } } });
    let twice = Stream::new(agent.post(body).await).next().await;
    assert!(twice.to_string().contains("already asks"), "{twice}");
    assert_eq!(w.broker.approvals.list().len(), 1);
    agent
        .post(
            json!({ "jsonrpc": "2.0", "method": "notifications/cancelled",
                      "params": { "requestId": 1 } }),
        )
        .await;
    until("withdrawn", || w.broker.approvals.list().is_empty()).await;
    let ended = || {
        let events = w.broker.recent_activity(9).unwrap();
        let mut events = events.iter().map(|a| &a.event);
        events.any(|e| e.decision.is_none() && e.outcome.is_some())
    };
    until("noted as ended", ended).await;
    assert!(!w.broker.answer(id, Answer::Once).unwrap());
    assert!(!w.broker.answer(id, Answer::Always).unwrap());
    asking.abort();
    assert_eq!(agent.presets().await, read_only());
    assert_eq!(w.broker.book().role("shop/reader").unwrap().also.len(), 0);

    let mut waiting = Vec::new();
    for _ in 0..3 {
        let agent = Agent::connect(&w, &token).await;
        waiting.push(ask(&agent, "deployer"));
    }
    until("three questions", || w.broker.approvals.list().len() == 3).await;
    let fourth = Agent::connect(&w, &token).await;
    let answer = ask(&fourth, "deployer").await.unwrap();
    assert!(
        answer.to_string().contains("too many questions"),
        "{answer}"
    );
}

#[tokio::test]
async fn lock_and_pause_take_the_extra_roles_back() {
    let w = world().await;
    let token = roles(&w);
    let agent = Agent::connect(&w, &token).await;
    let unlock = || w.broker.unlock(&password(PASSWORD)).unwrap();
    // The unlock is over, and nothing has locked yet.
    let run_out = || {
        w.broker
            .unlock_for(&password(PASSWORD), Duration::ZERO)
            .unwrap();
    };
    let ends: [(&str, &dyn Fn()); 4] = [
        ("lock", &|| {
            w.broker.lock();
            unlock();
        }),
        ("expiry", &|| {
            run_out();
            assert_eq!(w.broker.vault_state(), VaultState::Locked);
            unlock();
        }),
        ("unlock after expiry", &|| {
            run_out();
            unlock();
        }),
        ("pause", &|| {
            w.broker.set_paused(true).unwrap();
            w.broker.set_paused(false).unwrap();
        }),
    ];
    for (what, end) in ends {
        assert_eq!(said(&give(&w, &agent, Answer::Once).await), "granted");
        assert_eq!(w.broker.held(), (1, 1), "{what}");
        end();
        assert_eq!(w.broker.held(), (1, 0), "{what}");
        assert_eq!(agent.presets().await, read_only(), "{what}");
    }

    // A question that is open at a lock or pause is over.
    for lock in [true, false] {
        let asking = ask(&agent, "deployer");
        let (id, _) = question(&w).await;
        if lock {
            w.broker.lock();
            unlock();
        } else {
            w.broker.set_paused(true).unwrap();
            w.broker.set_paused(false).unwrap();
        }
        assert_eq!(said(&asking.await.unwrap()), "denied");
        assert!(!w.broker.answer(id, Answer::Once).unwrap());
        assert_eq!(w.broker.held(), (1, 0));
    }
}

#[tokio::test]
async fn an_extra_role_ends_with_its_session() {
    let w = world().await;
    let token = roles(&w);
    let agent = Agent::connect(&w, &token).await;
    give(&w, &agent, Answer::Once).await;
    assert_eq!(w.broker.held(), (1, 1));
    let mut changed = w.broker.approvals.subscribe();
    end(&w, &agent).await;
    until("the session is dropped", || w.broker.held() == (0, 0)).await;
    assert_eq!(w.broker.sessions().len(), 0);
    changed.changed().await.unwrap();

    // Also one that ends while it asks.
    let agent = Agent::connect(&w, &token).await;
    let asking = ask(&agent, "deployer");
    question(&w).await;
    end(&w, &agent).await;
    until("the question goes too", || {
        w.broker.approvals.list().is_empty() && w.broker.held() == (0, 0)
    })
    .await;
    asking.abort();

    let agent = Agent::connect(&w, &token).await;
    give(&w, &agent, Answer::Once).await;
    let new = w.broker.new_role_token("shop/reader").unwrap();
    assert_eq!(w.broker.sessions().len(), 0);
    until("the old token's session is dropped", || {
        w.broker.held() == (0, 0)
    })
    .await;
    let agent = Agent::connect(&w, &new).await;
    assert_eq!(agent.presets().await, read_only());
}

#[tokio::test]
async fn always_is_saved_and_every_session_of_the_role_has_it() {
    let mut w = world().await;
    let token = roles(&w);
    let agent = Agent::connect(&w, &token).await;
    let other = Agent::connect(&w, &token).await;
    assert_eq!(said(&give(&w, &agent, Answer::Always).await), "granted");
    assert_eq!(
        w.broker.book().role("shop/reader").unwrap().also,
        ["deployer"]
    );
    assert_eq!(w.broker.held(), (2, 0));
    for agent in [&agent, &other] {
        assert_eq!(agent.presets().await, with_deployer());
    }

    restart(&mut w).await;
    w.broker.unlock(&password(PASSWORD)).unwrap();
    assert!(!w.broker.changed_outside());
    let agent = Agent::connect(&w, &token).await;
    assert_eq!(agent.presets().await, with_deployer());
    assert_eq!(said(&ask(&agent, "deployer").await.unwrap()), "granted");

    for wrong in ["reader", "writer", "blog/writer"] {
        let also = vec![wrong.to_string()];
        assert!(
            w.broker.set_role_also("shop/reader", also).is_err(),
            "{wrong}"
        );
    }
    let twice = vec!["deployer".to_string(); 2];
    assert!(w.broker.set_role_also("shop/reader", twice).is_err());
    w.broker.set_role_also("shop/reader", vec![]).unwrap();
    assert_eq!(agent.presets().await, read_only());
    w.broker
        .set_role_also("shop/reader", vec!["deployer".into()])
        .unwrap();
    w.broker.delete_role(DEPLOYER).unwrap();
    assert_eq!(w.broker.book().role("shop/reader").unwrap().also.len(), 0);
    let file = std::fs::read_to_string(w.dir.path().join("agentkeys.toml")).unwrap();
    assert!(!file.contains("also"), "{file}");

    w.broker.lock();
    assert!(w.broker.set_role_also("shop/reader", vec![]).is_err());
    assert!(w.broker.set_session_roles(1, vec![]).is_err());
}

#[tokio::test]
async fn taking_a_role_back_denies_the_call_that_needs_it() {
    let w = world().await;
    let token = roles(&w);
    w.broker
        .set_grants(DEPLOYER, grants(&[("github", Level::Off, Level::Ask)]))
        .unwrap();
    let agent = Agent::connect(&w, &token).await;
    give(&w, &agent, Answer::Once).await;
    let session = w.broker.sessions()[0].id;
    let change = call(&agent, "POST");
    let (id, _) = question(&w).await;
    assert!(w.broker.answer(id, Answer::Always).is_err());
    w.broker.set_session_roles(session, vec![]).unwrap();
    assert!(w.broker.approvals.list().is_empty());
    assert!(change.await.unwrap()["error"].is_object());
    assert_eq!(sent(&w).await, 0);

    // A window given under the role does not outlast taking it back.
    w.broker
        .set_session_roles(session, vec![DEPLOYER.into()])
        .unwrap();
    let change = call(&agent, "POST");
    let (id, _) = next_question(&w, id).await;
    w.broker.answer(id, Answer::Window).unwrap();
    assert_eq!(status(&change.await.unwrap()), Some(200));
    w.broker.set_session_roles(session, vec![]).unwrap();
    w.broker
        .set_session_roles(session, vec![DEPLOYER.into()])
        .unwrap();
    let change = call(&agent, "POST");
    let (id, _) = next_question(&w, id).await;
    w.broker.answer(id, Answer::Deny).unwrap();
    assert!(change.await.unwrap()["error"].is_object());

    // A role whose grants change is no longer what the question shows.
    w.broker.set_session_roles(session, vec![]).unwrap();
    let asking = ask(&agent, "deployer");
    question(&w).await;
    w.broker
        .set_grants(DEPLOYER, grants(&[("github", Level::Allow, Level::Allow)]))
        .unwrap();
    assert_eq!(said(&asking.await.unwrap()), "denied");
    assert_eq!(w.broker.held(), (1, 0));
}

#[tokio::test]
async fn a_secret_that_always_asks_still_does() {
    let w = world().await;
    let token = roles(&w);
    let mut careful = secret("shop-pay", Some("shop"), &w.api.uri());
    careful.always_ask = true;
    w.broker
        .save_secret(careful, Some(password(KEY)), false)
        .unwrap();
    let agent = Agent::connect(&w, &token).await;
    give(&w, &agent, Answer::Once).await;
    let waiting = tokio::spawn({
        let agent = agent.clone();
        async move { agent.http("shop-pay.read", "GET").await }
    });
    let (id, kind) = question(&w).await;
    assert_eq!(offered(&kind), (None, None));
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(status(&waiting.await.unwrap()), Some(200));
}

#[tokio::test]
async fn a_role_is_never_asked_in_the_terminal() {
    let w = world().await;
    let token = roles(&w);
    w.broker
        .set_grants(DEPLOYER, grants(&[("github", Level::Off, Level::Ask)]))
        .unwrap();
    w.broker.set_role_terminal(DEPLOYER, false).unwrap();
    let agent = terminal_agent(&w, &token).await;
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "request_role", "arguments": { "role": "deployer", "reason": "to deploy" } } });
    let mut stream = Stream::new(agent.post(body).await);
    let (id, _) = question(&w).await;
    assert_ne!(w.broker.approvals.popups().len(), 0);
    w.broker.answer(id, Answer::Once).unwrap();
    // The first thing the agent hears is the result.
    let first = stream.next().await;
    assert_eq!(said(&first), "granted", "{first}");

    // And with that role, which keeps the terminal off, neither are calls.
    let change = call(&agent, "POST");
    let (id, kind) = question(&w).await;
    assert!(!in_terminal(&kind), "{kind:?}");
    w.broker.answer(id, Answer::Deny).unwrap();
    assert!(change.await.unwrap()["error"].is_object());
}

#[tokio::test]
async fn a_locked_vault_is_unlocked_before_the_role_is_asked() {
    let w = world().await;
    let token = roles(&w);
    let agent = Agent::connect(&w, &token).await;
    w.broker.lock();
    assert_eq!(w.broker.sessions().len(), 0);
    let asking = ask(&agent, "deployer");
    let (id, kind) = question(&w).await;
    assert!(matches!(kind, PendingKind::Unlock { .. }), "{kind:?}");
    assert_eq!(w.broker.approvals.list()[0].session, None);
    w.broker.unlock(&password(PASSWORD)).unwrap();
    let (id, _) = next_question(&w, id).await;
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(said(&asking.await.unwrap()), "granted");
}

/// A role given while agentkeys locks is gone after the lock.
#[tokio::test(flavor = "multi_thread")]
async fn a_lock_wins_over_an_approval() {
    let w = world().await;
    let token = roles(&w);
    let agent = Agent::connect(&w, &token).await;
    let session = w.broker.sessions()[0].id;
    for round in 0..300 {
        w.broker.unlock(&password(PASSWORD)).unwrap();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            s.spawn(|| {
                start.wait();
                let _ = w.broker.set_session_roles(session, vec![DEPLOYER.into()]);
            });
            start.wait();
            w.broker.lock();
        });
        assert_eq!(w.broker.held(), (1, 0), "round {round}");
    }
    for round in 0..30 {
        w.broker.unlock(&password(PASSWORD)).unwrap();
        let asking = ask(&agent, "deployer");
        let (id, _) = question(&w).await;
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            s.spawn(|| {
                start.wait();
                let _ = w.broker.answer(id, Answer::Once);
            });
            start.wait();
            w.broker.lock();
        });
        asking.await.unwrap();
        assert_eq!(w.broker.held(), (1, 0), "round {round}");
    }
}

#[tokio::test]
async fn a_role_that_is_always_there_can_keep_the_terminal_off() {
    let w = world().await;
    let token = roles(&w);
    let asks = grants(&[("github", Level::Ask, Level::Off)]);
    w.broker.set_grants("shop/reader", asks).unwrap();
    w.broker.set_role_terminal(DEPLOYER, false).unwrap();
    let agent = terminal_agent(&w, &token).await;
    for (also, terminal) in [(vec![], true), (vec!["deployer".to_string()], false)] {
        w.broker.set_role_also("shop/reader", also).unwrap();
        let args = json!({ "preset_name": "github.read", "method": "GET", "path": "/user" });
        let mut stream = start_call(&agent, args).await;
        let (id, kind) = question(&w).await;
        assert_eq!(in_terminal(&kind), terminal, "{kind:?}");
        w.broker.answer(id, Answer::Once).unwrap();
        // Past the terminal's own question, to the result.
        while stream.next().await["id"] != 1 {}
    }
}

/// The 2026-07-28 protocol has no sessions: each request would be a new one,
/// and what the person gave "for this session" would be lost. Refused, an
/// agent opens a session with `initialize` as before.
#[tokio::test]
async fn a_protocol_without_sessions_is_refused() {
    let w = world().await;
    let token = roles(&w);
    let version = "2026-07-28";
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": version,
        "io.modelcontextprotocol/clientInfo": { "name": "new-agent", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    for method in ["server/discover", "tools/list"] {
        let r = reqwest::Client::new()
            .post(&w.url)
            .bearer_auth(&token)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", version)
            .header("mcp-method", method)
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method,
                           "params": { "_meta": meta } }))
            .send()
            .await
            .unwrap();
        let text = r.text().await.unwrap();
        assert!(
            text.contains("error") && text.contains("2025-11-25"),
            "{method}: {text}"
        );
    }
    assert_eq!(w.broker.sessions().len(), 0);
}
