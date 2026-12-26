use crate::common::*;

/// Longer than the second under which an answer is nobody's.
const PERSON: Duration = Duration::from_millis(1100);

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
    w.broker.approvals.advance_clock(PERSON);
    reply(&agent, &asked, "accept").await;
    assert_eq!(status(&stream.next().await), Some(200));
    assert!(w.broker.approvals.list().is_empty());
    let log = w.broker.recent_activity(1).unwrap();
    assert_eq!(log[0].answered_in, Some(Source::Terminal));

    let mut stream = start_call(&agent, post_args()).await;
    let asked = stream.next().await;
    w.broker.approvals.advance_clock(PERSON);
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
