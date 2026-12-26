//! The channel between the core (`agentkeys`) and its window programs: one
//! JSON object per line over the child's stdin and stdout. No socket, file,
//! argument or environment variable carries anything.
//!
//! Window to core: `{"id":1,"cmd":"unlock","args":{..}}`. Core to window:
//! `{"id":1,"ok":..}`, `{"id":1,"err":".."}` and events such as
//! `{"event":"changed"}`. The core refuses what a program may not send.

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

/// The longest line a window program may send.
pub const MAX_TO_CORE: usize = 256 * 1024;
/// The longest line the core sends: all secrets, roles and recent calls.
pub const MAX_FROM_CORE: usize = 8 * 1024 * 1024;

/// How long a window program waits for the core's first line.
const HELLO_WAIT: Duration = Duration::from_secs(5);

/// A password or a secret's value: wiped when dropped.
pub type Hidden = Zeroizing<String>;

/// Which window program is at the other end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Window,
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Window {
    Main,
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Once,
    /// This and the session's next calls of this kind, for a while.
    Window,
    Deny,
    /// For a role question: every session of the default role gets it.
    Always,
}

/// "off", "ask" or "allow" for each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    #[serde(default)]
    pub read: Level,
    #[serde(default)]
    pub write: Level,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Off,
    Ask,
    Allow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Read,
    Change,
}

/// How an agent says an API expects its secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    Bearer,
    Header,
    Basic,
    Query,
}

/// One open question, as `pending` returns it. The core lists them in the
/// order to show them: an unlock first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub id: u64,
    /// `project/role`.
    pub role: String,
    /// The agent program, as it named itself. May be empty.
    pub client: String,
    /// The agent session that asks; `None`: none.
    #[serde(default)]
    pub session: Option<u64>,
    pub asked_at: DateTime<Utc>,
    #[serde(flatten)]
    pub kind: PendingKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PendingKind {
    /// Use a secret for one call.
    Call {
        secret: String,
        summary: String,
        /// The query and body the agent sends.
        data: Option<String>,
        data_cut: bool,
        /// How long "allow for a while" would last; `None`: not offered.
        window_seconds: Option<u64>,
        /// What "allow for a while" would cover.
        window_scope: Option<Scope>,
        expires_at: DateTime<Utc>,
        /// The agent's terminal is asking this too.
        in_terminal: bool,
    },
    /// The agent asks for another role of its project.
    Role {
        /// `project/role`.
        wanted: String,
        reason: String,
        /// What that role may do now, by secret.
        grants: BTreeMap<String, Grant>,
        expires_at: DateTime<Utc>,
    },
    /// The agent needs a secret or access it does not have.
    Access {
        service: String,
        reason: String,
        url: Option<String>,
        /// A name for the secret, as the agent suggests it.
        name: Option<String>,
        needs: Scope,
        auth: Option<Auth>,
        /// The header, user name or parameter that goes with `auth`.
        auth_name: Option<String>,
    },
    /// Calls wait for the person to unlock agentkeys.
    Unlock { expires_at: DateTime<Utc> },
}

/// What the core tells a window program without being asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum Event {
    /// The first line of every channel.
    Hello,
    /// Something a window shows may be different: ask again.
    Changed,
    /// Show this window. `focus`: it may take the keyboard. The question
    /// window is always told `false`.
    Open {
        window: Window,
        focus: bool,
        /// The access request the main window is opened for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question: Option<u64>,
    },
    /// Put this window away.
    Close { window: Window },
}

