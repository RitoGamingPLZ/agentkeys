//! The window program without the core.

use std::process::{Command, Stdio};

#[test]
fn started_by_anyone_else_it_says_so_and_ends() {
    for program in [
        env!("CARGO_BIN_EXE_agentkeys-window"),
        env!("CARGO_BIN_EXE_agentkeys-ask"),
    ] {
        let out = Command::new(program).stdin(Stdio::null()).output().unwrap();
        assert!(!out.status.success(), "{program}");
        // Release builds on Windows have no console to write to.
        if !cfg!(all(windows, not(debug_assertions))) {
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(
                said.contains("Start agentkeys instead"),
                "{program}: {said}"
            );
        }
    }
}
