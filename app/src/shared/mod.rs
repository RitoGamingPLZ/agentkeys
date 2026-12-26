//! What both window programs do alike: how text from an agent is shown, when
//! "allow" works, wiping memory and the system's fonts.

pub mod gate;
pub mod text;
pub mod wipe;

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
