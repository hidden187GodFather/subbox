// Subbox Android — точка входа для desktop-сборки (не mobile).
// Для APK сборки используется `cargo tauri android build`.

fn main() {
    subbox_android_lib::run()
}
