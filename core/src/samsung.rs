//! Samsung Tizen: REST cổng 8001, WebSocket TLS cổng 8002.

use std::net::Ipv4Addr;
use std::time::Duration;

use base64::prelude::{Engine, BASE64_STANDARD};
use reqwest::Client;
use serde_json::{json, Value};
use tokio::time::{timeout_at, Instant};

use crate::ws::Socket;
use crate::{clean_name, net, new_id, App, Brand, Conn, Fail, Opened, Ports, Result, Tv, NOT_ALLOWED, NOT_FOUND};

/// Tên hiện trên tivi khi hỏi Cho phép. Token gắn với tên này, đổi tên là phải ghép nối lại.
const CLIENT_NAME: &str = "Remote Tivi";

pub const KEYS: &[(&str, &str)] = &[
    ("up", "KEY_UP"),
    ("down", "KEY_DOWN"),
    ("left", "KEY_LEFT"),
    ("right", "KEY_RIGHT"),
    ("ok", "KEY_ENTER"),
    ("back", "KEY_RETURN"),
    ("home", "KEY_HOME"),
    ("menu", "KEY_MENU"),
    ("volup", "KEY_VOLUP"),
    ("voldown", "KEY_VOLDOWN"),
    ("mute", "KEY_MUTE"),
    ("chup", "KEY_CHUP"),
    ("chdown", "KEY_CHDOWN"),
    ("source", "KEY_SOURCE"),
    ("rewind", "KEY_REWIND"),
    ("play", "KEY_PLAY"),
    ("pause", "KEY_PAUSE"),
    ("ff", "KEY_FF"),
];

/// Firmware mới không trả danh sách ứng dụng, nên hỏi từng mã đã biết.
const KNOWN_APPS: &[(&str, &str)] = &[
    ("111299001912", "YouTube"),
    ("3201907018807", "Netflix"),
    ("3201606009684", "Spotify"),
    ("3202010022079", "Trình duyệt"),
    ("Vilas625TV.Show", "VILAS 625"),
];

pub struct Device {
    uid: String,
    name: String,
    mac: Option<String>,
    pub power: Option<String>,
}

fn rest(ip: Ipv4Addr, ports: Ports, path: &str) -> String {
    format!("http://{ip}:{}/api/v2/{path}", ports.rest)
}

async fn read_device(http: &Client, ip: Ipv4Addr, ports: Ports) -> Option<Device> {
    let body = net::json(http.get(rest(ip, ports, "")).timeout(Duration::from_secs(2))).await?;
    let text = |k: &str| body["device"][k].as_str().map(str::to_owned);
    let mut macs = Vec::new();
    for k in ["ethMac", "wifiMac"] {
        if let Some(m) = text(k).as_deref().and_then(net::norm_mac) {
            if !macs.contains(&m) {
                macs.push(m);
            }
        }
    }
    Some(Device {
        uid: text("duid").filter(|s| !s.is_empty())?,
        name: text("name").or_else(|| text("modelName")).unwrap_or_default(),
        mac: (!macs.is_empty()).then(|| macs.join(",")),
        power: text("PowerState"),
    })
}

/// Thông tin tivi; None nếu không trả lời hoặc IP này đã thuộc thiết bị khác.
pub async fn device(http: &Client, tv: &Tv) -> Option<Device> {
    read_device(http, tv.ip, tv.ports).await.filter(|d| d.uid == tv.uid)
}

pub async fn probe(http: &Client, ip: Ipv4Addr, ports: Ports) -> Option<Tv> {
    let d = read_device(http, ip, ports).await?;
    Some(Tv {
        id: new_id(),
        brand: Brand::Samsung,
        name: clean_name(&d.name).unwrap_or_else(|| "Tivi Samsung".into()),
        ip,
        uid: d.uid,
        mac: d.mac,
        token: None,
        ports,
        extra_apps: Vec::new(),
    })
}

