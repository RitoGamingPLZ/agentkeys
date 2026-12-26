//! An agent asks for a secret it does not have, the person adds it in one
//! save, and the waiting call goes on.

use crate::common::*;
use agentkeys_broker::Auth;
use tokio::task::JoinHandle;

const ON: Grant = Grant {
    read: Level::Allow,
    write: Level::Off,
};

fn stripe() -> Value {
    json!({ "service": "Stripe", "reason": "to create a test charge" })
}

fn ask(agent: &Agent, args: Value) -> JoinHandle<Value> {
    let agent = agent.clone();
    tokio::spawn(async move { agent.tool("request_access", args).await })
}

fn said(answer: &Value) -> &str {
    answer["result"]["structuredContent"]["status"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"))
}

fn why(answer: &Value) -> &str {
    answer["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"))
}

/// `shop/builder` with nothing, and a session of it.
async fn empty(w: &World) -> Agent {
    let token = w
        .broker
        .add_role("shop", "builder", BTreeMap::new())
        .unwrap();
    Agent::connect(w, &token).await
}

fn add(w: &World, id: u64, entry: SecretEntry, grant: Grant) -> Result<()> {
    w.broker
        .add_requested_secret(id, entry, password(KEY), grant)
}

fn open_ids(w: &World) -> Vec<u64> {
    w.broker.approvals.list().iter().map(|p| p.id).collect()
}

#[tokio::test]
async fn one_save_adds_the_secret_and_the_waiting_calls_go_on() {
    let w = world().await;
    let agent = empty(&w).await;
    let first = ask(&agent, stripe());
    let (id, _) = question(&w).await;
    assert_ne!(w.broker.approvals.popups().len(), 0);

    add(&w, id, secret("stripe", Some("shop"), &w.api.uri()), ON).unwrap();
    assert_eq!(said(&first.await.unwrap()), "granted");
    assert!(w.broker.approvals.list().is_empty());
    assert_eq!(
        w.broker.book().role("shop/builder").unwrap().grants["stripe"],
        ON
    );
    assert_eq!(
        agent.presets().await,
        [("stripe.read".into(), "auto".into())]
    );
    assert_eq!(status(&agent.http("stripe.read", "GET").await), Some(200));
}

#[tokio::test]
async fn a_second_call_joins_the_one_question() {
    let w = world().await;
    let token = w
        .broker
        .add_role("shop", "builder", BTreeMap::new())
        .unwrap();
    let (one, two) = (
        Agent::connect(&w, &token).await,
        Agent::connect(&w, &token).await,
    );
    let first = ask(&one, stripe());
    let (id, _) = question(&w).await;
    let second = ask(&two, json!({ "service": "stripe", "reason": "again" }));
    until("both wait", || w.broker.approvals.access_waiters(id) == 2).await;
    assert_eq!(open_ids(&w), [id]);
    add(&w, id, secret("stripe", None, &w.api.uri()), ON).unwrap();
    assert_eq!(said(&first.await.unwrap()), "granted");
    assert_eq!(said(&second.await.unwrap()), "granted");
}

#[tokio::test]
async fn a_save_that_fails_changes_nothing_and_keeps_the_question() {
    let w = world().await;
    let agent = empty(&w).await;
    let waiting = ask(&agent, stripe());
    let (id, _) = question(&w).await;
    let before = w.broker.book();
    let stored = w.kc.list_names().unwrap();
    let url = w.api.uri();
    let fails = |entry: SecretEntry, grant: Grant, words: &str| {
        let err = add(&w, id, entry, grant).unwrap_err().to_string();
        assert!(err.contains(words), "{words}: {err}");
    };
    fails(secret("stripe", Some("blog"), &url), ON, "another project");
    fails(secret("Stripe", None, &url), ON, "secret name");
    fails(secret("github", None, &url), ON, "already a secret");
    fails(secret("stripe", None, "http://example.com"), ON, "https");
    fails(
        secret("stripe", None, &url),
        Grant::default(),
        "choose what",
    );
    let empty = w
        .broker
        .add_requested_secret(id, secret("stripe", None, &url), password("  "), ON);
    assert!(empty.unwrap_err().to_string().contains("empty"));
    let gone = add(&w, id + 1, secret("stripe", None, &url), ON);
    assert!(gone.unwrap_err().to_string().contains("no longer open"));

    let after = w.broker.book();
    assert_eq!(after.secret, before.secret);
    assert_eq!(after.role, before.role);
    assert_eq!(w.kc.list_names().unwrap(), stored);
    assert_eq!(open_ids(&w), [id]);
    assert!(!waiting.is_finished());

    // Answered "done": the call hears that, and the question is closed.
    assert!(w.broker.answer(id, Answer::Once).unwrap());
    assert_eq!(said(&waiting.await.unwrap()), "done");
    let late = add(&w, id, secret("stripe", None, &url), ON);
    assert!(late.unwrap_err().to_string().contains("no longer open"));
}

