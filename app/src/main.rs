//! The core of agentkeys: the tray, the broker and the local server. It is
//! the only program that always runs, and links no web view. The windows are
//! other programs, which it starts and talks to (`src/channel.rs`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod child;
mod commands;
mod guard;
mod tray;
mod windows;

use agentkeys_broker::keychain::AppKeychain;
use agentkeys_broker::{Broker, VaultState, server};
use agentkeys_channel::Window;
use std::fs::{File, TryLockError};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Passed by auto start: begin in the tray, without a window.
const HIDDEN: &str = "--hidden";

/// How long a second start waits for the first one to answer.
const SHOW_WAIT: Duration = Duration::from_secs(3);

struct Core {
    /// `None` until the data and the credential store could be opened.
    broker: RwLock<Option<Arc<Broker>>>,
    /// Held while the data is being opened.
    opening: Mutex<()>,
    /// Why there is no broker, or why agents cannot connect.
    problem: Mutex<Option<String>>,
    /// Whether the app starts at login, once it was asked for: the screens
    /// want it on every change.
    autostart: Mutex<Option<bool>>,
    /// The data folder was not there when the app started.
    first_start: bool,
    runtime: tokio::runtime::Handle,
    ui: windows::Ui,
    tray: watch::Sender<tray::State>,
}

impl Core {
    fn broker(&self) -> Result<Arc<Broker>, String> {
        self.broker
            .read()
            .unwrap()
            .clone()
            .ok_or_else(|| "agentkeys could not open its data yet".to_string())
    }

    /// Open the main window. `focus`: it may take the keyboard.
    fn open_main(&self, focus: bool) {
        match guard::blocked() {
            Some(why) => guard::tell(why),
            None => self.ui.open(Window::Main, focus),
        }
    }

    /// Asked for by a second start. It does not take the keyboard from a
    /// question that waits on the screen.
    fn show(&self) {
        let asking = self
            .broker()
            .is_ok_and(|b| !b.approvals.popups().is_empty());
        self.open_main(!asking);
    }

    fn set_problem(&self, problem: Option<String>) {
        let mut current = self.problem.lock().unwrap();
        if *current != problem {
            if let Some(problem) = &problem {
                tracing::warn!("{problem}");
            }
            *current = problem;
            drop(current);
            self.ui.changed();
        }
    }

    /// Make the tray say what is true now.
    fn sync_tray(&self) {
        let Ok(broker) = self.broker() else { return };
        let paused = broker.paused();
        let vault = broker.vault_state();
        let waiting = broker.approvals.list().len();
        let locked = vault == VaultState::Locked;
        let tip = match (paused, locked, waiting) {
            (true, ..) => "agentkeys: paused".to_string(),
            (false, true, 0) => "agentkeys: locked".to_string(),
            (false, true, n) => format!("agentkeys: locked, {n} waiting for you"),
            (false, false, 0) => "agentkeys".to_string(),
            (false, false, n) => format!("agentkeys: {n} waiting for you"),
        };
        let now = tray::State {
            paused,
            lockable: vault == VaultState::Unlocked,
            tip: guard::blocked().map_or(tip, str::to_string),
        };
        self.tray.send_if_modified(|old| {
            *old != now && {
                *old = now;
                true
            }
        });
    }

    fn tray_action(&self, action: tray::Action) {
        match action {
            tray::Action::Open => self.open_main(true),
            tray::Action::Lock => {
                if let Ok(broker) = self.broker() {
                    broker.lock();
                }
            }
            tray::Action::Pause => {
                if let Ok(broker) = self.broker()
                    && let Err(e) = broker.set_paused(!broker.paused())
                {
                    tracing::warn!("could not pause or resume from the tray: {e}");
                }
                // A click flips the check mark, also when nothing changed.
                self.sync_tray();
                self.tray.send_modify(|_| {});
            }
            // The windows end when their pipes close.
            tray::Action::Quit => std::process::exit(0),
        }
    }
}

/// Make glibc give memory back. By default it keeps a heap for each thread,
/// and after one large block was freed it stops returning blocks of that size.
fn keep_memory_small() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: plain settings of the allocator, before any other thread.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
}

