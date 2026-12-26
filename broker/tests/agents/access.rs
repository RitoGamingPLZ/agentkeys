use crate::common::*;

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
    assert_eq!(
        names,
        [
            "list_presets",
            "proxy_http",
            "request_access",
            "request_role"
        ]
    );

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
    for _ in 0..PATIENCE {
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
async fn an_answer_over_the_limit_is_said_to_be_left_out() {
    let w = world().await;
    let token = builder(&w);
    Mock::given(path("/big"))
        .respond_with(ResponseTemplate::new(200).set_body_string("x".repeat(1024 * 1024 + 1)))
        .with_priority(1)
        .mount(&w.api)
        .await;
    let agent = Agent::connect(&w, &token).await;
    let args = json!({ "preset_name": "github.read", "method": "GET", "path": "/big" });
    let answer = agent.tool("proxy_http", args).await;
    assert_eq!(status(&answer), Some(200), "{answer}");
    let content = &answer["result"]["structuredContent"];
    assert!(content["body"].is_null());
    let notice = content["notice"].as_str().unwrap();
    assert!(
        notice.contains("larger than 1024 KiB") && notice.contains("not an empty answer"),
        "{notice}"
    );
}

#[tokio::test]
async fn sessions_of_a_new_token_or_a_deleted_role_end_at_once() {
    let w = world().await;
    let token = builder(&w);
    let agent = Agent::connect(&w, &token).await;
    let mut events = listen(&agent).await;
    let new = w.broker.new_role_token("shop/builder").unwrap();
    ended(&mut events).await;

    let agent = Agent::connect(&w, &new).await;
    let mut events = listen(&agent).await;
    w.broker.delete_role("shop/builder").unwrap();
    ended(&mut events).await;
}

/// The stream a session's server messages come on.
async fn listen(agent: &Agent) -> reqwest::Response {
    let stream = reqwest::Client::new()
        .get(&agent.url)
        .bearer_auth(&agent.token)
        .header("accept", "text/event-stream")
        .header("mcp-session-id", &agent.session)
        .header("mcp-protocol-version", "2025-06-18")
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status(), 200);
    stream
}

/// The server closes the stream without any further request.
async fn ended(stream: &mut reqwest::Response) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while let Ok(Some(_)) = stream.chunk().await {}
    })
    .await
    .expect("the session did not end");
}

/// A caller that sends its data a moment after its headers still reads why it
/// was refused, and not only that the connection was reset.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_arrives_also_when_the_data_comes_late() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let w = world().await;
    let host = w.url.strip_prefix("http://").unwrap();
    let host = host.strip_suffix("/mcp").unwrap();
    let mut caller = tokio::net::TcpStream::connect(host).await.unwrap();
    let head = format!("POST /mcp HTTP/1.1\r\nHost: {host}\r\nContent-Length: 2000\r\n\r\n");
    caller.write_all(head.as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    for _ in 0..2 {
        caller.write_all(&[b' '; 1000]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut answer = [0; 512];
    let n = caller.read(&mut answer).await.unwrap();
    let answer = String::from_utf8_lossy(&answer[..n]);
    assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
    assert!(answer.contains("unknown role token"), "{answer}");
}
