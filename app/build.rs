fn main() {
    // The screens. The tests find things on them by the names in the debug
    // information, which the release does without.
    let debug = std::env::var("PROFILE").is_ok_and(|p| p != "release");
    for (screen, name) in [("slint/ask.slint", "ASK"), ("slint/main.slint", "MAIN")] {
        let style = slint_build::CompilerConfiguration::new()
            .with_style("fluent".into())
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

fn windows_resources() {}
