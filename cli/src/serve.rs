//! Headless local HTTP MCP server with interactive terminal approvals.

use crate::prompt;
use agentkeys_broker::{Answer, Broker, Grant, Pending, PendingKind, Scope, VaultState, server};
use anyhow::{Result, bail};
use is_terminal::IsTerminal;
use std::collections::{BTreeMap, HashSet};
use std::io::{self, BufRead, Write};
use std::sync::Arc;
use tokio::sync::mpsc;

pub(crate) async fn run(broker: Arc<Broker>, port: u16) -> Result<()> {
    match broker.vault_state() {
        VaultState::New => bail!("no vault exists yet. Run `agentkeys-cli vault init` first."),
        VaultState::Locked => {
            let pw = prompt::read_password("Vault password: ")?;
            broker.unlock(&pw)?;
        }
        VaultState::Unlocked => {}
    }

    let listener = server::bind(&broker, port).await?;
    eprintln!("agentkeys-cli serving on http://127.0.0.1:{port}/mcp");
    eprintln!("Press Ctrl+C to stop and lock the vault.");

    let expiry = tokio::spawn(broker.clone().watch_expiry());
    let http = tokio::spawn(server::serve(broker.clone(), listener));

    let tty = io::stdin().is_terminal();
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<String>();
    if tty {
        std::thread::spawn(move || {
            let stdin = io::stdin();
            for line in stdin.lock().lines() {
                match line {
                    Ok(line) => {
                        if input_tx.send(line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
    } else {
        eprintln!(
            "No interactive terminal detected. Pending calls can be answered only in an agent terminal that supports elicitation."
        );
    }

    let mut changed = broker.approvals.subscribe();
    let mut seen: HashSet<u64> = HashSet::new();
    // One for the whole run, so that the handlers are set up once.
    let mut stop = std::pin::pin!(shutdown_signal());

    loop {
        let pending = broker.approvals.list();
        for q in &pending {
            if seen.insert(q.id) {
                print_question(q);
            }
        }
        let current = pending.into_iter().next();

        tokio::select! {
            () = &mut stop => {
                eprintln!("\nStopping and locking vault...");
                break;
            }
            res = changed.changed() => {
                if res.is_err() {
                    break;
                }
                changed.borrow_and_update();
            }
            Some(line) = input_rx.recv(), if tty => {
                handle_line(&broker, current.as_ref(), line.trim());
            }
        }
    }

    broker.lock();
    http.abort();
    expiry.abort();
    Ok(())
}

fn handle_line(broker: &Broker, current: Option<&Pending>, line: &str) {
    let Some(q) = current else {
        if !line.is_empty() {
            eprintln!("No pending question.");
        }
        return;
    };
    let choice = line.to_ascii_lowercase();
    match &q.kind {
        PendingKind::Unlock { .. } => {
            if choice == "d" || choice == "deny" {
                let _ = broker.answer(q.id, Answer::Deny);
                eprintln!("Denied unlock wait.");
            } else {
                match prompt::read_password("Vault password: ") {
                    Ok(pw) => match broker.unlock(&pw) {
                        Ok(()) => eprintln!("Vault unlocked."),
                        Err(e) => eprintln!("Could not unlock: {e}"),
                    },
                    Err(e) => eprintln!("Could not read password: {e}"),
                }
            }
        }
        PendingKind::Call { window_seconds, .. } => {
            let answer = match choice.as_str() {
                "a" | "once" => Some(Answer::Once),
                "w" | "window" if window_seconds.is_some() => Some(Answer::Window),
                "d" | "deny" => Some(Answer::Deny),
                _ => {
                    eprintln!("Type: a (allow once), w (allow 15 min, if offered), or d (deny).");
                    None
                }
            };
            if let Some(answer) = answer {
                match broker.answer(q.id, answer) {
                    Ok(true) => eprintln!("Answered question #{}.", q.id),
                    Ok(false) => eprintln!("Question #{} is no longer open.", q.id),
                    Err(e) => eprintln!("Could not answer #{}: {e}", q.id),
                }
            }
        }
        PendingKind::Role { .. } => {
            let answer = match choice.as_str() {
                "a" | "once" => Some(Answer::Once),
                "always" => Some(Answer::Always),
                "d" | "deny" => Some(Answer::Deny),
                _ => {
                    eprintln!("Type: a (this session), always (for good), or d (deny).");
                    None
                }
            };
            if let Some(answer) = answer {
                match broker.answer(q.id, answer) {
                    Ok(true) => eprintln!("Answered question #{}.", q.id),
                    Ok(false) => eprintln!("Question #{} is no longer open.", q.id),
                    Err(e) => eprintln!("Could not answer #{}: {e}", q.id),
                }
            }
        }
        PendingKind::Access { .. } => {
            if choice == "d" || choice == "deny" || choice == "dismiss" {
                let _ = broker.answer(q.id, Answer::Deny);
                eprintln!("Dismissed access request #{}.", q.id);
            } else {
                eprintln!(
                    "Stop serve and run `agentkeys-cli secret add` / `role grant` to grant access, or type d to dismiss."
                );
            }
        }
    }
}

fn print_question(q: &Pending) {
    let mut err = io::stderr();
    let _ = writeln!(
        err,
        "\n--- Question #{} from {} ({}) ---",
        q.id, q.role, q.client
    );
    match &q.kind {
        PendingKind::Call {
            secret,
            summary,
            data,
            data_cut,
            window_seconds,
            window_scope,
            in_terminal,
            ..
        } => {
            let _ = writeln!(err, "Use secret: {secret}");
            let _ = writeln!(err, "Request:    {summary}");
            if let Some(data) = data {
                if *data_cut {
                    let _ = writeln!(
                        err,
                        "WARNING: Only the first part is shown here. All of it is sent."
                    );
                }
                let _ = writeln!(err, "Data:\n{data}");
            }
            if *in_terminal {
                let _ = writeln!(err, "(Also asked in the agent's terminal.)");
            }
            let scope = match window_scope {
                Some(Scope::Read) => "reading",
                Some(Scope::Change) => "changing",
                None => "this preset",
            };
            if window_seconds.is_some() {
                let _ = write!(
                    err,
                    "[a] allow once, [w] allow 15 min ({scope}), [d] deny: "
                );
            } else {
                let _ = write!(err, "[a] allow once, [d] deny: ");
            }
        }
        PendingKind::Role {
            wanted,
            reason,
            grants,
            ..
        } => print_role_question(&mut err, &q.role, wanted, reason, grants),
        PendingKind::Access {
            service,
            reason,
            url,
            name,
            needs,
            auth,
            auth_name,
        } => {
            let _ = writeln!(err, "Access request for: {service}");
            let _ = writeln!(err, "Reason: {reason}");
            if let Some(url) = url {
                let _ = writeln!(err, "Suggested address (verify yourself): {url}");
            }
            let needs = match needs {
                Scope::Read => "reading",
                Scope::Change => "reading and changing",
            };
            let _ = writeln!(err, "Needs:  {needs}");
            if let Some(name) = name {
                let _ = writeln!(err, "Suggested secret name: {name}");
            }
            if let Some(auth) = auth {
                let with = auth_name
                    .as_ref()
                    .map_or(String::new(), |n| format!(" ({n})"));
                let _ = writeln!(err, "Sent as: {auth:?}{with}");
            }
            let _ = write!(err, "[d] dismiss (or stop serve to grant): ");
        }
        PendingKind::Unlock { .. } => {
            let _ = writeln!(err, "Vault is locked and an agent is waiting.");
            let _ = write!(err, "Press Enter to unlock, or type d to deny: ");
        }
    }
    let _ = err.flush();
}

fn print_role_question(
    err: &mut impl Write,
    role: &str,
    wanted: &str,
    reason: &str,
    grants: &BTreeMap<String, Grant>,
) {
    let _ = writeln!(err, "Asks for the role: {wanted}");
    let _ = writeln!(err, "Reason: {reason}");
    for (secret, grant) in grants {
        let _ = writeln!(
            err,
            "  {secret}: read {:?}, write {:?}",
            grant.read, grant.write
        );
    }
    let _ = write!(
        err,
        "[a] allow for this session, type always to add it to {role} for good, [d] deny: "
    );
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(e) => {
                eprintln!("Warning: cannot watch for SIGTERM ({e}). Stop with Ctrl+C.");
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
