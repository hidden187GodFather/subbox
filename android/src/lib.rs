// Subbox Android — Tauri 2 Mobile shell.
// WebView грузит web-server из dc-eu. Весь UI — SSR HTML от axum.
// Rust-сторона минимальна: инициализация WebView + проброс deep links.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Если понадобятся команды JS→Rust — регистрировать через:
//   #[tauri::command]
//   fn my_cmd() -> String { ... }
//   .invoke_handler(tauri::generate_handler![my_cmd])

pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
