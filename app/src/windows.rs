//! The window programs: started when a window is wanted, told of changes,
//! and ended when they are not needed. One thread owns them.

use crate::child::{self, Proc};
use crate::{Core, commands};
use agentkeys_broker::Broker;
use agentkeys_channel::{
    Event, LineError, Lines, MAX_FROM_CORE, MAX_TO_CORE, Program, Reply, Window, parse_request,
};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// How long the question window is kept, hidden, for the next question.
const KEEP_ASK: Duration = Duration::from_secs(20);

/// How long a program that was told to end may take before it is killed.
const END_WAIT: Duration = Duration::from_secs(5);

/// The changes of one action come within this, and are told once.
const SETTLE: Duration = Duration::from_millis(20);

/// A program that crashed this often within [`CRASH_TIME`] is not started.
const MOST_CRASHES: usize = 3;
const CRASH_TIME: Duration = Duration::from_secs(60);

/// Which program shows a window.
fn program(window: Window) -> Program {
    match window {
        Window::Main => Program::Window,
        Window::Ask => Program::Ask,
    }
}

fn file_name(program: Program) -> &'static str {
    match program {
        Program::Window => "agentkeys-window",
        Program::Ask => "agentkeys-ask",
    }
}

pub(crate) enum Message {
    Open(Window, bool, Option<u64>),
    Close(Window),
    Changed,
    /// A program ended: which, which start of it, and whether it failed.
    Ended(Program, u64, bool),
}

/// How the rest of the core tells the windows.
pub(crate) struct Ui(Sender<Message>);

impl Ui {
    pub(crate) fn new() -> (Self, (Sender<Message>, Receiver<Message>)) {
        let (send, receive) = channel();
        (Self(send.clone()), (send, receive))
    }

    pub(crate) fn open(&self, window: Window, focus: bool) {
        let _ = self.0.send(Message::Open(window, focus, None));
    }

    pub(crate) fn open_main(&self, focus: bool, question: Option<u64>) {
        let _ = self.0.send(Message::Open(Window::Main, focus, question));
    }

    pub(crate) fn close(&self, window: Window) {
        let _ = self.0.send(Message::Close(window));
    }

    pub(crate) fn changed(&self) {
        let _ = self.0.send(Message::Changed);
    }
}

enum Out {
    Line(Zeroizing<Vec<u8>>),
    /// Close the program's stdin: it ends.
    End,
}

struct Running {
    out: Sender<Out>,
    proc: Proc,
    start: u64,
}

impl Running {
    fn event(&self, event: Event) {
        if let Ok(line) = agentkeys_channel::line(&event, MAX_FROM_CORE) {
            let _ = self.out.send(Out::Line(line));
        }
    }

    fn end(self) {
        let _ = self.out.send(Out::End);
        std::thread::spawn(move || {
            std::thread::sleep(END_WAIT);
            self.proc.kill();
        });
    }
}

/// When each program crashed lately.
#[derive(Default)]
struct Crashes(VecDeque<Instant>);

impl Crashes {
    fn add(&mut self, now: Instant) {
        self.0.push_back(now);
    }

    fn may_start(&mut self, now: Instant) -> bool {
        while self.0.front().is_some_and(|&t| now - t >= CRASH_TIME) {
            self.0.pop_front();
        }
        self.0.len() < MOST_CRASHES
    }
}

#[derive(Default)]
struct Slot {
    running: Option<Running>,
    crashes: Crashes,
}

