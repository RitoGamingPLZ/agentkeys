//! What winit has no setting for.

use slint::winit_030::winit;

/// The attributes of the window, before it is made.
pub fn attributes(a: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    use winit::window::{WindowButtons, WindowLevel};
    let a = a
        .with_active(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_enabled_buttons(WindowButtons::CLOSE);
    #[cfg(target_os = "linux")]
    let a = {
        use winit::platform::x11::{WindowAttributesExtX11, WindowType};
        a.with_x11_window_type(vec![WindowType::Utility])
    };
    a
}

/// Between making and showing the window: it must not take the keyboard when
/// it appears, and X11 is told to show it on all workspaces.
#[cfg(target_os = "linux")]
pub fn before_shown(window: &winit::window::Window) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    let id = match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Xlib(h)) => h.window as u32,
        Ok(RawWindowHandle::Xcb(h)) => h.window.get(),
        // Wayland: the compositor decides.
        _ => return,
    };
    let set = || -> Option<()> {
        let (conn, _) = x11rb::connect(None).ok()?;
        for (name, value) in [
            // No one asked for this window: a window manager does not focus it.
            (&b"_NET_WM_USER_TIME"[..], 0),
            (b"_NET_WM_DESKTOP", u32::MAX),
        ] {
            let atom = conn.intern_atom(false, name).ok()?.reply().ok()?.atom;
            conn.change_property32(PropMode::REPLACE, id, atom, AtomEnum::CARDINAL, &[value])
                .ok()?;
        }
        conn.flush().ok()?;
        // A round trip, so that it is there before the window is shown.
        conn.get_input_focus().ok()?.reply().ok()?;
        Some(())
    };
    set();
}

#[cfg(not(target_os = "linux"))]
pub fn before_shown(_: &winit::window::Window) {}

/// The window is on screen: ask for what a window manager ignores before.
pub fn shown(window: &winit::window::Window) {
    use winit::window::{UserAttentionType, WindowLevel};
    window.set_window_level(WindowLevel::Normal);
    window.set_window_level(WindowLevel::AlwaysOnTop);
    window.request_user_attention(Some(UserAttentionType::Informational));
}

/// macOS: no Dock icon, and the app in front keeps the keyboard.
pub fn event_loop(builder: slint::BackendSelector) -> slint::BackendSelector {
    #[cfg(target_os = "macos")]
    let builder = {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        let mut events = winit::event_loop::EventLoop::with_user_event();
        events
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(false);
        builder.with_winit_event_loop_builder(events)
    };
    builder
}

/// The name of a monospace font of this system. Slint takes no generic
/// "monospace".
pub fn mono_family() -> &'static str {
    if cfg!(windows) {
        return "Consolas";
    }
    if cfg!(target_os = "macos") {
        return "Menlo";
    }
    [
        ("DejaVu Sans Mono", "truetype/dejavu/DejaVuSansMono.ttf"),
        ("DejaVu Sans Mono", "TTF/DejaVuSansMono.ttf"),
        (
            "DejaVu Sans Mono",
            "dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
        ),
        (
            "Liberation Mono",
            "truetype/liberation/LiberationMono-Regular.ttf",
        ),
        (
            "Liberation Mono",
            "truetype/liberation2/LiberationMono-Regular.ttf",
        ),
        ("Liberation Mono", "liberation/LiberationMono-Regular.ttf"),
        (
            "Liberation Mono",
            "liberation-mono/LiberationMono-Regular.ttf",
        ),
        ("Noto Sans Mono", "truetype/noto/NotoSansMono-Regular.ttf"),
        ("Noto Sans Mono", "noto/NotoSansMono-Regular.ttf"),
        ("Ubuntu Mono", "truetype/ubuntu/UbuntuMono-R.ttf"),
    ]
    .iter()
    .find(|(_, file)| std::path::Path::new("/usr/share/fonts").join(file).exists())
    .map_or("DejaVu Sans Mono", |(name, _)| name)
}