fn main() {
    keep_memory_small();
    guard::scrub_environment();
    let hidden = std::env::args().any(|a| a == HIDDEN);
    let dir = data_dir();
    let first_start = dir.as_ref().is_some_and(|d| !d.exists());
    // Held until the process ends.
    let _lock = match dir.as_deref().map(lock_instance) {
        Some(Ok(lock)) => Some(lock),
        Some(Err(TryLockError::WouldBlock)) => std::process::exit(ask_to_show()),
        Some(Err(TryLockError::Error(e))) => {
            eprintln!("agentkeys: could not lock its data folder: {e}");
            None
        }
        None => None,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .enable_all()
        .build()
        .expect("agentkeys could not start");
    let (ui, messages) = windows::Ui::new();
    let (tray, tray_state) = watch::channel(tray::State {
        paused: false,
        lockable: false,
        tip: guard::blocked().unwrap_or("agentkeys").to_string(),
    });
    let core = Arc::new(Core {
        broker: RwLock::default(),
        opening: Mutex::default(),
        problem: Mutex::default(),
        autostart: Mutex::default(),
        first_start,
        runtime: runtime.handle().clone(),
        ui,
        tray,
    });
    windows::supervise(core.clone(), messages);
    // Off the main thread: a locked credential store waits for the person to
    // unlock it.
    let opening = core.clone();
    std::thread::spawn(move || start(&opening));
    if let Some(why) = guard::blocked() {
        guard::tell(why);
    } else if !hidden {
        core.open_main(true);
    }
    let actions = core.clone();
    tray::run(runtime.handle(), tray_state, move |action| {
        actions.tray_action(action)
    });
}

/// Open the data and serve agents. Does nothing if that already happened.
fn start(core: &Arc<Core>) {
    let opened = fill(&core.broker, &core.opening, || {
        let dir = data_dir().ok_or_else(|| "this account has no home folder".to_string())?;
        agentkeys_broker::log::init(&dir);
        let opened = AppKeychain::open()
            .and_then(|kc| Broker::open(&dir, Arc::new(kc)))
            .map_err(|e| e.to_string());
        if let Err(e) = &opened {
            // The first line: a parse error goes on to quote the file.
            tracing::error!(
                "could not open the data: {}",
                e.lines().next().unwrap_or("")
            );
        }
        Ok(Arc::new(opened?))
    });
    match opened {
        None => return,
        Some(Ok(broker)) => {
            *core.problem.lock().unwrap() = None;
            // On from the start; the person can turn it off in Settings.
            if core.first_start && !cfg!(debug_assertions) {
                let _ = commands::autostart(core, true);
            }
            core.sync_tray();
            core.runtime.spawn(serve(core.clone(), broker.clone()));
            core.runtime.spawn(broker.clone().watch_expiry());
            core.runtime
                .spawn(windows::follow_questions(core.clone(), broker));
        }
        Some(Err(e)) => *core.problem.lock().unwrap() = Some(e),
    }
    core.ui.changed();
}

/// Put what `open` makes into `slot`, unless it is filled already (`None`).
/// The slot is not locked while `open` runs: a credential store waits for
/// the person, and the tray and the windows read the slot meanwhile.
fn fill<T: Clone>(
    slot: &RwLock<Option<T>>,
    opening: &Mutex<()>,
    open: impl FnOnce() -> Result<T, String>,
) -> Option<Result<T, String>> {
    let _opening = opening.lock().unwrap();
    if slot.read().unwrap().is_some() {
        return None;
    }
    let opened = open();
    if let Ok(value) = &opened {
        *slot.write().unwrap() = Some(value.clone());
    }
    Some(opened)
}

/// Serve agents. A port that is taken is tried again until it is free.
async fn serve(core: Arc<Core>, broker: Arc<Broker>) {
    loop {
        let ended = match server::bind(&broker, server::DEFAULT_PORT).await {
            Ok(listener) => {
                core.set_problem(None);
                let shown = core.clone();
                let show = Arc::new(move || shown.show());
                server::serve_with_show(broker.clone(), listener, show).await
            }
            Err(e) => Err(e),
        };
        let why = ended
            .err()
            .map_or("it stopped".to_string(), |e| e.to_string());
        core.set_problem(Some(format!(
            "Agents cannot connect: port {} of this computer is not available ({why}).",
            server::DEFAULT_PORT
        )));
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// The account's own config folder, from the OS and not from environment
/// variables, which whoever starts the app chooses.
fn data_dir() -> Option<PathBuf> {
    let warden = mcp_warden::osenv::account_config_dir()?;
    // Windows: `<Roaming>\mcp-warden\mcp-warden\config`.
    let up = if cfg!(windows) { 3 } else { 1 };
    Some(warden.ancestors().nth(up)?.join("agentkeys"))
}

/// The one running app holds this lock.
fn lock_instance(dir: &Path) -> Result<File, TryLockError> {
    std::fs::create_dir_all(dir).map_err(TryLockError::Error)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("agentkeys.lock"))
        .map_err(TryLockError::Error)?;
    file.try_lock()?;
    Ok(file)
}

/// The app already runs: ask it to open its window. Returns the exit code.
fn ask_to_show() -> i32 {
    // This start was the person's: the running app may come to the front.
    #[cfg(windows)]
    // SAFETY: no pointers.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX);
    }
    if show(server::DEFAULT_PORT, SHOW_WAIT) {
        return 0;
    }
    eprintln!(
        "agentkeys is already running but does not answer on port {} of this computer. \
         It may still be waiting for the credential store, or another program has the port.",
        server::DEFAULT_PORT
    );
    1
}

/// `POST /show` until it is answered or `wait` is over.
fn show(port: u16, wait: Duration) -> bool {
    let end = Instant::now() + wait;
    let request = format!(
        "POST /show HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let ask = |left: Duration| -> std::io::Result<bool> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&address, left)?;
        stream.set_read_timeout(Some(left))?;
        stream.set_write_timeout(Some(left))?;
        stream.write_all(request.as_bytes())?;
        let mut status = [0; 12];
        stream.read_exact(&mut status)?;
        // 429: somebody else asked within this second.
        Ok(matches!(&status, b"HTTP/1.1 204" | b"HTTP/1.1 429"))
    };
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        if ask(left).unwrap_or(false) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_is_opened_without_holding_up_its_readers() {
        let (slot, opening) = (RwLock::new(None), Mutex::new(()));
        let opened = fill(&slot, &opening, || {
            let seen = slot.try_read().expect("readers are not held up");
            assert!(seen.is_none());
            Ok(1)
        });
        assert_eq!(opened, Some(Ok(1)));
        assert_eq!(fill(&slot, &opening, || Ok(2)), None);
        assert_eq!(*slot.read().unwrap(), Some(1));
    }

    #[test]
    fn only_one_instance_holds_the_lock() {
        let dir = std::env::temp_dir().join(format!("agentkeys-lock-{}", std::process::id()));
        let first = lock_instance(&dir).unwrap();
        assert!(matches!(lock_instance(&dir), Err(TryLockError::WouldBlock)));
        drop(first);
        lock_instance(&dir).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_start_gives_up_on_a_silent_port() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let started = Instant::now();
        assert!(!show(port, Duration::from_millis(300)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
