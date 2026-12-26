use crate::common::*;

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
    let ends: [&dyn Fn(); 4] = [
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
        // Another way of sending is another approval.
        &|| {
            let mut s = secret("github", None, &w.api.uri());
            s.form = true;
            s.headers = BTreeMap::from([("x-version".into(), "1".into())]);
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

/// A name, and a change to make while a question is open.
type Change<'a> = (&'a str, &'a dyn Fn());

#[tokio::test]
async fn a_change_denies_the_questions_it_concerns_and_the_calls_behind_them() {
    let w = world().await;
    let token = asker(&w);
    let agent = Agent::connect(&w, &token).await;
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
            let answer = tokio::time::timeout(Duration::from_secs(60), waiting)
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
    w.broker
        .approvals
        .advance_clock(Duration::from_millis(5100));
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
