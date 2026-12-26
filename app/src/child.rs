//! Start a window program: by its full path, with an environment of only
//! what its window needs, and with no handle but its own three.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;

pub struct Child {
    pub input: Box<dyn Write + Send>,
    pub output: Box<dyn Read + Send>,
    pub proc: Proc,
}

/// The only variables a window program gets. Those that open a web view to
/// other programs (`guard.rs`) are not among them.
#[cfg(target_os = "linux")]
const PASSED: &[&str] = &[
    "HOME",
    "USER",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "LC_NUMERIC",
    "LC_TIME",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "XDG_DATA_DIRS",
    "XDG_DATA_HOME",
    "XDG_CONFIG_DIRS",
    "XDG_CONFIG_HOME",
    "XCURSOR_THEME",
    "XCURSOR_SIZE",
    "XMODIFIERS",
    "DBUS_SESSION_BUS_ADDRESS",
    "AT_SPI_BUS_ADDRESS",
    "NO_AT_BRIDGE",
    "GDK_BACKEND",
    "GDK_SCALE",
    "GDK_DPI_SCALE",
    "GTK_THEME",
    "GTK_IM_MODULE",
    // Set by people whose graphics driver and WebKit do not agree.
    "WEBKIT_DISABLE_DMABUF_RENDERER",
    "WEBKIT_DISABLE_COMPOSITING_MODE",
    "LIBGL_ALWAYS_SOFTWARE",
];

#[cfg(target_os = "macos")]
const PASSED: &[&str] = &[
    "HOME",
    "USER",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "__CF_USER_TEXT_ENCODING",
];

/// `SystemRoot` and `windir` come from the OS itself, see [`environment`].
#[cfg(windows)]
const PASSED: &[&str] = &[
    "SystemDrive",
    "TEMP",
    "TMP",
    "APPDATA",
    "LOCALAPPDATA",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "USERNAME",
    "COMPUTERNAME",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "SESSIONNAME",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
];

/// Lists of folders an AppImage sets so that its own libraries are found.
#[cfg(target_os = "linux")]
const APPIMAGE: &[&str] = &[
    "LD_LIBRARY_PATH",
    "GTK_PATH",
    "GTK_EXE_PREFIX",
    "GTK_DATA_PREFIX",
    "GTK_IM_MODULE_FILE",
    "GDK_PIXBUF_MODULE_FILE",
    "GIO_MODULE_DIR",
    "GIO_EXTRA_MODULES",
    "GSETTINGS_SCHEMA_DIR",
];

