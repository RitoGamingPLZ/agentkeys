//! The tray icon and its menu, without a web view or GTK: the system's own
//! tray on Windows and macOS, the `StatusNotifierItem` D-Bus service on Linux.

use tokio::runtime::Handle;
use tokio::sync::watch;

/// What the tray shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct State {
    pub(crate) paused: bool,
    /// "Lock now" does something.
    pub(crate) lockable: bool,
    pub(crate) tip: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Action {
    Open,
    Lock,
    Pause,
    Quit,
}

const OPEN: &str = "Open agentkeys";
const LOCK: &str = "Lock now";
const PAUSE: &str = "Pause all agents";
const QUIT: &str = "Quit (agents lose access)";

/// The icon as width, height and RGBA bytes.
fn icon() -> (u32, u32, Vec<u8>) {
    let png = std::io::Cursor::new(include_bytes!("../icons/32x32.png"));
    let mut reader = png::Decoder::new(png)
        .read_info()
        .expect("the icon is a PNG");
    let mut pixels = vec![0; reader.output_buffer_size().expect("the icon is small")];
    let info = reader.next_frame(&mut pixels).expect("the icon is a PNG");
    assert_eq!(info.color_type, png::ColorType::Rgba);
    (info.width, info.height, pixels)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Action, Handle, LOCK, OPEN, PAUSE, QUIT, State, icon, watch};
    use ksni::TrayMethods;
    use ksni::menu::{CheckmarkItem, StandardItem};
    use std::sync::Arc;

    struct Tray {
        state: State,
        act: Arc<dyn Fn(Action) + Send + Sync>,
        icon: ksni::Icon,
    }

    impl Tray {
        fn item(label: &str, enabled: bool, action: Action) -> ksni::MenuItem<Self> {
            StandardItem {
                label: label.into(),
                enabled,
                activate: Box::new(move |t: &mut Self| (t.act)(action)),
                ..Default::default()
            }
            .into()
        }
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "agentkeys".into()
        }

        fn title(&self) -> String {
            "agentkeys".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            vec![self.icon.clone()]
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: self.state.tip.clone(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            (self.act)(Action::Open);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            vec![
                Self::item(OPEN, true, Action::Open),
                Self::item(LOCK, self.state.lockable, Action::Lock),
                CheckmarkItem {
                    label: PAUSE.into(),
                    checked: self.state.paused,
                    activate: Box::new(|t: &mut Self| (t.act)(Action::Pause)),
                    ..Default::default()
                }
                .into(),
                ksni::MenuItem::Separator,
                Self::item(QUIT, true, Action::Quit),
            ]
        }
    }

    /// With no tray on this desktop the app still works: starting it again
    /// opens the window.
    pub(crate) fn run(
        runtime: &Handle,
        mut state: watch::Receiver<State>,
        act: impl Fn(Action) + Send + Sync + 'static,
    ) {
        let (width, height, mut data) = icon();
        // ARGB.
        data.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p.rotate_right(1));
        let tray = Tray {
            state: state.borrow_and_update().clone(),
            act: Arc::new(act),
            icon: ksni::Icon {
                width: i32::try_from(width).expect("the icon is small"),
                height: i32::try_from(height).expect("the icon is small"),
                data,
            },
        };
        runtime.block_on(async {
            // Also when the tray host comes only later.
            match tray.assume_sni_available(true).spawn().await {
                Ok(handle) => {
                    while state.changed().await.is_ok() {
                        let now = state.borrow_and_update().clone();
                        handle.update(|t| t.state = now).await;
                    }
                }
                Err(e) => tracing::warn!("no tray icon: {e}"),
            }
            std::future::pending::<()>().await;
        });
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::run;

#[cfg(any(windows, target_os = "macos"))]
mod native {
    use super::{Action, LOCK, OPEN, PAUSE, QUIT, State, icon};
    use std::sync::Arc;
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    pub(crate) struct Tray {
        icon: TrayIcon,
        pause: CheckMenuItem,
        lock: MenuItem,
    }