#[tokio::test]
async fn a_call_that_stops_waiting_keeps_the_question() {
    let w = world().await;
    let agent = empty(&w).await;
    w.broker
        .approvals
        .set_access_wait(Duration::from_millis(20));
    let answer = agent.tool("request_access", stripe()).await;
    assert_eq!(said(&answer), "waiting");
    assert_eq!(open_ids(&w).len(), 1);
    let (id, _) = question(&w).await;

    w.broker.approvals.set_access_wait(Duration::from_secs(120));
    let cancelled = ask(&agent, stripe());
    until("the call waits", || {
        w.broker.approvals.access_waiters(id) == 1
    })
    .await;
    agent
        .post(
            json!({ "jsonrpc": "2.0", "method": "notifications/cancelled",
                      "params": { "requestId": 1 } }),
        )
        .await;
    until("nobody waits", || {
        w.broker.approvals.access_waiters(id) == 0
    })
    .await;
    assert_eq!(open_ids(&w), [id]);
    cancelled.abort();
}

#[tokio::test]
async fn a_denial_holds_for_a_while() {
    let w = world().await;
    let agent = empty(&w).await;
    let asking = ask(&agent, stripe());
    let (id, _) = question(&w).await;
    assert!(w.broker.answer(id, Answer::Deny).unwrap());
    assert_eq!(said(&asking.await.unwrap()), "denied");

    let again = agent
        .tool(
            "request_access",
            json!({ "service": "STRIPE", "reason": "r" }),
        )
        .await;
    assert!(
        why(&again).contains("does not ask again for 5 s"),
        "{again}"
    );
    assert!(w.broker.approvals.list().is_empty());
    let other = ask(&agent, json!({ "service": "Neon", "reason": "r" }));
    let (id, _) = question(&w).await;
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(said(&other.await.unwrap()), "done");

    w.broker.approvals.advance_clock(Duration::from_secs(5));
    let asking = ask(&agent, stripe());
    let (id, _) = question(&w).await;
    w.broker.answer(id, Answer::Deny).unwrap();
    assert_eq!(said(&asking.await.unwrap()), "denied");
}

#[tokio::test]
async fn it_is_asked_while_locked_and_saved_only_unlocked() {
    let w = world().await;
    let agent = empty(&w).await;
    w.broker.lock();
    let asking = ask(&agent, stripe());
    let (id, _) = question(&w).await;
    let url = w.api.uri();
    let err = add(&w, id, secret("stripe", None, &url), ON).unwrap_err();
    assert!(err.to_string().contains("Unlock"), "{err}");
    assert_eq!(open_ids(&w), [id]);
    w.broker.unlock(&password(PASSWORD)).unwrap();
    add(&w, id, secret("stripe", None, &url), ON).unwrap();
    assert_eq!(said(&asking.await.unwrap()), "granted");
}

#[tokio::test]
async fn a_pause_or_a_deleted_role_takes_the_question_back() {
    let w = world().await;
    let agent = empty(&w).await;
    let asking = ask(&agent, stripe());
    question(&w).await;
    w.broker.set_paused(true).unwrap();
    assert!(why(&asking.await.unwrap()).contains("paused"));
    let refused = agent.tool("request_access", stripe()).await;
    assert!(why(&refused).contains("paused"));
    w.broker.set_paused(false).unwrap();

    // A pause is no denial: it is asked again at once.
    let asking = ask(&agent, stripe());
    let (id, _) = question(&w).await;
    w.broker.delete_role("shop/builder").unwrap();
    let url = w.api.uri();
    let err = add(&w, id, secret("stripe", None, &url), ON).unwrap_err();
    assert!(err.to_string().contains("no longer open"), "{err}");
    assert!(w.broker.book().secret("stripe").is_none());
    asking.abort();
}

#[tokio::test]
async fn what_the_agent_says_it_needs_is_shown_and_no_argument_takes_a_key() {
    let w = world().await;
    let agent = empty(&w).await;
    for extra in [
        json!({ "value": KEY }),
        json!({ "key": KEY }),
        json!({ "needs": "all" }),
        json!({ "auth": "oauth" }),
    ] {
        let mut args = stripe();
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let answer = agent.tool("request_access", args).await;
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
    }
    assert!(w.broker.approvals.list().is_empty());
    let tools = agent.rpc("tools/list", json!({})).await.to_string();
    assert!(tools.contains("No argument takes a key"), "{tools}");

    w.broker
        .approvals
        .set_access_wait(Duration::from_millis(20));
    let args = json!({
        "service": "Vercel", "reason": "logs", "url": "https://api.vercel.com",
        "name": "vercel-logs", "needs": "change", "auth": "header",
        "auth_name": format!("x-\u{202e}key\n{}", "a".repeat(200)),
    });
    agent.tool("request_access", args).await;
    let args = json!({ "service": "Neon", "reason": "r", "name": "Not a name!" });
    agent.tool("request_access", args).await;
    let list = w.broker.approvals.list();
    let PendingKind::Access {
        name,
        needs,
        auth,
        auth_name,
        ..
    } = &list[0].kind
    else {
        panic!("{list:?}")
    };
    assert_eq!(name.as_deref(), Some("vercel-logs"));
    assert_eq!((*needs, *auth), (Covers::Change, Some(Auth::Header)));
    let auth_name = auth_name.as_deref().unwrap();
    assert_eq!(auth_name.chars().count(), 100);
    assert!(auth_name.starts_with("x-\\u{202E}key a"), "{auth_name}");
    let PendingKind::Access {
        name, needs, auth, ..
    } = &list[1].kind
    else {
        panic!("{list:?}")
    };
    assert_eq!((name, *needs, *auth), (&None, Covers::Read, None));
}
