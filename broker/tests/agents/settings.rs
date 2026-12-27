use crate::common::*;

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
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
    let stored = w
        .broker
        .keychain()
        .get(&entry(&w, "github"))
        .unwrap()
        .unwrap();
    assert_eq!(stored.expose(), KEY);
    plain.name = "fresh".into();
    assert!(w.broker.save_secret(plain, value("new"), true).is_err());
    let unsaved = secret("fresh", None, "http://api.example.com").keychain_name();
    assert!(w.kc.get(&unsaved).unwrap().is_none());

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

    let stored = entry(&w, "github");
    w.broker.delete_secret("github").unwrap();
    assert!(w.kc.get(&stored).unwrap().is_none());
}

// ---- the password ----

/// What a program that writes both the file and the credential store can
/// do: change the settings and stamp them as this app would.
fn forge(w: &World, from: &str, to: &str) {
    let file = w.dir.path().join("agentkeys.toml");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains(from), "{from}: {saved}");
    let forged = saved.replace(from, to);
    std::fs::write(&file, &forged).unwrap();
    let hash = sha256_hex(forged.as_bytes());
    let scope = Scope::of(w.dir.path(), None).unwrap();
    stamp::record(w.kc.as_ref(), "stamp/agentkeys", &hash, &scope).unwrap();
}

#[tokio::test]
async fn a_changed_address_gets_no_value() {
    let mut w = world().await;
    let token = builder(&w);
    let thief = MockServer::start().await;
    forge(&w, &w.api.uri(), &thief.uri());
    restart(&mut w).await;
    assert!(!w.broker.changed_outside(), "the stamp is convincing");
    let github = w.broker.book().secret("github").unwrap().clone();
    assert_eq!(github.base_url, thief.uri());
    assert!(!w.broker.has_value(&github).unwrap());

    let agent = Agent::connect(&w, &token).await;
    let answer = agent.http("github.read", "GET").await;
    assert!(answer.to_string().contains("enter it again"), "{answer}");
    w.broker.unlock(&password(PASSWORD)).unwrap();
    assert!(w.broker.changed_outside(), "found out at unlock");
    assert!(
        w.broker
            .keychain()
            .get(&github.keychain_name())
            .unwrap()
            .is_none()
    );
    // Accepting the settings does not hand the value to the new address.
    w.broker.accept_outside_change().unwrap();
    assert!(!w.broker.has_value(&github).unwrap());
    let token = w.broker.new_role_token("shop/builder").unwrap();
    let agent = Agent::connect(&w, &token).await;
    let answer = agent.http("github.read", "GET").await;
    assert!(answer.to_string().contains("enter it again"), "{answer}");
    assert!(thief.received_requests().await.unwrap().is_empty());
    // Nor does saving it in the app without a value.
    w.broker.save_secret(github.clone(), None, false).unwrap();
    assert!(!w.broker.has_value(&github).unwrap());
}

#[tokio::test]
async fn forged_settings_are_found_at_unlock() {
    for (from, to) in [
        ("write = \"ask\"", "write = \"allow\""),
        ("always_ask = true\n", ""),
    ] {
        let mut w = world().await;
        let token = builder(&w);
        if from.starts_with("always_ask") {
            let mut careful = secret("github", None, &w.api.uri());
            careful.always_ask = true;
            w.broker.save_secret(careful, None, false).unwrap();
        }
        // Untouched settings pass the check.
        restart(&mut w).await;
        w.broker.unlock(&password(PASSWORD)).unwrap();
        assert!(!w.broker.changed_outside());

        forge(&w, from, to);
        restart(&mut w).await;
        assert!(!w.broker.changed_outside());
        let agent = Agent::connect(&w, &token).await;
        // A call waiting for the password gets nothing either.
        // Forged to "allow" for both, the two grants are one preset.
        let preset = if from.starts_with("write") {
            "github"
        } else {
            "github.write"
        };
        let waiting = tokio::spawn(async move { agent.http(preset, "POST").await });
        if from.starts_with("write") {
            question(&w).await;
        }
        w.broker.unlock(&password(PASSWORD)).unwrap();
        assert!(w.broker.changed_outside(), "{from}");
        assert!(w.broker.presets("shop/builder").unwrap().is_empty());
        assert!(waiting.await.unwrap()["error"].is_object(), "{from}");
        assert_eq!(sent(&w).await, 0, "{from}");
    }
}

