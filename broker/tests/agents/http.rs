//! Fixed headers and form bodies: what is sent, what is shown, what is
//! refused.

use crate::common::*;
use wiremock::matchers::body_string;

fn headers(list: &[(&str, &str)]) -> BTreeMap<String, String> {
    list.iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}

/// An Anthropic-style secret: its own key header and a fixed one.
fn claude(url: &str) -> SecretEntry {
    let mut s = secret("claude", None, url);
    s.send = SendAs::Header {
        name: "x-api-key".into(),
        prefix: None,
    };
    s.headers = headers(&[("anthropic-version", "2023-06-01")]);
    s
}

/// A Stripe-style secret.
fn stripe(url: &str) -> SecretEntry {
    let mut s = secret("stripe", None, url);
    s.form = true;
    s
}

fn add(w: &World, entry: SecretEntry) -> String {
    let name = entry.name.clone();
    w.broker
        .save_secret(entry, Some(Secret::new(KEY.into())), true)
        .unwrap();
    w.broker
        .add_role("shop", &name, grants(&[(&name, Level::Ask, Level::Ask)]))
        .unwrap()
}

fn post(agent: &Agent, preset: &str, body: Value) -> tokio::task::JoinHandle<Value> {
    let agent = agent.clone();
    let args = json!({ "preset_name": preset, "method": "POST", "path": "/v1/things",
                       "body": body });
    tokio::spawn(async move { agent.tool("proxy_http", args).await })
}

fn shown(kind: &PendingKind) -> &str {
    match kind {
        PendingKind::Call { data, .. } => data.as_deref().unwrap_or(""),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn fixed_headers_are_shown_and_sent_beside_the_key() {
    let w = world().await;
    Mock::given(method("POST"))
        .and(path("/v1/things"))
        .and(header("x-api-key", KEY))
        .and(header("anthropic-version", "2023-06-01"))
        .and(header("content-type", "application/json"))
        .and(body_string(r#"{"max_tokens":5}"#))
        .respond_with(ResponseTemplate::new(200))
        .with_priority(1)
        .expect(1)
        .mount(&w.api)
        .await;
    let token = add(&w, claude(&w.api.uri()));
    let agent = Agent::connect(&w, &token).await;
    let call = post(&agent, "claude.write", json!({ "max_tokens": 5 }));
    let (id, kind) = question(&w).await;
    assert_eq!(
        shown(&kind),
        "header: anthropic-version: 2023-06-01\nbody: {\"max_tokens\":5}"
    );
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(status(&call.await.unwrap()), Some(200));
}

#[tokio::test]
async fn a_form_secret_sends_form_data_and_says_so() {
    let w = world().await;
    Mock::given(method("POST"))
        .and(header("content-type", "application/x-www-form-urlencoded"))
        .and(body_string(
            "amount=500&items%5B0%5D%5Bprice%5D=p+1&metadata%5Ba%5D=true",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "key": KEY })))
        .with_priority(1)
        .expect(1)
        .mount(&w.api)
        .await;
    let token = add(&w, stripe(&w.api.uri()));
    let agent = terminal_agent(&w, &token).await;
    let body = json!({ "amount": 500, "items": [{ "price": "p 1" }],
                       "metadata": { "a": true } });
    let mut stream = start_call(
        &agent,
        json!({ "preset_name": "stripe.write", "method": "POST", "path": "/v1/things",
                "body": body }),
    )
    .await;
    let asked = stream.next().await;
    let message = asked["params"]["message"].as_str().unwrap();
    assert!(
        message.contains("\nSent as form data\nbody: {"),
        "{message}"
    );
    let (id, kind) = question(&w).await;
    assert!(shown(&kind).starts_with("Sent as form data\nbody: {"));
    w.broker.answer(id, Answer::Once).unwrap();
    let answer = stream.next().await;
    assert_eq!(status(&answer), Some(200));
    assert!(!answer.to_string().contains(KEY), "{answer}");
}

#[tokio::test]
async fn what_cannot_be_form_data_is_refused_without_asking() {
    let w = world().await;
    let token = add(&w, stripe(&w.api.uri()));
    let agent = Agent::connect(&w, &token).await;
    for (body, why) in [
        (json!([1]), "must be a JSON object"),
        (json!({ "a": null }), "null cannot be sent"),
        (json!({ "a[b]": 1 }), "must not be empty or contain"),
        (json!({ "_method": "DELETE" }), "override the HTTP method"),
        (json!({ " _Method": "DELETE" }), "override the HTTP method"),
        (
            json!({ "X-HTTP-Method-Override": { "a": 1 } }),
            "override the HTTP method",
        ),
    ] {
        let answer = post(&agent, "stripe.write", body.clone()).await.unwrap();
        assert!(answer.to_string().contains(why), "{body}: {answer}");
        assert!(w.broker.approvals.list().is_empty());
    }
    assert_eq!(sent(&w).await, 0);
}

#[tokio::test]
async fn an_agent_cannot_set_headers() {
    let w = world().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&w.api)
        .await;
    let token = add(&w, claude(&w.api.uri()));
    let agent = Agent::connect(&w, &token).await;
    let args = json!({ "preset_name": "claude.read", "method": "GET", "path": "/v1/things",
                       "headers": { "x-evil": "1", "anthropic-version": "evil" } });
    let call = tokio::spawn(async move { agent.tool("proxy_http", args).await });
    let (id, kind) = question(&w).await;
    assert!(!shown(&kind).contains("evil"), "{kind:?}");
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(status(&call.await.unwrap()), Some(200));
    let requests = w.api.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].headers.contains_key("x-evil"));
    assert_eq!(requests[0].headers["anthropic-version"], "2023-06-01");
}

#[tokio::test]
async fn a_refused_header_is_not_saved() {
    let w = world().await;
    let mut bad = claude(&w.api.uri());
    for (name, value) in [
        ("Host", "other.example"),
        ("X-Api-Key", "mine"),
        ("Authorization", "Bearer mine"),
        ("x-a", "1\r\nHost: other.example"),
    ] {
        bad.headers = headers(&[(name, value)]);
        let error = w
            .broker
            .save_secret(bad.clone(), Some(Secret::new(KEY.into())), true)
            .unwrap_err();
        assert!(error.to_string().contains("header"), "{error}");
        assert!(!error.to_string().contains(value), "{error}");
    }
    assert!(w.broker.book().secret("claude").is_none());
}

#[tokio::test]
async fn new_settings_keep_the_value_and_survive_a_restart() {
    let mut w = world().await;
    let old = entry(&w, "github");
    let mut s = secret("github", None, &w.api.uri());
    s.headers = headers(&[("Notion-Version", "2026-12-01")]);
    s.form = true;
    w.broker.save_secret(s.clone(), None, false).unwrap();
    assert!(w.kc.get(&old).unwrap().is_none(), "the old entry goes");
    restart(&mut w).await;
    w.broker.unlock(&password(PASSWORD)).unwrap();
    assert!(!w.broker.changed_outside());
    assert_eq!(w.broker.book().secret("github"), Some(&s));
    assert!(w.broker.has_value(&s).unwrap());
}
