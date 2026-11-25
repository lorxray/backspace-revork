fn main() {
    let manifest =
        tauri_build::AppManifest::new().commands(&["saved_instance", "connect_instance"]);
    let attributes = tauri_build::Attributes::new().app_manifest(manifest);
    tauri_build::try_build(attributes).expect("could not prepare the Backspace Tauri build");
}
