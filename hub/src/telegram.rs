//! Gửi thông báo cảnh báo tức thì qua Telegram Bot API (100% Rust, dùng rustls).

use std::time::Duration;

use serde_json::json;

pub fn client() -> reqwest::Client {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .connect_timeout(Duration::from_secs(4))
        .user_agent("Kit-SmartTV/0.2")
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

pub async fn send(http: &reqwest::Client, bot_token: &str, chat_id: &str, text: &str) -> Result<(), String> {
    let token = bot_token.trim();
    let chat = chat_id.trim();
    if token.is_empty() || chat.is_empty() {
        return Err("Chưa cấu hình Telegram Bot Token hoặc Chat ID.".into());
    }
    let url = format!("https://api.telegram.org/bot{token}/sendMessage");
    let res = http
        .post(url)
        .json(&json!({
            "chat_id": chat,
            "text": text,
            "disable_web_page_preview": true
        }))
        .send()
        .await
        .map_err(|e| format!("Không gửi được Telegram: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("Telegram từ chối (HTTP {}). Kiểm tra Bot Token và Chat ID.", res.status().as_u16()));
    }
    Ok(())
}
