fn main() {
    // No commands: only Rust talks to this plugin, never the web page.
    tauri_plugin::Builder::new(&[]).android_path("android").build();
}