/// Makes the enum of commands, how each is read (no unknown field) and how
/// each is written.
macro_rules! commands {
    ($($variant:ident $name:literal { $($(#[$attr:meta])* $field:ident: $type:ty),* })*) => {
        /// Everything a window program may ask the core.
        pub enum Command {
            $($variant { $($field: $type),* }),*
        }

        impl Command {
            pub fn name(&self) -> &'static str {
                match self {
                    $(Command::$variant { .. } => $name),*
                }
            }

            /// `args`: the JSON object of arguments, if any.
            pub fn parse(name: &str, args: Option<&RawValue>) -> Result<Command, String> {
                match name {
                    $($name => {
                        #[derive(Deserialize)]
                        #[serde(deny_unknown_fields)]
                        struct Args { $($(#[$attr])* $field: $type),* }
                        let Args { $($field),* } = read_args(args)?;
                        Ok(Command::$variant { $($field),* })
                    })*
                    _ => Err("unknown command".into()),
                }
            }
        }

        /// The arguments of a command, as `parse` reads them.
        struct ArgsOf<'a>(&'a Command);

        impl Serialize for ArgsOf<'_> {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                match self.0 {
                    $(Command::$variant { $($field),* } => {
                        #[derive(Serialize)]
                        struct Args<'a> { $($(#[$attr])* $field: &'a $type,)* #[serde(skip)] life: std::marker::PhantomData<&'a ()> }
                        let args = Args { $($field,)* life: std::marker::PhantomData };
                        args.serialize(s)
                    })*
                }
            }
        }
    };
}

fn read_args<T: DeserializeOwned>(args: Option<&RawValue>) -> Result<T, String> {
    let text = args.map_or("{}", RawValue::get);
    let text = if text == "null" { "{}" } else { text };
    // Without the parser's words: they can quote what was sent.
    serde_json::from_str(text).map_err(|_| "wrong arguments".to_string())
}

commands! {
    Overview "overview" {}
    Pending "pending" {}
    Activity "activity" {}
    SaveSecret "save_secret" {
        entry: Value,
        value: Option<Hidden>,
        #[serde(rename = "isNew")] is_new: bool,
        // Both or neither: the access request a new secret answers, and what
        // the role that asked may then do with it.
        #[serde(default, skip_serializing_if = "Option::is_none")] question: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] grant: Option<Value>
    }
    DeleteSecret "delete_secret" { name: String }
    AddRole "add_role" { project: String, name: String, grants: Value }
    SetGrants "set_grants" { id: String, grants: Value }
    NewRoleToken "new_role_token" { id: String }
    DeleteRole "delete_role" { id: String }
    Answer "answer" { id: u64, answer: Answer }
    SetPaused "set_paused" { paused: bool }
    SetAutostart "set_autostart" { on: bool }
    AcceptOutsideChange "accept_outside_change" {}
    Retry "retry" {}
    ShowMain "show_main" { #[serde(default, skip_serializing_if = "Option::is_none")] question: Option<u64> }
    CreateVault "create_vault" { password: Hidden }
    Unlock "unlock" { password: Hidden }
    Lock "lock" {}
    ChangePassword "change_password" { current: Hidden, new: Hidden }
    SetUnlockMinutes "set_unlock_minutes" { minutes: u32 }
    ResetVault "reset_vault" {}
    SetRoleTerminal "set_role_terminal" { id: String, on: bool }
    DismissPortWarning "dismiss_port_warning" {}
    SetSessionRoles "set_session_roles" { id: u64, roles: Vec<String> }
    SetRoleAlso "set_role_also" { id: String, also: Vec<String> }
}

/// Never the arguments: they can hold a password.
impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl Command {
    /// Whether `from` may send this. The question program gets only what its
    /// window needs.
    pub fn allowed(&self, from: Program) -> bool {
        match from {
            Program::Window => true,
            Program::Ask => matches!(
                self,
                Command::Pending {}
                    | Command::Answer { .. }
                    | Command::Unlock { .. }
                    | Command::ShowMain { .. }
            ),
        }
    }
}

/// A line the core does not act on. With an `id` it can be answered.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused {
    pub id: Option<u64>,
    pub why: String,
}

/// Read one line from a window program, as the core does.
pub fn parse_request(from: Program, line: &[u8]) -> Result<(u64, Command), Refused> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request<'a> {
        id: u64,
        cmd: String,
        #[serde(borrow, default)]
        args: Option<&'a RawValue>,
    }
    let request: Request = serde_json::from_slice(line).map_err(|_| Refused {
        id: None,
        why: "not a request".into(),
    })?;
    let refused = |why: String| Refused {
        id: Some(request.id),
        why,
    };
    let command = Command::parse(&request.cmd, request.args).map_err(refused)?;
    if !command.allowed(from) {
        return Err(refused("this window may not do that".into()));
    }
    Ok((request.id, command))
}

#[derive(Debug)]
pub enum LineError {
    TooLong,
    /// The other side ended in the middle of a line.
    Half,
    Io(io::Error),
}

/// Lines of at most `max` bytes. Every copy it makes is wiped.
pub struct Lines<R> {
    inner: R,
    held: Zeroizing<Vec<u8>>,
    /// How much of `held` has no newline.
    seen: usize,
    max: usize,
}

