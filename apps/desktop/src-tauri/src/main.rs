#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

fn main() {
    let _application_name = buro_core::APP_NAME;

    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("failed to run BURO AI desktop application");
}
