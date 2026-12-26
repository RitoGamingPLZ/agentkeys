fn main() {
    // The screens. The tests find things on them by the names in the debug
    // information, which the release does without.
    let debug = std::env::var("PROFILE").is_ok_and(|p| p != "release");
    for (screen, name) in [("slint/ask.slint", "ASK"), ("slint/main.slint", "MAIN")] {
        let style = slint_build::CompilerConfiguration::new()
            .with_style("fluent".into())
            .with_edition((1, 19))
            .with_debug_info(debug);
        let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"))
            .join(format!("{}.rs", name.to_lowercase()));
        slint_build::compile_with_output_path(screen, &out, style)
            .unwrap_or_else(|e| panic!("{screen} does not compile: {e}"));
        println!("cargo::rustc-env=SLINT_{name}={}", out.display());
    }
    println!("cargo::rerun-if-changed=slint");
    windows_resources();
}

/// The icon, the version and the manifest of each Windows program: without
/// the manifest there are no common controls 6 and no sharp text on a
/// second screen.
fn windows_resources() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let env = |name: &str| std::env::var(name).expect(name);
    // A path in a resource script takes forward slashes.
    let app = env("CARGO_MANIFEST_DIR").replace('\\', "/");
    let version = env("CARGO_PKG_VERSION");
    let numbers = format!(
        "{},{},{},0",
        env("CARGO_PKG_VERSION_MAJOR"),
        env("CARGO_PKG_VERSION_MINOR"),
        env("CARGO_PKG_VERSION_PATCH")
    );
    let script = format!(
        r#"32512 ICON "{app}/icons/icon.ico"
1 24 "{app}/windows.manifest"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "agentkeys"
      VALUE "FileDescription", "agentkeys"
      VALUE "FileVersion", "{version}"
      VALUE "ProductName", "agentkeys"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    );
    let path = std::path::Path::new(&env("OUT_DIR")).join("agentkeys.rc");
    std::fs::write(&path, script).expect("the resource script is written");
    embed_resource::compile(path, embed_resource::NONE)
        .manifest_required()
        .expect("the Windows resources are built");
    println!("cargo::rerun-if-changed=icons/icon.ico");
    println!("cargo::rerun-if-changed=windows.manifest");
}