const CHUNK: usize = 4096;

impl<R: Read> Lines<R> {
    pub fn new(inner: R, max: usize) -> Self {
        Lines {
            inner,
            held: Zeroizing::new(Vec::new()),
            seen: 0,
            max,
        }
    }

    /// The next line without its newline. `None`: the other side ended.
    pub fn next_line(&mut self) -> Result<Option<Zeroizing<Vec<u8>>>, LineError> {
        loop {
            if let Some(at) = self.held[self.seen..].iter().position(|&b| b == b'\n') {
                let end = self.seen + at;
                if end > self.max {
                    return Err(LineError::TooLong);
                }
                let line = Zeroizing::new(self.held[..end].to_vec());
                let (len, rest) = (self.held.len(), self.held.len() - end - 1);
                self.held.copy_within(end + 1.., 0);
                self.held[rest..len].zeroize();
                self.held.truncate(rest);
                self.seen = 0;
                return Ok(Some(line));
            }
            self.seen = self.held.len();
            if self.seen > self.max {
                return Err(LineError::TooLong);
            }
            if self.held.capacity() < self.seen + CHUNK {
                // Grown by hand, so that the old block is wiped.
                let mut grown = Vec::with_capacity((self.seen + CHUNK) * 2);
                grown.extend_from_slice(&self.held);
                self.held = Zeroizing::new(grown);
            }
            self.held.resize(self.seen + CHUNK, 0);
            let read = self.inner.read(&mut self.held[self.seen..]);
            self.held.truncate(self.seen + *read.as_ref().unwrap_or(&0));
            match read {
                Ok(0) if self.seen == 0 => return Ok(None),
                Ok(0) => return Err(LineError::Half),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(LineError::Io(e)),
            }
        }
    }
}

struct Count(usize);

impl Write for Count {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 += data.len();
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `message` as one line, in a buffer of exactly its size that is wiped when
/// dropped.
pub fn line(message: &impl Serialize, max: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut count = Count(0);
    serde_json::to_writer(&mut count, message)?;
    if count.0 > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
    }
    let mut out = Zeroizing::new(Vec::with_capacity(count.0 + 1));
    serde_json::to_writer(&mut *out, message)?;
    out.push(b'\n');
    Ok(out)
}

/// The core's answer to request `id`.
#[derive(Serialize)]
pub struct Reply {
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub err: Option<String>,
}

impl Reply {
    pub fn new(id: u64, result: Result<Value, String>) -> Reply {
        match result {
            Ok(value) => Reply {
                id,
                ok: Some(value),
                err: None,
            },
            Err(why) => Reply {
                id,
                ok: None,
                err: Some(why),
            },
        }
    }
}

type Waiting = Arc<Mutex<Option<HashMap<u64, mpsc::Sender<Result<Value, String>>>>>>;

/// The window program's end. All calls block: not for a UI thread.
pub struct Client {
    out: Mutex<Box<dyn Write + Send>>,
    /// `None`: the channel ended.
    waiting: Waiting,
    next: AtomicU64,
    events: Mutex<Option<mpsc::Receiver<Event>>>,
}

const NOT_STARTED_BY_CORE: &str =
    "This program shows the windows of agentkeys and is started by it. Start agentkeys instead.";

