fn main() {
    // The page may call only the commands named here, and only those its
    // capability allows (capabilities/window.json).
    let commands = tauri_build::AppManifest::new().commands(&["connect_hepatis"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands))
        .expect("the Tauri configuration is valid");
}