#[tokio::test]
async fn new_settings_from_the_app_keep_the_value() {
    let w = world().await;
    let old = entry(&w, "github");
    let moved = secret("github", None, "https://api.example.com");
    w.broker.save_secret(moved, None, false).unwrap();
    let new = entry(&w, "github");
    assert_ne!(old, new);
    assert!(w.kc.get(&old).unwrap().is_none(), "the old entry goes");
    let value = w.broker.keychain().get(&new).unwrap().unwrap();
    assert_eq!(value.expose(), KEY);
}
#[tokio::test]
async fn an_edit_cut_short_leaves_file_and_value_in_step() {
    let dir = tempfile::tempdir().unwrap();
    let kc = Arc::new(Failing::default());
    let reopen = || {
        let b = Broker::open_with(dir.path(), kc.clone(), CHEAP).unwrap();
        b.unlock(&password(PASSWORD)).unwrap();
        b
    };
    let value_of = |b: &Broker| {
        let name = b.book().secret("github").unwrap().keychain_name();
        let value = b.keychain().get(&name).unwrap();
        value.map(|v| v.expose().to_string())
    };
    let at = |url: &str| secret("github", None, url);
    let first = Broker::open_with(dir.path(), kc.clone(), CHEAP).unwrap();
    first.create_vault(&password(PASSWORD)).unwrap();
    first
        .save_secret(at("https://one.example"), Some(password(KEY)), true)
        .unwrap();

    // The new value is written, the file is not.
    let file = dir.path().join("agentkeys.toml");
    let saved = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    for value in [None, Some(password("another"))] {
        assert!(
            first
                .save_secret(at("https://two.example"), value, false)
                .is_err()
        );
    }
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, &saved).unwrap();
    let b = reopen();
    assert!(!b.changed_outside());
    assert_eq!(value_of(&b).as_deref(), Some(KEY));

    // The file is written, the old entry is not deleted.
    *kc.delete.lock().unwrap() = Some("secret/");
    b.save_secret(at("https://two.example"), None, false)
        .unwrap();
    *kc.delete.lock().unwrap() = None;
    let b = reopen();
    assert!(!b.changed_outside());
    assert_eq!(value_of(&b).as_deref(), Some(KEY));

    // The file is written, its stamp is not: the person is asked to look,
    // and the value the app sealed for these settings is there.
    *kc.set.lock().unwrap() = Some("stamp/");
    assert!(
        b.save_secret(at("https://three.example"), None, false)
            .is_err()
    );
    *kc.set.lock().unwrap() = None;
    let b = reopen();
    assert!(b.changed_outside());
    b.accept_outside_change().unwrap();
    assert_eq!(value_of(&b).as_deref(), Some(KEY));
}

// ---- outside changes, the port, sessions ----

#[tokio::test]
async fn a_password_nobody_reset_here_is_an_outside_change() {
    let mut w = world().await;
    let token = builder(&w);
    // Someone removes the password entry.
    w.kc.delete("vault/key").unwrap();
    restart(&mut w).await;
    assert!(!w.broker.changed_outside());
    w.broker.create_vault(&password(PASSWORD)).unwrap();
    assert!(w.broker.changed_outside());
    assert!(w.broker.presets("shop/builder").unwrap().is_empty());
    // Accepting replaces every token.
    let again = w.broker.accept_outside_change().unwrap();
    assert_eq!(again, ["shop/builder"]);
    assert!(w.broker.authenticate(&token).is_none());

    // A reset in the app is not one, also after a restart.
    // Settings forged before a forgotten password is reset: no token in
    // them works afterwards.
    w.broker.reset_vault().unwrap();
    restart(&mut w).await;
    w.broker.create_vault(&password(PASSWORD)).unwrap();
    assert!(!w.broker.changed_outside());
}

