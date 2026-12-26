//! Cầu nối giữa giao diện (`ui/`) và lõi `tivi-core`. Mỗi lệnh ứng với một `call(...)` trong app.js.

use tauri::{Manager, State};
use tivi_core::{App, Found, Remote, Result, View};

#[tauri::command]
async fn list(remote: State<'_, Remote>) -> Result<Vec<View>> {
    Ok(remote.list().await)
}

#[tauri::command]
async fn key(remote: State<'_, Remote>, id: String, key: String) -> Result<()> {
    remote.key(&id, &key).await
}

#[tauri::command]
async fn power(remote: State<'_, Remote>, id: String) -> Result<&'static str> {
    remote.power(&id).await
}

#[tauri::command]
async fn apps(remote: State<'_, Remote>, id: String) -> Result<Vec<App>> {
    remote.apps(&id).await
}

#[tauri::command]
async fn launch(remote: State<'_, Remote>, id: String, app: String) -> Result<()> {
    remote.launch(&id, &app).await
}

#[tauri::command]
async fn inputs(remote: State<'_, Remote>, id: String) -> Result<Vec<App>> {
    remote.inputs(&id).await
}

#[tauri::command]
async fn switch_input(remote: State<'_, Remote>, id: String, input: String) -> Result<()> {
    remote.switch_input(&id, &input).await
}

#[tauri::command]
async fn send_text(remote: State<'_, Remote>, id: String, text: String) -> Result<()> {
    remote.send_text(&id, &text).await
}

#[tauri::command]
async fn add_app(remote: State<'_, Remote>, id: String, app: String, name: String) -> Result<()> {
    remote.add_app(&id, &app, &name)
}

#[tauri::command]
async fn remove_app(remote: State<'_, Remote>, id: String, app: String) -> Result<()> {
    remote.remove_app(&id, &app)
}

#[tauri::command]
async fn scan(remote: State<'_, Remote>) -> Result<Found> {
    remote.scan().await
}

#[tauri::command]
async fn add_ip(remote: State<'_, Remote>, ip: String) -> Result<Found> {
    remote.add_ip(&ip).await
}

#[tauri::command]
async fn rename(remote: State<'_, Remote>, id: String, name: String) -> Result<()> {
    remote.rename(&id, &name)
}

#[tauri::command]
async fn remove(remote: State<'_, Remote>, id: String) -> Result<()> {
    remote.remove(&id)
}

#[tauri::command]
async fn reset(remote: State<'_, Remote>) -> Result<()> {
    remote.reset();
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // REMOTE_TIVI_FILE: chạy thử với tivi giả lập, không đụng danh sách thật
            let path = match std::env::var_os("REMOTE_TIVI_FILE") {
                Some(p) if cfg!(debug_assertions) => p.into(),
                _ => app.path().app_data_dir()?.join("tivi.json"),
            };
            app.manage(Remote::open(path)?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list,
            key,
            power,
            apps,
            launch,
            inputs,
            switch_input,
            send_text,
            add_app,
            remove_app,
            scan,
            add_ip,
            rename,
            remove,
            reset
        ])
        .run(tauri::generate_context!())
        .expect("không khởi động được app");
}
