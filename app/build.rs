fn main() {
    // The screens of the question window.
    let ask = "ask-ui/ask.slint";
    if std::path::Path::new(ask).exists() {
        let style = slint_build::CompilerConfiguration::new().with_style("fluent".into());
        slint_build::compile_with_config(ask, style).expect("ask-ui/ask.slint does not compile");
    }
    println!("cargo::rerun-if-changed=ask-ui");
    tauri_build::build();
}
