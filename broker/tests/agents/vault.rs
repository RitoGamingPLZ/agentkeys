use crate::common::*;

#[tokio::test]
async fn a_wrong_password_opens_nothing() {
    let w = world().await;
    let err = w.broker.create_vault(&password(PASSWORD)).unwrap_err();
    assert!(err.to_string().contains("already set"), "{err}");
    w.broker.lock();
    assert_eq!(w.broker.vault_state(), VaultState::Locked);
    let err = w.broker.unlock(&password("not the password")).unwrap_err();
    assert_eq!(err.to_string(), "validation error: Wrong password");
    assert_eq!(w.broker.vault_state(), VaultState::Locked);
    assert!(w.broker.keychain().get(&entry(&w, "github")).is_err());
    w.broker.unlock(&password(PASSWORD)).unwrap();
    assert_eq!(w.broker.vault_state(), VaultState::Unlocked);

    // A new vault wants a password of some length.
    let dir = tempfile::tempdir().unwrap();
    let fresh = open(dir.path(), &Arc::new(InMemoryKeychain::new()));
    assert_eq!(fresh.vault_state(), VaultState::New);
    assert!(fresh.create_vault(&password("too short")).is_err());
    assert_eq!(fresh.vault_state(), VaultState::New);
    assert!(fresh.unlock(&password(PASSWORD)).is_err());
}

#[tokio::test]
async fn values_are_encrypted_at_rest() {
    let w = world().await;
    for entry in [&entry(&w, "github"), &entry(&w, "shop-pay"), "vault/key"] {
        let raw = w.kc.get(entry).unwrap().unwrap();
        assert!(!raw.expose().contains(KEY), "{entry}");
        assert!(!raw.expose().contains(PASSWORD), "{entry}");
    }
    let value = w
        .broker
        .keychain()
        .get(&entry(&w, "github"))
        .unwrap()
        .unwrap();
    assert_eq!(value.expose(), KEY);
}

#[tokio::test]
async fn nothing_is_changed_or_shown_while_locked() {
    let w = world().await;
    builder(&w);
    w.broker.lock();
    let b = &w.broker;
    let new = secret("more", None, "https://api.example.com");
    let refused = [
        b.save_secret(new, Some(password("v")), true),
        b.delete_secret("github"),
        b.add_role("shop", "other", BTreeMap::new()).map(drop),
        b.set_grants("shop/builder", BTreeMap::new()),
        b.new_role_token("shop/builder").map(drop),
        b.delete_role("shop/builder"),
        b.set_role_terminal("shop/builder", false),
        b.set_unlock_minutes(60),
        b.accept_outside_change().map(drop),
        b.change_password(&password(PASSWORD), &password("another password")),
        b.recent_activity(1).map(drop),
    ];
    for result in refused {
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Unlock agentkeys first"), "{err}");
    }
    // Stopping the agents is always possible; letting them on again is not.
    b.set_paused(true).unwrap();
    assert!(b.set_paused(false).is_err());
}

#[tokio::test]
async fn an_unlock_ends_after_its_time() {
    let w = world().await;
    let token = builder(&w);
    let agent = Agent::connect(&w, &token).await;
    tokio::spawn(w.broker.clone().watch_expiry());
    w.broker.lock();
    w.broker
        .unlock_for(&password(PASSWORD), Duration::from_millis(800))
        .unwrap();
    assert!(w.broker.unlocked_until().is_some());
    let waiting = call(&agent, "POST");
    question(&w).await;
    // The open question is denied at the deadline, without anyone looking.
    assert!(waiting.await.unwrap()["error"].is_object());
    assert_eq!(w.broker.vault_state(), VaultState::Locked);
    assert!(w.broker.unlocked_until().is_none());
    assert_eq!(sent(&w).await, 0);
}

#[tokio::test]
async fn how_long_an_unlock_lasts_is_saved() {
    let w = world().await;
    assert_eq!(w.broker.unlock_minutes(), 1440);
    assert!(w.broker.set_unlock_minutes(30).is_err());
    w.broker.set_unlock_minutes(60).unwrap();
    let left = w.broker.unlocked_until().unwrap() - chrono::Utc::now();
    assert!((58..=60).contains(&left.num_minutes()), "{left}");
    let again = open(w.dir.path(), &w.kc);
    assert_eq!(again.unlock_minutes(), 60);
    assert!(!again.changed_outside());
    assert_eq!(again.vault_state(), VaultState::Locked, "a restart locks");
}

