//! Ứng dụng gốc (Android .apk / Windows .exe / Linux / macOS) viết 100% bằng Rust + Tauri v2.
//! Nhúng trực tiếp bộ trung tâm `remote-tivi-hub` chạy ngầm cổng 8770 để TV mở màn hình khóa `/tv/<id>`
//! và Kênh sạch `/kidtv/<id>`, đồng thời phục vụ web cho các điện thoại khác trong LAN.

use std::sync::Arc;

use remote_tivi_hub::{serve, Hub};
use serde_json::Value;
use tauri::{Manager, State};
use tivi_core::{Remote, Result};

const HUB_PORT: u16 = 8770;

#[tauri::command]
async fn hub_call(hub: State<'_, Arc<Hub>>, command: String, args: Value) -> Result<Value> {
    hub.invoke(&command, args).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let dir = match std::env::var_os("REMOTE_TIVI_DIR") {
                Some(p) if cfg!(debug_assertions) => p.into(),
                _ => app.path().app_data_dir()?,
            };
            std::fs::create_dir_all(&dir)?;
            let remote = Remote::open(dir.join("tivi.json")).map_err(std::io::Error::other)?;
            let hub = Arc::new(Hub::open(&dir, remote).map_err(std::io::Error::other)?);
            let bg = hub.clone();
            tauri::async_runtime::spawn(async move {
                if let Some(ip) = tivi_core::local_ip().await {
                    bg.set_public_url(format!("http://{ip}:{HUB_PORT}"));
                }
                if let Ok(listener) = tokio::net::TcpListener::bind(("0.0.0.0", HUB_PORT)).await {
                    let _ = serve(listener, bg).await;
                }
            });
            app.manage(hub);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![hub_call])
        .run(tauri::generate_context!())
        .expect("không khởi động được app");
}
