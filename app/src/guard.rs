//! What other programs can set up so that the web view, and with it the
//! password typed into it, is open to them.
//!
//! Variables are removed at the start, before the web view or a child
//! process reads them. On Windows the same can be set as policy in the
//! registry; then no window is opened at all.

/// Variables that open the web view to another program. `LD_PRELOAD` and
/// `LD_AUDIT` already had their effect on this process; removing them only
/// keeps them from the web view's processes.
fn unwanted(name: &str, windows: bool) -> bool {
    if windows {
        return name.to_ascii_uppercase().starts_with("WEBVIEW2_");
    }
    [
        "WEBKIT_INSPECTOR_SERVER",
        "WEBKIT_INSPECTOR_HTTP_SERVER",
        "GTK_MODULES",
        "GTK3_MODULES",
        "LD_PRELOAD",
        "LD_AUDIT",
    ]
    .contains(&name)
}

/// Call first in `main`, while there is only one thread.
pub fn scrub_environment() {
    let names: Vec<_> = std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|n| n.to_str().is_some_and(|n| unwanted(n, cfg!(windows))))
        .collect();
    for name in names {
        // SAFETY: no other thread exists yet.
        unsafe { std::env::remove_var(name) };
    }
}

/// The app's id in `tauri.conf.json`: a policy may name it too.
#[cfg(windows)]
const IDENTIFIER: &str = "dev.agentkeys.app";

/// Whether a WebView2 policy for this app, or for every app, adds browser
/// arguments or replaces the browser. `exists` looks up one registry value.
#[cfg(any(windows, test))]
fn policy_set(app_names: &[&str], exists: impl Fn(&str, &str) -> bool) -> bool {
    ["AdditionalBrowserArguments", "BrowserExecutableFolder"]
        .iter()
        .any(|policy| {
            let key = format!(r"Software\Policies\Microsoft\Edge\WebView2\{policy}");
            app_names.iter().chain([&"*"]).any(|app| exists(&key, app))
        })
}

/// Why no window may be opened, if that is so.
#[cfg(windows)]
pub fn blocked() -> Option<&'static str> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_ANY, RegGetValueW,
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let exists = |key: &str, value: &str| {
        let (key, value) = (wide(key), wide(value));
        [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
            .into_iter()
            .any(|hive| {
                // SAFETY: both names end in 0; no data is asked for.
                let found = unsafe {
                    RegGetValueW(
                        hive,
                        key.as_ptr(),
                        value.as_ptr(),
                        RRF_RT_ANY,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
                found == 0
            })
    };
    let exe = std::env::current_exe().ok();
    let exe = exe
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("agentkeys.exe");
    policy_set(&[exe, IDENTIFIER], exists).then_some(
        "agentkeys opens no window: a WebView2 policy on this computer changes how its \
         windows run (Software\\Policies\\Microsoft\\Edge\\WebView2), which could expose \
         your password. Remove the policy, then start agentkeys again.",
    )
}

#[cfg(not(windows))]
pub fn blocked() -> Option<&'static str> {
    None
}

/// Say why in the system's own message box, which needs no web view.
pub fn tell(why: &'static str) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (text, title) = (wide(why), wide("agentkeys"));
        // SAFETY: both strings end in 0 and outlive the call.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONWARNING,
            )
        };
    });
    #[cfg(not(windows))]
    let _ = why;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_that_open_the_web_view_are_removed() {
        for name in [
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "webview2_browser_executable_folder",
        ] {
            assert!(unwanted(name, true), "{name}");
        }
        for name in ["WEBKIT_INSPECTOR_SERVER", "GTK_MODULES", "LD_PRELOAD"] {
            assert!(unwanted(name, false), "{name}");
        }
        for name in ["PATH", "HOME", "LD_LIBRARY_PATH"] {
            assert!(!unwanted(name, true) && !unwanted(name, false), "{name}");
        }
    }

    #[test]
    fn a_policy_for_this_app_or_every_app_counts() {
        for app in ["agentkeys.exe", "*"] {
            for policy in ["AdditionalBrowserArguments", "BrowserExecutableFolder"] {
                let found = |key: &str, value: &str| key.ends_with(policy) && value == app;
                assert!(policy_set(&["agentkeys.exe"], found), "{app} {policy}");
            }
        }
        let other = |_: &str, value: &str| value == "other.exe";
        assert!(!policy_set(&["agentkeys.exe"], other));
    }
}