#[tokio::test]
async fn locking_denies_what_is_open_and_ends_approval_windows() {
    let w = world().await;
    let token = builder(&w);
    let agent = Agent::connect(&w, &token).await;
    let allowed = call(&agent, "POST");
    let (id, _) = question(&w).await;
    assert!(w.broker.answer(id, Answer::Window).unwrap());
    assert_eq!(status(&allowed.await.unwrap()), Some(200));

    w.broker.lock();
    w.broker.unlock(&password(PASSWORD)).unwrap();
    // The window is gone.
    let asked_again = call(&agent, "POST");
    let (_, kind) = question(&w).await;
    assert!(matches!(kind, PendingKind::Call { .. }), "{kind:?}");
    w.broker.lock();
    assert!(w.broker.approvals.list().is_empty());
    assert!(asked_again.await.unwrap()["error"].is_object());
    assert_eq!(sent(&w).await, 1);
}

#[tokio::test]
async fn a_call_while_locked_waits_for_the_password() {
    let w = world().await;
    let token = builder(&w);
    let agent = Agent::connect(&w, &token).await;
    let other = Agent::connect(&w, &token).await;
    w.broker.lock();
    assert_eq!(agent.presets().await.len(), 2, "listing needs no password");
    // Asking for something it may not have does not ask for the password.
    assert!(agent.http("shop-pay", "GET").await["error"].is_object());
    assert!(w.broker.approvals.list().is_empty());

    let reads = [call(&agent, "GET"), call(&other, "GET")];
    let (id, kind) = question(&w).await;
    assert!(matches!(kind, PendingKind::Unlock { .. }), "{kind:?}");
    assert_eq!(w.broker.approvals.popups().len(), 1);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(w.broker.approvals.list().len(), 1, "one question for both");
    assert!(
        !w.broker.answer(id, Answer::Once).unwrap(),
        "only the password"
    );
    assert_eq!(sent(&w).await, 0);
    w.broker.unlock(&password(PASSWORD)).unwrap();
    for read in reads {
        assert_eq!(status(&read.await.unwrap()), Some(200));
    }
    assert!(w.broker.approvals.list().is_empty());

    // The normal checks follow: a change is still asked.
    w.broker.lock();
    let change = call(&agent, "POST");
    question(&w).await;
    w.broker.unlock(&password(PASSWORD)).unwrap();
    until("the question about the call", || {
        matches!(
            w.broker.approvals.list().first().map(|p| &p.kind),
            Some(PendingKind::Call { .. })
        )
    })
    .await;
    let (id, _) = question(&w).await;
    w.broker.answer(id, Answer::Once).unwrap();
    assert_eq!(status(&change.await.unwrap()), Some(200));

    // Dismissed: the call fails and nothing is sent.
    w.broker.lock();
    let read = call(&agent, "GET");
    let (id, _) = question(&w).await;
    assert!(w.broker.answer(id, Answer::Deny).unwrap());
    let answer = read.await.unwrap();
    assert!(answer.to_string().contains("locked"), "{answer}");
    assert_eq!(sent(&w).await, 3);
    // And does not come back at once.
    let answer = agent.http("github.read", "GET").await;
    assert!(
        answer.to_string().contains("does not ask again"),
        "{answer}"
    );
    assert!(w.broker.approvals.list().is_empty());

    // Paused refuses at once.
    w.broker.set_paused(true).unwrap();
    assert!(agent.http("github.read", "GET").await["error"].is_object());
    assert!(w.broker.approvals.list().is_empty());
}