    impl Tray {
        pub(crate) fn new(
            state: &State,
            act: impl Fn(Action) + Clone + Send + Sync + 'static,
        ) -> Self {
            let open = MenuItem::with_id("open", OPEN, true, None);
            let lock = MenuItem::with_id("lock", LOCK, state.lockable, None);
            let pause = CheckMenuItem::with_id("pause", PAUSE, true, state.paused, None);
            let quit = MenuItem::with_id("quit", QUIT, true, None);
            let line = PredefinedMenuItem::separator();
            let menu = Menu::with_items(&[&open, &lock, &pause, &line, &quit])
                .expect("the tray menu can be made");
            let clicked = act.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
                clicked(match e.id().as_ref() {
                    "open" => Action::Open,
                    "lock" => Action::Lock,
                    "pause" => Action::Pause,
                    "quit" => Action::Quit,
                    _ => return,
                });
            })));
            TrayIconEvent::set_event_handler(Some(move |e| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = e
                {
                    act(Action::Open);
                }
            }));
            let (width, height, pixels) = icon();
            let icon = TrayIconBuilder::new()
                .with_icon(Icon::from_rgba(pixels, width, height).expect("the icon fits"))
                .with_tooltip(&state.tip)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()
                .expect("the tray icon can be made");
            Self { icon, pause, lock }
        }

        pub(crate) fn show(&self, state: &State) {
            self.pause.set_checked(state.paused);
            self.lock.set_enabled(state.lockable);
            let _ = self.icon.set_tooltip(Some(&state.tip));
        }
    }
}

/// The Win32 message loop of the main thread.
#[cfg(windows)]
pub(crate) fn run(
    runtime: &Handle,
    mut state: watch::Receiver<State>,
    act: impl Fn(Action) + Clone + Send + Sync + 'static,
) {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, PostQuitMessage, PostThreadMessageW, TranslateMessage,
        WM_APP,
    };
    let act = move |action| match action {
        // Leave the loop, so that the icon is removed.
        // SAFETY: called from this thread's own messages.
        Action::Quit => unsafe { PostQuitMessage(0) },
        other => act(other),
    };
    let tray = native::Tray::new(&state.borrow_and_update(), act);
    // SAFETY: no arguments.
    let thread = unsafe { GetCurrentThreadId() };
    let mut waker = state.clone();
    runtime.spawn(async move {
        while waker.changed().await.is_ok() {
            // SAFETY: a plain message to our own main thread.
            unsafe { PostThreadMessageW(thread, WM_APP, 0, 0) };
        }
    });
    // SAFETY: a zeroed MSG is valid; the loop owns it.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&raw mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
            // After any message: an open menu drops the one sent above.
            if state.has_changed().unwrap_or(false) {
                tray.show(&state.borrow_and_update());
            }
        }
    }
}

/// The application's run loop on the main thread, without a dock icon.
#[cfg(target_os = "macos")]
pub(crate) fn run(
    runtime: &Handle,
    mut state: watch::Receiver<State>,
    act: impl Fn(Action) + Clone + Send + Sync + 'static,
) {
    use dispatch2::DispatchQueue;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use std::cell::RefCell;
    thread_local!(static TRAY: RefCell<Option<native::Tray>> = const { RefCell::new(None) });

    let main = MainThreadMarker::new().expect("the tray runs on the main thread");
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let first = state.borrow_and_update().clone();
    // Once the loop runs.
    DispatchQueue::main().exec_async(move || {
        TRAY.set(Some(native::Tray::new(&first, act)));
    });
    runtime.spawn(async move {
        while state.changed().await.is_ok() {
            let now = state.borrow_and_update().clone();
            DispatchQueue::main().exec_async(move || {
                TRAY.with_borrow(|tray| {
                    if let Some(tray) = tray {
                        tray.show(&now);
                    }
                });
            });
        }
    });
    app.run();
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_icon_is_read() {
        let (width, height, pixels) = super::icon();
        assert_eq!((width, height, pixels.len()), (32, 32, 4096));
    }
}