impl Client {
    /// The channel to the core on stdin and stdout. The process exits when
    /// the core ends it. `Err`: the core did not start this program; say so
    /// and exit.
    pub fn connect() -> Result<Arc<Client>, &'static str> {
        if io::stdin().is_terminal() {
            return Err(NOT_STARTED_BY_CORE);
        }
        // Past the standard library's buffers, which are never wiped.
        let (input, output) = std_streams().map_err(|_| NOT_STARTED_BY_CORE)?;
        Client::over(input, output, || std::process::exit(0))
    }

    /// The same over any pair of streams. `ended` runs when `input` ends.
    pub fn over(
        input: impl Read + Send + 'static,
        output: impl Write + Send + 'static,
        ended: impl FnOnce() + Send + 'static,
    ) -> Result<Arc<Client>, &'static str> {
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        let (events, received) = mpsc::channel();
        let (hello, greeted) = mpsc::channel();
        let replies = waiting.clone();
        std::thread::spawn(move || {
            let mut lines = Lines::new(input, MAX_FROM_CORE);
            let first = lines.next_line();
            let greeting = matches!(&first, Ok(Some(l))
                if serde_json::from_slice::<Event>(l).ok() == Some(Event::Hello));
            let _ = hello.send(greeting);
            if greeting {
                read_core(&mut lines, &replies, &events);
                replies.lock().unwrap().take();
                ended();
            }
        });
        if greeted.recv_timeout(HELLO_WAIT) != Ok(true) {
            return Err(NOT_STARTED_BY_CORE);
        }
        Ok(Arc::new(Client {
            out: Mutex::new(Box::new(output)),
            waiting,
            next: AtomicU64::new(1),
            events: Mutex::new(Some(received)),
        }))
    }

    /// Run `on_event` for each event, also those that came before, on a
    /// thread of its own, so it may call the core. Only the first call counts.
    pub fn listen(&self, mut on_event: impl FnMut(Event) + Send + 'static) {
        if let Some(events) = self.events.lock().unwrap().take() {
            std::thread::spawn(move || events.into_iter().for_each(&mut on_event));
        }
    }

    pub fn call(&self, command: &Command) -> Result<Value, String> {
        self.send(command.name(), &ArgsOf(command))
    }

    fn send(&self, cmd: &str, args: &impl Serialize) -> Result<Value, String> {
        #[derive(Serialize)]
        struct Request<'a, A> {
            id: u64,
            cmd: &'a str,
            args: &'a A,
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let request = Request { id, cmd, args };
        let data = line(&request, MAX_TO_CORE).map_err(|_| "That is too long".to_string())?;
        let gone = || "agentkeys is not answering".to_string();
        let (tell, told) = mpsc::channel();
        self.waiting
            .lock()
            .unwrap()
            .as_mut()
            .ok_or_else(gone)?
            .insert(id, tell);
        {
            let mut out = self.out.lock().unwrap();
            out.write_all(&data)
                .and_then(|()| out.flush())
                .map_err(|_| gone())?;
        }
        told.recv().map_err(|_| gone())?
    }

    pub fn pending(&self) -> Result<Vec<Pending>, String> {
        let value = self.call(&Command::Pending {})?;
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    /// `false`: the question was no longer open, so nothing was approved.
    pub fn answer(&self, id: u64, answer: Answer) -> Result<bool, String> {
        let value = self.call(&Command::Answer { id, answer })?;
        Ok(value.as_bool().unwrap_or(false))
    }

    pub fn unlock(&self, password: Hidden) -> Result<(), String> {
        self.call(&Command::Unlock { password }).map(drop)
    }

    pub fn show_main(&self, question: Option<u64>) -> Result<(), String> {
        self.call(&Command::ShowMain { question }).map(drop)
    }
}

fn read_core(lines: &mut Lines<impl Read>, replies: &Waiting, events: &mpsc::Sender<Event>) {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Answered {
        id: u64,
        #[serde(default)]
        ok: Value,
        #[serde(default)]
        err: Option<String>,
    }
    while let Ok(Some(line)) = lines.next_line() {
        if let Ok(answer) = serde_json::from_slice::<Answered>(&line) {
            let tell = replies
                .lock()
                .unwrap()
                .as_mut()
                .and_then(|w| w.remove(&answer.id));
            if let Some(tell) = tell {
                let _ = tell.send(match answer.err {
                    Some(why) => Err(why),
                    None => Ok(answer.ok),
                });
            }
        } else if let Ok(event) = serde_json::from_slice(&line) {
            let _ = events.send(event);
        }
    }
}