fn environment(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<(OsString, OsString)> {
    let passed = |name: &OsString| {
        name.to_str().is_some_and(|n| {
            PASSED
                .iter()
                .any(|p| *p == n || (cfg!(windows) && p.eq_ignore_ascii_case(n)))
        })
    };
    let mut kept: Vec<_> = vars.filter(|(name, _)| passed(name)).collect();
    #[cfg(unix)]
    kept.push(("PATH".into(), "/usr/bin:/bin".into()));
    #[cfg(windows)]
    if let (Some(windows), Some(system)) = (
        mcp_warden::osenv::windows_dir(),
        mcp_warden::osenv::system_dir(),
    ) {
        kept.push(("SystemRoot".into(), windows.clone().into()));
        kept.push(("windir".into(), windows.into()));
        kept.push(("PATH".into(), system.into()));
    }
    kept
}

/// The folder of the AppImage this program runs from, found from where the
/// program is, not from the environment.
#[cfg(target_os = "linux")]
fn app_dir(exe: &Path) -> Option<&Path> {
    let bin = exe.parent()?;
    let dir = bin.parent()?.parent()?;
    (bin.ends_with("usr/bin") && dir.join("AppRun").exists()).then_some(dir)
}

/// The entries of `vars` for an AppImage, only those inside it.
#[cfg(target_os = "linux")]
fn inside(
    dir: &Path,
    vars: impl Iterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    vars.filter(|(name, _)| name.to_str().is_some_and(|n| APPIMAGE.contains(&n)))
        .filter_map(|(name, value)| {
            let ours: Vec<_> = std::env::split_paths(&value)
                .filter(|p| p.starts_with(dir))
                .collect();
            let value = std::env::join_paths(&ours).ok()?;
            (!ours.is_empty()).then_some((name, value))
        })
        .collect()
}

#[cfg(unix)]
pub use unix::{Proc, spawn};
#[cfg(windows)]
pub use win::{Proc, spawn};

#[cfg(unix)]
mod unix {
    use super::*;
    use shared_child::SharedChild;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    #[derive(Clone)]
    pub struct Proc(Arc<SharedChild>);

    impl Proc {
        /// `true`: it ended by itself and well.
        pub fn wait(&self) -> bool {
            self.0.wait().is_ok_and(|status| status.success())
        }

        pub fn kill(&self) {
            let _ = self.0.kill();
        }
    }

    pub fn spawn(path: &Path) -> io::Result<Child> {
        let mut command = Command::new(path);
        command
            .env_clear()
            .envs(environment(std::env::vars_os()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        #[cfg(target_os = "linux")]
        match app_dir(path) {
            // An AppImage's web view is found from where it was started.
            Some(dir) => {
                command.envs(inside(dir, std::env::vars_os()));
            }
            None => {
                command.current_dir(path.parent().unwrap_or(Path::new("/")));
            }
        }
        #[cfg(target_os = "linux")]
        let parent = std::process::id();
        // SAFETY: only system calls, which are safe between fork and exec.
        unsafe {
            command.pre_exec(move || {
                // What this process inherited itself is not passed on.
                for fd in 3..4096 {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                // Gone when the core is gone, also if it does not read the
                // end of its pipe.
                #[cfg(target_os = "linux")]
                {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                    if libc::getppid() as u32 != parent {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
                }
                Ok(())
            });
        }
        let child = SharedChild::spawn(&mut command)?;
        let piped = || io::Error::other("no pipe");
        Ok(Child {
            input: Box::new(child.take_stdin().ok_or_else(piped)?),
            output: Box::new(child.take_stdout().ok_or_else(piped)?),
            proc: Proc(Arc::new(child)),
        })
    }
}

/// Windows passes every inheritable handle to a child unless it is given the
/// list of them, which the standard library cannot do yet.
#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::System::Threading::{
        CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, GetProcessId, INFINITE,
        InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
        STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
        WaitForSingleObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

    #[derive(Clone)]
    pub struct Proc(Arc<OwnedHandle>);

    impl Proc {
        fn handle(&self) -> HANDLE {
            self.0.as_raw_handle()
        }

        /// `true`: it ended by itself and well.
        pub fn wait(&self) -> bool {
            let mut code = 1;
            // SAFETY: the handle is open as long as `self`.
            unsafe {
                WaitForSingleObject(self.handle(), INFINITE);
                GetExitCodeProcess(self.handle(), &mut code) != 0 && code == 0
            }
        }

        pub fn kill(&self) {
            // SAFETY: the handle is open as long as `self`.
            unsafe { TerminateProcess(self.handle(), 1) };
        }

        pub fn allow_foreground(&self) {
            // SAFETY: the handle is open as long as `self`.
            unsafe { AllowSetForegroundWindow(GetProcessId(self.handle())) };
        }
    }

    fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain([0]).collect()
    }

    fn check(ok: i32) -> io::Result<()> {
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn spawn(path: &Path) -> io::Result<Child> {
        let (child_in, input) = io::pipe()?;
        let (output, child_out) = io::pipe()?;
        // Kept when the core has one, as when a test reads what it says.
        let error = io::stderr().as_handle().try_clone_to_owned().ok();
        let mut handles: Vec<HANDLE> = vec![child_in.as_raw_handle(), child_out.as_raw_handle()];
        handles.extend(error.as_ref().map(|e| e.as_raw_handle()));
        for &handle in &handles {
            // SAFETY: our own open handle. Only this thread starts processes,
            // so no other child can get it meanwhile.
            check(unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
            })?;
        }

        let mut size = 0;
        // SAFETY: asks for the size of a list of one attribute.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        // In words, for the alignment.
        let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = list.as_mut_ptr().cast();
        // SAFETY: `list` has the size asked for above.
        check(unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) })?;

        let program = wide(path);
        let mut command = wide(format!("\"{}\"", path.display()));
        let mut environment = environment(std::env::vars_os());
        environment.sort_by_key(|(name, _)| name.to_ascii_uppercase());
        let mut block: Vec<u16> = Vec::new();
        for (name, value) in environment {
            block.extend(name.encode_wide());
            block.push('=' as u16);
            block.extend(value.encode_wide());
            block.push(0);
        }
        block.push(0);
        let folder = path.parent().map(wide);

        // SAFETY: plain C structs, for which zero is a valid value.
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        let mut made: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = child_in.as_raw_handle();
        startup.StartupInfo.hStdOutput = child_out.as_raw_handle();
        startup.StartupInfo.hStdError = error.as_ref().map_or(null_mut(), |e| e.as_raw_handle());
        startup.lpAttributeList = list;

        // SAFETY: every pointer is to a live buffer, each string ends in 0,
        // and `handles` outlives the list that points to it.
        let started = unsafe {
            check(UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                handles.len() * size_of::<HANDLE>(),
                null_mut(),
                null(),
            ))
            .and_then(|()| {
                check(CreateProcessW(
                    program.as_ptr(),
                    command.as_mut_ptr(),
                    null(),
                    null(),
                    1,
                    EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                    block.as_ptr().cast(),
                    folder.as_ref().map_or(null(), |f| f.as_ptr()),
                    &startup.StartupInfo,
                    &mut made,
                ))
            })
        };
        // SAFETY: the list was set up above.
        unsafe { DeleteProcThreadAttributeList(list) };
        started?;
        // SAFETY: both handles are new and ours alone.
        let (process, _thread) = unsafe {
            (
                OwnedHandle::from_raw_handle(made.hProcess),
                OwnedHandle::from_raw_handle(made.hThread),
            )
        };
        Ok(Child {
            input: Box::new(input),
            output: Box::new(output),
            proc: Proc(Arc::new(process)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that copies its stdin to its stdout and ends with it.
    #[cfg(unix)]
    const ECHO: &str = "/bin/cat";
    #[cfg(windows)]
    const ECHO: &str = r"C:\Windows\System32\sort.exe";

    #[test]
    fn a_child_ends_when_its_stdin_is_closed() {
        let Child {
            mut input,
            mut output,
            proc,
        } = spawn(Path::new(ECHO)).unwrap();
        input.write_all(b"hello\n").unwrap();
        drop(input);
        let mut said = String::new();
        output.read_to_string(&mut said).unwrap();
        assert_eq!(said.trim_end(), "hello");
        assert!(proc.wait());
    }

    #[test]
    fn a_killed_child_counts_as_failed() {
        let child = spawn(Path::new(ECHO)).unwrap();
        child.proc.kill();
        assert!(!child.proc.wait());
        // Again does nothing.
        child.proc.kill();
    }

    #[test]
    fn only_listed_variables_are_passed() {
        let given = [
            "HOME",
            "TEMP",
            "LD_PRELOAD",
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        ];
        let vars = given
            .iter()
            .map(|n| (OsString::from(n), OsString::from("x")));
        let kept: Vec<_> = environment(vars).into_iter().map(|(n, _)| n).collect();
        assert!(!kept.iter().any(|n| n == "LD_PRELOAD"));
        assert!(
            !kept
                .iter()
                .any(|n| n.to_string_lossy().starts_with("WEBVIEW2"))
        );
        let home = if cfg!(windows) { "TEMP" } else { "HOME" };
        assert!(kept.iter().any(|n| n == home), "{kept:?}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_appimage_passes_only_its_own_folders() {
        let dir = Path::new("/tmp/.mount_x");
        let vars = [
            ("LD_LIBRARY_PATH", "/tmp/evil:/tmp/.mount_x/usr/lib"),
            ("GTK_PATH", "/tmp/evil"),
            ("OTHER", "/tmp/.mount_x/a"),
        ];
        let kept = inside(dir, vars.iter().map(|(n, v)| ((*n).into(), (*v).into())));
        assert_eq!(
            kept,
            [("LD_LIBRARY_PATH".into(), "/tmp/.mount_x/usr/lib".into())]
        );
    }
}
