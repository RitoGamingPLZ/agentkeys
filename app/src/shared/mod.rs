//! What both window programs do alike: how text from an agent is shown, when
//! "allow" works, wiping memory and the system's fonts.

pub(crate) mod gate;
pub(crate) mod text;
pub(crate) mod wipe;

use slint::winit_030::winit;

/// Put the window in the middle of its screen.
#[expect(clippy::cast_possible_wrap, reason = "half a screen fits in an i32")]
pub(crate) fn center(window: &winit::window::Window) {
    let Some(monitor) = window
        .current_monitor()
        .or_else(|| window.available_monitors().next())
    else {
        return;
    };
    let (screen, at, size) = (monitor.size(), monitor.position(), window.outer_size());
    window.set_outer_position(winit::dpi::PhysicalPosition::new(
        at.x + (screen.width.saturating_sub(size.width) / 2) as i32,
        at.y + (screen.height.saturating_sub(size.height) / 2) as i32,
    ));
}

/// The name of a monospace font of this system. Slint takes no generic
/// "monospace".
pub(crate) fn mono_family() -> &'static str {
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