#[tokio::test]
async fn a_reset_deletes_the_values_and_keeps_the_settings() {
    let w = world().await;
    let token = builder(&w);
    let long = "j".repeat(4000);
    w.broker
        .save_secret(
            secret("github", None, &w.api.uri()),
            Some(password(&long)),
            false,
        )
        .unwrap();
    w.broker.lock();
    assert_eq!(w.broker.reset_vault().unwrap(), ["shop/builder"]);
    assert_eq!(w.broker.vault_state(), VaultState::New);
    // The token from before the reset opens nothing.
    assert!(w.broker.authenticate(&token).is_none());
    assert!(!w.broker.changed_outside());
    assert!(!open(w.dir.path(), &w.kc).changed_outside(), "stamped");
    for entry in [&entry(&w, "github"), &entry(&w, "shop-pay"), "vault/key"] {
        assert!(w.kc.get(entry).unwrap().is_none(), "{entry}");
    }
    assert_eq!(w.broker.book().secret.len(), 2);
    assert_eq!(w.broker.book().role.len(), 1);
    let has = |w: &World, name: &str| {
        w.broker
            .has_value(w.broker.book().secret(name).unwrap())
            .unwrap()
    };
    assert!(!has(&w, "github") && !has(&w, "shop-pay"));

    w.broker.create_vault(&password("a new password")).unwrap();
    assert!(!w.broker.changed_outside());
    let token = w.broker.new_role_token("shop/builder").unwrap();
    let agent = Agent::connect(&w, &token).await;
    // One value entered again, the other still missing.
    w.broker
        .save_secret(
            secret("github", None, &w.api.uri()),
            Some(password(KEY)),
            false,
        )
        .unwrap();
    assert_eq!(status(&agent.http("github.read", "GET").await), Some(200));
    assert!(has(&w, "github") && !has(&w, "shop-pay"));
    assert!(
        w.broker
            .keychain()
            .get(&entry(&w, "shop-pay"))
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_new_password_keeps_the_values() {
    let w = world().await;
    let raw = |w: &World| {
        let v = w.kc.get(&entry(w, "github")).unwrap().unwrap();
        v.expose().to_string()
    };
    let before = raw(&w);
    let new = password("another password");
    assert!(
        w.broker
            .change_password(&password("not the password"), &new)
            .is_err()
    );
    assert!(
        w.broker
            .change_password(&password(PASSWORD), &password("short"))
            .is_err()
    );
    w.broker.change_password(&password(PASSWORD), &new).unwrap();
    assert_ne!(raw(&w), before, "sealed under a new key");
    let record = w.kc.get("vault/key").unwrap().unwrap();
    assert!(!record.expose().contains("old_key"), "the old key is gone");
    w.broker.lock();
    assert!(w.broker.unlock(&password(PASSWORD)).is_err());
    w.broker.unlock(&new).unwrap();
    let value = w
        .broker
        .keychain()
        .get(&entry(&w, "github"))
        .unwrap()
        .unwrap();
    assert_eq!(value.expose(), KEY);
    assert!(!w.broker.changed_outside(), "signed with the new key");
}

#[tokio::test]
async fn a_new_password_cut_short_loses_no_value() {
    let dir = tempfile::tempdir().unwrap();
    let kc = Arc::new(Failing::default());
    let reopen = || Broker::open_with(dir.path(), kc.clone(), CHEAP).unwrap();
    let value = |b: &Broker| {
        let name = b.book().secret("github").unwrap().keychain_name();
        b.keychain()
            .get(&name)
            .unwrap()
            .map(|v| v.expose().to_string())
    };
    let new = password("another password");
    let first = reopen();
    first.create_vault(&password(PASSWORD)).unwrap();
    let github = secret("github", None, "https://one.example");
    first
        .save_secret(github, Some(password(KEY)), true)
        .unwrap();

    // Before the new record: the old password, and nothing changed.
    *kc.set.lock().unwrap() = Some("vault/key");
    assert!(first.change_password(&password(PASSWORD), &new).is_err());
    *kc.set.lock().unwrap() = None;
    let b = reopen();
    b.unlock(&password(PASSWORD)).unwrap();
    assert_eq!(value(&b).as_deref(), Some(KEY));

    // After it, before the values: the new password, and they are read.
    *kc.set.lock().unwrap() = Some("secret/");
    b.change_password(&password(PASSWORD), &new).unwrap();
    assert_eq!(value(&b).as_deref(), Some(KEY));
    let b = reopen();
    assert!(b.unlock(&password(PASSWORD)).is_err());
    b.unlock(&new).unwrap();
    assert!(!b.changed_outside());
    assert_eq!(value(&b).as_deref(), Some(KEY));

    // With the store back, the next unlock finishes.
    *kc.set.lock().unwrap() = None;
    let b = reopen();
    b.unlock(&new).unwrap();
    let record = kc.get("vault/key").unwrap().unwrap();
    assert!(!record.expose().contains("old_key"));
    let b = reopen();
    b.unlock(&new).unwrap();
    assert!(!b.changed_outside());
    assert_eq!(value(&b).as_deref(), Some(KEY));
}