fn std_streams() -> io::Result<(File, File)> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Ok((
            io::stdin().as_fd().try_clone_to_owned()?.into(),
            io::stdout().as_fd().try_clone_to_owned()?.into(),
        ))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Ok((
            io::stdin().as_handle().try_clone_to_owned()?.into(),
            io::stdout().as_handle().try_clone_to_owned()?.into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(from: Program, line: &str) -> Refused {
        parse_request(from, line.as_bytes()).expect_err(line)
    }

    #[test]
    fn only_known_commands_and_fields_are_read() {
        assert_eq!(refused(Program::Window, "garbage").id, None);
        assert_eq!(refused(Program::Window, "").id, None);
        let extra = r#"{"id":1,"cmd":"lock","also":1}"#;
        assert_eq!(refused(Program::Window, extra).id, None);
        let unknown = r#"{"id":2,"cmd":"reveal"}"#;
        assert_eq!(refused(Program::Window, unknown).id, Some(2));
        let field = r#"{"id":3,"cmd":"unlock","args":{"password":"x","x":1}}"#;
        assert_eq!(refused(Program::Ask, field).why, "wrong arguments");
        let none = r#"{"id":4,"cmd":"pending","args":null}"#;
        assert!(parse_request(Program::Ask, none.as_bytes()).is_ok());
    }

    #[test]
    fn a_program_sends_only_its_own_commands() {
        let lock = r#"{"id":1,"cmd":"lock"}"#;
        assert!(parse_request(Program::Window, lock.as_bytes()).is_ok());
        assert_eq!(refused(Program::Ask, lock).id, Some(1));
        for line in [
            r#"{"id":1,"cmd":"set_session_roles","args":{"id":7,"roles":["shop/deployer"]}}"#,
            r#"{"id":1,"cmd":"set_role_also","args":{"id":"shop/reader","also":["deployer"]}}"#,
            r#"{"id":1,"cmd":"save_secret","args":{"entry":{},"value":"v","isNew":true,"question":4,"grant":{"read":"ask"}}}"#,
        ] {
            assert!(parse_request(Program::Window, line.as_bytes()).is_ok());
            let why = refused(Program::Ask, line).why;
            assert_eq!(why, "this window may not do that", "{line}");
        }
        for line in [
            r#"{"id":1,"cmd":"answer","args":{"id":2,"answer":"always"}}"#,
            r#"{"id":1,"cmd":"pending"}"#,
            r#"{"id":1,"cmd":"answer","args":{"id":2,"answer":"deny"}}"#,
            r#"{"id":1,"cmd":"unlock","args":{"password":"p"}}"#,
            r#"{"id":1,"cmd":"show_main"}"#,
            r#"{"id":1,"cmd":"show_main","args":{"question":4}}"#,
        ] {
            assert!(
                parse_request(Program::Ask, line.as_bytes()).is_ok(),
                "{line}"
            );
        }
    }

    #[test]
    fn a_role_question_is_read_as_the_core_writes_it() {
        let text = r#"{"id":3,"role":"shop/reader","client":"claude-code","session":7,
            "asked_at":"2026-12-26T10:00:00Z","kind":"role","wanted":"shop/deployer",
            "reason":"to deploy","grants":{"vercel":{"read":"allow","write":"ask"}},
            "expires_at":"2026-12-26T10:02:00Z"}"#;
        let q: Pending = serde_json::from_str(text).unwrap();
        assert_eq!(q.session, Some(7));
        let PendingKind::Role { wanted, grants, .. } = &q.kind else {
            panic!("{q:?}")
        };
        assert_eq!(wanted, "shop/deployer");
        let grant = Grant {
            read: Level::Allow,
            write: Level::Ask,
        };
        assert_eq!(grants["vercel"], grant);
        let none = text.replace("\"session\":7", "\"session\":null");
        let q: Pending = serde_json::from_str(&none).unwrap();
        assert_eq!(q.session, None);
    }

    #[test]
    fn an_access_request_and_its_answer_go_round_trip() {
        let text = r#"{"id":3,"role":"shop/reader","client":"c","session":7,
            "asked_at":"2026-12-26T10:00:00Z","kind":"access","service":"Vercel",
            "reason":"logs","url":null,"name":"vercel","needs":"change","auth":"header",
            "auth_name":"x-key"}"#;
        let q: Pending = serde_json::from_str(text).unwrap();
        let PendingKind::Access { needs, auth, .. } = q.kind else {
            panic!("{q:?}")
        };
        assert_eq!((needs, auth), (Scope::Change, Some(Auth::Header)));
        for command in [
            Command::ShowMain { question: Some(3) },
            Command::ShowMain { question: None },
            Command::SaveSecret {
                entry: serde_json::json!({}),
                value: None,
                is_new: true,
                question: Some(3),
                grant: Some(serde_json::json!({"read": "ask"})),
            },
        ] {
            let text = serde_json::to_string(&ArgsOf(&command)).unwrap();
            let raw = RawValue::from_string(text.clone()).unwrap();
            let back = Command::parse(command.name(), Some(&raw)).unwrap();
            assert_eq!(serde_json::to_string(&ArgsOf(&back)).unwrap(), text);
        }
        // Nothing is added where there is no question.
        let open = |question| Event::Open {
            window: Window::Main,
            focus: true,
            question,
        };
        let plain = serde_json::to_string(&open(None)).unwrap();
        assert_eq!(plain, r#"{"event":"open","window":"main","focus":true}"#);
        for event in [open(None), open(Some(3))] {
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }
    }

    #[test]
    fn a_command_is_read_as_it_was_written() {
        let command = Command::SaveSecret {
            entry: serde_json::json!({"name": "a"}),
            value: Some(Hidden::new("v\"\n".into())),
            is_new: true,
            question: None,
            grant: None,
        };
        let text = serde_json::to_string(&ArgsOf(&command)).unwrap();
        assert!(text.contains("\"isNew\":true"), "{text}");
        let raw = RawValue::from_string(text).unwrap();
        let back = Command::parse(command.name(), Some(&raw)).unwrap();
        assert!(
            matches!(back, Command::SaveSecret { value: Some(v), is_new: true, .. }
            if *v == "v\"\n")
        );
        assert_eq!(format!("{command:?}"), "save_secret");
    }

    #[test]
    fn lines_are_limited_and_a_half_line_is_an_error() {
        let mut lines = Lines::new(&b"one\ntwo\n\nhalf"[..], 4);
        assert_eq!(*lines.next_line().unwrap().unwrap(), b"one");
        assert_eq!(*lines.next_line().unwrap().unwrap(), b"two");
        assert_eq!(*lines.next_line().unwrap().unwrap(), b"");
        assert!(matches!(lines.next_line(), Err(LineError::Half)));
        let mut empty = Lines::new(&b""[..], 4);
        assert!(matches!(empty.next_line(), Ok(None)));
        for long in [&b"12345\n"[..], &[b'x'; 3 * CHUNK]] {
            let mut lines = Lines::new(long, 4);
            assert!(matches!(lines.next_line(), Err(LineError::TooLong)));
        }
        let big = [vec![b'a'; 3 * CHUNK], b"\nb\n".to_vec()].concat();
        let mut lines = Lines::new(&big[..], 4 * CHUNK);
        assert_eq!(lines.next_line().unwrap().unwrap().len(), 3 * CHUNK);
        assert_eq!(*lines.next_line().unwrap().unwrap(), b"b");
    }

    #[test]
    fn what_was_read_is_wiped_from_the_buffer() {
        let mut lines = Lines::new(&b"password\nnext\n"[..], 64);
        lines.next_line().unwrap();
        lines.next_line().unwrap();
        let spare = lines.held.spare_capacity_mut();
        // SAFETY: these bytes were written before the buffer got shorter.
        let old: Vec<u8> = spare[..14]
            .iter()
            .map(|b| unsafe { b.assume_init() })
            .collect();
        assert_eq!(old, [0; 14]);
    }

    #[test]
    fn a_line_too_long_is_not_written() {
        assert!(line(&"x".repeat(10), 5).is_err());
        assert_eq!(*line(&"x", 5).unwrap(), b"\"x\"\n");
    }

    #[test]
    fn the_client_gets_replies_and_events_and_ends_with_the_channel() {
        let (from_core, mut to_window) = io::pipe().unwrap();
        let (from_window, to_core) = io::pipe().unwrap();
        let (ended, end) = mpsc::channel();
        let core = std::thread::spawn(move || {
            to_window
                .write_all(b"{\"event\":\"hello\"}\n{\"event\":\"changed\"}\n")
                .unwrap();
            let mut lines = Lines::new(from_window, MAX_TO_CORE);
            let request = lines.next_line().unwrap().unwrap();
            let (id, command) = parse_request(Program::Ask, &request).unwrap();
            assert_eq!(command.name(), "answer");
            let reply = line(&Reply::new(id, Ok(true.into())), MAX_FROM_CORE).unwrap();
            to_window.write_all(&reply).unwrap();
        });
        let client = Client::over(from_core, to_core, move || ended.send(()).unwrap()).unwrap();
        let (seen, events) = mpsc::channel();
        client.listen(move |e| seen.send(e).unwrap());
        assert_eq!(client.answer(7, Answer::Once), Ok(true));
        assert_eq!(events.recv().unwrap(), Event::Changed);
        core.join().unwrap();
        end.recv_timeout(HELLO_WAIT).unwrap();
        assert!(client.pending().is_err());
    }

    #[test]
    fn no_core_is_no_channel() {
        for input in [&b""[..], b"hello\n"] {
            assert!(Client::over(input, io::sink(), || {}).is_err());
        }
    }
}