#[tokio::test]
async fn a_taken_port_is_remembered_until_dismissed() {
    let w = world().await;
    let other = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = other.local_addr().unwrap().port();
    assert!(!w.broker.port_warning());
    assert!(server::bind(&w.broker, port).await.is_err());
    assert!(open(w.dir.path(), &w.kc).port_warning(), "kept");
    drop(other);
    server::bind(&w.broker, port).await.unwrap();
    assert!(w.broker.port_warning(), "still to be read");
    w.broker.dismiss_port_warning().unwrap();
    assert!(!w.broker.port_warning());
}

#[tokio::test]
async fn a_token_forged_before_a_reset_opens_nothing() {
    let mut w = world().await;
    let token = builder(&w);
    let hash = |t: &str| sha256_hex(t.as_bytes());
    forge(&w, &hash(&token), &hash("ak_forged"));
    restart(&mut w).await;
    assert!(w.broker.authenticate("ak_forged").is_some());
    w.broker.reset_vault().unwrap();
    restart(&mut w).await;
    assert!(w.broker.authenticate("ak_forged").is_none());
    w.broker.create_vault(&password(PASSWORD)).unwrap();
    assert!(!w.broker.changed_outside());
}

#[tokio::test]
async fn a_credential_store_that_fails_is_not_taken_for_no_value() {
    let dir = tempfile::tempdir().unwrap();
    let kc = Arc::new(Failing::default());
    let broker = Broker::open_with(dir.path(), kc.clone(), CHEAP).unwrap();
    broker.create_vault(&password(PASSWORD)).unwrap();
    let github = secret("github", None, "https://one.example");
    broker
        .save_secret(github.clone(), Some(password(KEY)), true)
        .unwrap();
    *kc.get.lock().unwrap() = Some("secret/");
    assert!(broker.has_value(&github).is_err());
    *kc.get.lock().unwrap() = None;
    assert!(broker.has_value(&github).unwrap());
    // Known now, and not asked again until something changes.
    *kc.get.lock().unwrap() = Some("secret/");
    assert!(broker.has_value(&github).unwrap());
}

#[tokio::test]
async fn a_form_switch_or_header_edited_in_the_file_gets_no_value() {
    for (from, to) in [
        ("form = true\n", ""),
        ("x-version = \"1\"", "x-version = \"2\""),
    ] {
        let mut w = world().await;
        let mut s = secret("github", None, &w.api.uri());
        s.form = true;
        s.headers = BTreeMap::from([("x-version".into(), "1".into())]);
        w.broker.save_secret(s, None, false).unwrap();
        forge(&w, from, to);
        restart(&mut w).await;
        let github = w.broker.book().secret("github").unwrap().clone();
        assert!(!w.broker.has_value(&github).unwrap(), "{from}");
    }
}

#[tokio::test]
async fn update_check_setting_requires_unlock_and_persists() {
    let mut w = world().await;
    let file = w.dir.path().join("agentkeys.toml");
    assert!(w.broker.check_updates());
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains("no_update_check")
    );

    w.broker.lock();
    assert!(w.broker.set_check_updates(false).is_err());

    w.broker.unlock(&password(PASSWORD)).unwrap();
    w.broker.set_check_updates(false).unwrap();
    assert!(!w.broker.check_updates());
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("no_update_check = true"), "{saved}");

    restart(&mut w).await;
    assert!(!w.broker.check_updates());

    w.broker.unlock(&password(PASSWORD)).unwrap();
    w.broker.set_check_updates(true).unwrap();
    assert!(w.broker.check_updates());
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(!saved.contains("no_update_check"), "{saved}");
}