/// Own the window programs on a thread that lasts as long as the core: on
/// Linux a child is killed when the thread that started it ends.
pub(crate) fn supervise(core: Arc<Core>, (send, messages): (Sender<Message>, Receiver<Message>)) {
    std::thread::spawn(move || {
        let mut slots: [Slot; 2] = Default::default();
        let mut starts = 0;
        // When the unused question window ends.
        let mut ask_ends: Option<Instant> = None;
        loop {
            let message = match ask_ends {
                None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => messages.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            match message {
                Ok(Message::Open(window, focus, question)) => {
                    let program = program(window);
                    let slot = &mut slots[program as usize];
                    if window == Window::Ask {
                        ask_ends = None;
                    }
                    if slot.running.is_none() {
                        if !slot.crashes.may_start(Instant::now()) {
                            tracing::warn!("{} keeps failing: not started", file_name(program));
                            continue;
                        }
                        starts += 1;
                        match launch(&core, program, starts, send.clone()) {
                            Ok(running) => slot.running = Some(running),
                            Err(e) => {
                                tracing::error!("could not start {}: {e}", file_name(program));
                                slot.crashes.add(Instant::now());
                            }
                        }
                    }
                    if let Some(running) = &slot.running {
                        // The person's click was on the core: let the window
                        // program come to the front.
                        #[cfg(windows)]
                        if focus {
                            running.proc.allow_foreground();
                        }
                        running.event(Event::Open {
                            window,
                            focus,
                            question,
                        });
                    }
                }
                Ok(Message::Close(window)) => {
                    if let Some(running) = &slots[program(window) as usize].running {
                        running.event(Event::Close { window });
                        if window == Window::Ask {
                            ask_ends = Some(Instant::now() + KEEP_ASK);
                        }
                    }
                }
                Ok(Message::Changed) => {
                    for running in slots.iter().filter_map(|s| s.running.as_ref()) {
                        running.event(Event::Changed);
                    }
                }
                Ok(Message::Ended(program, start, failed)) => {
                    let slot = &mut slots[program as usize];
                    // Not one that was told to end.
                    if slot.running.as_ref().is_some_and(|r| r.start == start) {
                        slot.running = None;
                        if failed {
                            tracing::warn!("{} ended unexpectedly", file_name(program));
                            slot.crashes.add(Instant::now());
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    ask_ends = None;
                    if let Some(running) = slots[Program::Ask as usize].running.take() {
                        running.end();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

/// Start `program` from the folder of this program, with its channel.
fn launch(
    core: &Arc<Core>,
    program: Program,
    start: u64,
    ended: Sender<Message>,
) -> std::io::Result<Running> {
    let mut path = std::env::current_exe()?;
    path.set_file_name(format!(
        "{}{}",
        file_name(program),
        std::env::consts::EXE_SUFFIX
    ));
    let child::Child {
        mut input,
        output,
        proc,
    } = child::spawn(&path)?;
    let (out, lines) = channel::<Out>();
    if let Ok(hello) = agentkeys_channel::line(&Event::Hello, MAX_FROM_CORE) {
        let _ = out.send(Out::Line(hello));
    }
    std::thread::spawn(move || {
        while let Ok(Out::Line(line)) = lines.recv() {
            if input.write_all(&line).is_err() {
                return;
            }
        }
    });
    let (core, replies, reading) = (core.clone(), out.clone(), proc.clone());
    std::thread::spawn(move || serve(&core, program, output, &replies, &reading));
    let waiting = proc.clone();
    std::thread::spawn(move || {
        let failed = !waiting.wait();
        let _ = ended.send(Message::Ended(program, start, failed));
    });
    Ok(Running { out, proc, start })
}

/// Do what a window program asks, until it ends.
fn serve(core: &Arc<Core>, program: Program, output: impl Read, out: &Sender<Out>, proc: &Proc) {
    let mut lines = Lines::new(output, MAX_TO_CORE);
    loop {
        let line = match lines.next_line() {
            Ok(Some(line)) => line,
            Err(LineError::TooLong) => {
                tracing::warn!("{} sent too much: ended", file_name(program));
                proc.kill();
                return;
            }
            Ok(None) | Err(_) => return,
        };
        match parse_request(program, &line) {
            Ok((id, command)) => {
                let (core, out) = (core.clone(), out.clone());
                core.runtime.clone().spawn_blocking(move || {
                    reply(&out, id, commands::run(&core, program, command));
                });
            }
            Err(refused) => {
                tracing::warn!("{}: {}", file_name(program), refused.why);
                if let Some(id) = refused.id {
                    reply(out, id, Err(refused.why));
                }
            }
        }
    }
}

fn reply(out: &Sender<Out>, id: u64, result: Result<serde_json::Value, String>) {
    let line = agentkeys_channel::line(&Reply::new(id, result), MAX_FROM_CORE).or_else(|_| {
        let why = Err("The answer is too large".to_string());
        agentkeys_channel::line(&Reply::new(id, why), MAX_FROM_CORE)
    });
    if let Ok(line) = line {
        let _ = out.send(Out::Line(line));
    }
}

/// The one place that tells the tray and the windows of a change, and that
/// shows the question window for each question that wants it and puts it
/// away when none does. A question the agent's terminal is asking does not
/// want it until the terminal turns out unable to answer. With no change it
/// sleeps.
pub(crate) async fn follow_questions(core: Arc<Core>, broker: Arc<Broker>) {
    let mut changed = broker.approvals.subscribe();
    // What the window was last shown for.
    let mut shown: Vec<(u64, u32)> = Vec::new();
    loop {
        let wanted = broker.approvals.popups();
        core.sync_tray();
        core.ui.changed();
        if wanted.iter().any(|w| !shown.contains(w)) {
            // If it cannot be shown, the next new question tries again; the
            // main window lists the question either way.
            core.ui.open(Window::Ask, false);
            shown = wanted;
        } else if wanted.is_empty() && !shown.is_empty() {
            core.ui.close(Window::Ask);
            shown.clear();
        }
        if changed.changed().await.is_err() {
            return;
        }
        tokio::time::sleep(SETTLE).await;
        changed.borrow_and_update();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_keeps_crashing_waits_a_minute() {
        let (mut crashes, start) = (Crashes::default(), Instant::now());
        for second in 0..3 {
            let now = start + Duration::from_secs(second);
            assert!(crashes.may_start(now), "start {second}");
            crashes.add(now);
        }
        assert!(!crashes.may_start(start + Duration::from_secs(59)));
        assert!(crashes.may_start(start + Duration::from_secs(60)));
    }
}