pub async fn apps(http: &Client, tv: &Tv) -> Result<Vec<App>> {
    device(http, tv).await.ok_or(NOT_FOUND)?;
    let checks =
        KNOWN_APPS.iter().map(|(id, _)| net::json(http.get(rest(tv.ip, tv.ports, &format!("applications/{id}")))));
    let found = futures_util::future::join_all(checks).await;
    Ok(KNOWN_APPS
        .iter()
        .zip(found)
        .filter(|(_, ok)| ok.is_some())
        .map(|((id, name), _)| App { id: id.to_string(), name: name.to_string() })
        .collect())
}

pub fn is_app_id(id: &str) -> bool {
    (1..=100).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub async fn launch(http: &Client, tv: &Tv, app: &str) -> Result<()> {
    let known = KNOWN_APPS.iter().any(|(id, _)| *id == app) || tv.extra_apps.iter().any(|a| a.id == app);
    if !known || !is_app_id(app) {
        return Err("Không biết ứng dụng này.".into());
    }
    device(http, tv).await.ok_or(NOT_FOUND)?;
    let sent = net::json(http.post(rest(tv.ip, tv.ports, &format!("applications/{app}")))).await;
    sent.map(|_| ()).ok_or_else(|| "Tivi không mở được ứng dụng này.".into())
}

/// Kết nối và chờ tivi cho phép.
pub async fn open(http: &Client, tv: &Tv) -> Result<Opened> {
    device(http, tv).await.ok_or(NOT_FOUND)?; // không gửi token cho thiết bị lạ
    let mut path = format!("/api/v2/channels/samsung.remote.control?name={}", client_name());
    if let Some(token) = &tv.token {
        path += "&token=";
        path += token;
    }
    let mut main = Socket::open(tv.ip, tv.ports.ws, true, &path)
        .await
        .ok_or("Không mở được kết nối điều khiển với tivi. Thử bấm lại.")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let body = timeout_at(deadline, main.recv()).await.ok().flatten().ok_or(NOT_ALLOWED)?;
        match body["event"].as_str() {
            Some("ms.channel.connect") => {
                let token = read_token(&body["data"]["token"]);
                return Ok(Opened { conn: Conn::new(main), token, mac: None });
            }
            Some("ms.channel.unauthorized" | "ms.channel.timeOut") => return Err(NOT_ALLOWED.into()),
            _ => {} // ví dụ ms.remote.touchDisable
        }
    }
}

pub async fn key(conn: &mut Conn, code: &str) -> std::result::Result<(), Fail> {
    let body = json!({"method": "ms.remote.control", "params": {
        "Cmd": "Click", "DataOfCmd": code, "Option": "false", "TypeOfRemote": "SendRemoteKey"}});
    conn.main.send(body.to_string()).await.then_some(()).ok_or(Fail::Lost)
}

pub async fn open_url(conn: &mut Conn, url: &str) -> std::result::Result<(), Fail> {
    let body = json!({
        "method": "ms.channel.emit",
        "params": {
            "event": "ed.apps.launch",
            "to": "host",
            "data": {
                "appId": "org.tizen.browser",
                "action_type": "NATIVE_LAUNCH",
                "metaTag": url
            }
        }
    });
    conn.main.send(body.to_string()).await.then_some(()).ok_or(Fail::Lost)
}

/// Tên dạng base64, đã mã hóa ba ký tự có nghĩa riêng trong URL.
fn client_name() -> String {
    BASE64_STANDARD.encode(CLIENT_NAME).replace('+', "%2B").replace('/', "%2F").replace('=', "%3D")
}

/// Token có thể là chuỗi hoặc số. Chỉ nhận ký tự an toàn vì token được ghép vào URL.
fn read_token(v: &Value) -> Option<String> {
    let token = v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string()))?;
    (!token.is_empty() && token.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))).then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token() {
        assert_eq!(read_token(&json!("50123")).as_deref(), Some("50123"));
        assert_eq!(read_token(&json!(50123)).as_deref(), Some("50123"));
        for bad in [json!(null), json!(""), json!("a&b=c")] {
            assert_eq!(read_token(&bad), None);
        }
    }

    #[test]
    fn name() {
        assert_eq!(client_name(), "UmVtb3RlIFRpdmk%3D");
    }
}
