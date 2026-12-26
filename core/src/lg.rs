//! LG webOS: giao thức SSAP qua WebSocket, cổng 3001 (TLS) hoặc 3000 (đời cũ).

use std::net::Ipv4Addr;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::time::{timeout, timeout_at, Instant};
use tokio_tungstenite::tungstenite::http::Uri;

use crate::ws::Socket;
use crate::{clean_name, net, new_id, App, Brand, Conn, Fail, Op, Opened, Ports, Result, Tv, NOT_ALLOWED, NOT_FOUND};

pub const KEYS: &[(&str, &str)] = &[
    ("up", "UP"),
    ("down", "DOWN"),
    ("left", "LEFT"),
    ("right", "RIGHT"),
    ("ok", "ENTER"),
    ("back", "BACK"),
    ("home", "HOME"),
    ("menu", "MENU"),
    ("volup", "VOLUMEUP"),
    ("voldown", "VOLUMEDOWN"),
    ("mute", "MUTE"),
    ("chup", "CHANNELUP"),
    ("chdown", "CHANNELDOWN"),
    ("rewind", "REWIND"),
    ("play", "PLAY"),
    ("pause", "PAUSE"),
    ("ff", "FASTFORWARD"),
];

/// Tivi muốn hỏi người dùng nhưng nơi gọi không cho phép hỏi.
pub const NEED_PAIRING: &str = "Tivi cần ghép nối lại.";

/// Quyền xin tivi. Không gửi kèm chữ ký thử nghiệm của LG như nhiều thư viện khác:
/// webOS 26 từ chối chữ ký đó với lỗi "403 blacklisted certificate" (home-assistant/core 172703).
const PERMISSIONS: &[&str] = &[
    "LAUNCH",
    "LAUNCH_WEBAPP",
    "APP_TO_APP",
    "CLOSE",
    "TEST_OPEN",
    "TEST_PROTECTED",
    "CONTROL_AUDIO",
    "CONTROL_DISPLAY",
    "CONTROL_INPUT_JOYSTICK",
    "CONTROL_INPUT_MEDIA_RECORDING",
    "CONTROL_INPUT_MEDIA_PLAYBACK",
    "CONTROL_INPUT_TV",
    "CONTROL_POWER",
    "CONTROL_TV_SCREEN",
    "READ_APP_STATUS",
    "READ_CURRENT_CHANNEL",
    "READ_INPUT_DEVICE_LIST",
    "READ_NETWORK_STATE",
    "READ_RUNNING_APPS",
    "READ_TV_CHANNEL_LIST",
    "WRITE_NOTIFICATION_TOAST",
    "READ_POWER_STATE",
    "READ_COUNTRY_INFO",
    "CONTROL_INPUT_TEXT",
    "CONTROL_MOUSE_AND_KEYBOARD",
    "READ_INSTALLED_APPS",
    "READ_SETTINGS",
];

/// Mở kết nối và hỏi mã máy. Bước này không cần ghép nối và không hiện gì trên tivi.
async fn greet(ip: Ipv4Addr, ports: Ports) -> Option<(Socket, String)> {
    for (port, tls) in [(ports.lg_tls, true), (ports.lg, false)] {
        let Some(mut ws) = Socket::open(ip, port, tls, "/").await else { continue };
        if !ws.send(json!({"id": "hello", "type": "hello", "payload": {}}).to_string()).await {
            continue;
        }
        let reply = timeout(Duration::from_secs(3), ws.recv()).await.ok().flatten().unwrap_or_default();
        if let Some(uuid) = reply["payload"]["deviceUUID"].as_str().filter(|s| !s.is_empty()) {
            return Some((ws, format!("lg:{uuid}")));
        }
    }
    None
}

/// Kết nối tới đúng chiếc tivi đã lưu; None nếu không trả lời hoặc IP đã thuộc thiết bị khác.
pub async fn hello(tv: &Tv) -> Option<Socket> {
    greet(tv.ip, tv.ports).await.filter(|(_, uid)| *uid == tv.uid).map(|(ws, _)| ws)
}

pub async fn probe(ip: Ipv4Addr, ports: Ports) -> Option<Tv> {
    let (ws, uid) = greet(ip, ports).await?;
    let info = request(&mut Conn::new(ws), "system/getSystemInfo", json!({})).await.unwrap_or_default();
    let model = info["modelName"].as_str().and_then(clean_name);
    Some(Tv {
        id: new_id(),
        brand: Brand::Lg,
        name: model.map_or_else(|| "Tivi LG".into(), |m| format!("LG {m}")),
        ip,
        uid,
        mac: None,
        token: None,
        ports,
        extra_apps: Vec::new(),
    })
}

/// Đăng ký với tivi. `ask` = false thì dừng ngay nếu tivi muốn hỏi người dùng.
pub async fn open(tv: &Tv, ask: bool) -> Result<Opened> {
    let mut ws = hello(tv).await.ok_or(NOT_FOUND)?; // không gửi khóa cho thiết bị lạ
    let mut payload = json!({
        "forcePairing": false,
        "pairingType": "PROMPT",
        "manifest": {"manifestVersion": 1, "appVersion": "1.1", "permissions": PERMISSIONS},
    });
    if let Some(key) = &tv.token {
        payload["client-key"] = json!(key);
    }
    if !ws.send(json!({"id": "register_0", "type": "register", "payload": payload}).to_string()).await {
        return Err(NOT_FOUND.into());
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    let key = loop {
        let body = timeout_at(deadline, ws.recv()).await.ok().flatten().ok_or(NOT_ALLOWED)?;
        match body["type"].as_str() {
            Some("registered") => break body["payload"]["client-key"].as_str().map(str::to_owned),
            Some("error") if tv.token.is_some() => {
                return Err("Tivi chưa sẵn sàng (có thể đang khởi động). Đợi vài giây rồi thử lại.".into());
            }
            Some("error") => return Err(NOT_ALLOWED.into()),
            Some("response") if !ask && body["payload"]["pairingType"].is_string() => return Err(NEED_PAIRING.into()),
            _ => {}
        }
    };
    if key.is_none() && tv.token.is_none() {
        return Err(NOT_ALLOWED.into());
    }
    let mut conn = Conn::new(ws);
    let mut mac = None;
    if tv.mac.is_none() {
        let info = request(&mut conn, "com.webos.service.connectionmanager/getinfo", json!({})).await;
        mac = info.ok().and_then(|i| read_macs(&i));
    }
    Ok(Opened { conn, token: key, mac })
}

fn read_macs(info: &Value) -> Option<String> {
    let macs: Vec<_> =
        ["wiredInfo", "wifiInfo"].iter().filter_map(|k| net::norm_mac(info[*k]["macAddress"].as_str()?)).collect();
    (!macs.is_empty()).then(|| macs.join(","))
}

async fn request(conn: &mut Conn, uri: &str, payload: Value) -> std::result::Result<Value, Fail> {
    conn.last_id += 1;
    let id = format!("r{}", conn.last_id);
    conn.main.drain();
    let body = json!({"id": id, "type": "request", "uri": format!("ssap://{uri}"), "payload": payload});
    if !conn.main.send(body.to_string()).await {
        return Err(Fail::Lost);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut reply = timeout_at(deadline, conn.main.recv()).await.ok().flatten().ok_or(Fail::Lost)?;
        if reply["id"] != id.as_str() {
            continue;
        }
        if reply["type"] == "error" || reply["payload"]["returnValue"] == false {
            return Err(Fail::Refused("Tivi không cho làm việc này.".into()));
        }
        return Ok(reply["payload"].take());
    }
}

pub async fn run(conn: &mut Conn, tv: &Tv, op: Op<'_>) -> std::result::Result<Value, Fail> {
    match op {
        Op::Key(name) => button(conn, tv, name).await.map(|_| Value::Null),
        Op::PowerState => match request(conn, "com.webos.service.tvpower/power/getPowerState", json!({})).await {
            Ok(body) => Ok(read_power(&body)),
            Err(Fail::Refused(_)) => Ok(Value::Null), // đời cũ không có lệnh này
            Err(lost) => Err(lost),
        },
        // Tivi thường ngắt kết nối trước khi kịp trả lời, nên không chờ
        Op::Off => {
            let body = json!({"id": "off", "type": "request", "uri": "ssap://system/turnOff", "payload": {}});
            conn.main.send(body.to_string()).await.then_some(Value::Null).ok_or(Fail::Lost)
        }
        Op::Apps => request(conn, "com.webos.applicationManager/listLaunchPoints", json!({})).await,
        Op::Launch(app) => request(conn, "com.webos.applicationManager/launch", json!({"id": app})).await,
        Op::Inputs => request(conn, "tv/getExternalInputList", json!({})).await,
        Op::SwitchInput(id) => request(conn, "tv/switchInput", json!({"inputId": id})).await,
        Op::Text(text) => request(conn, "com.webos.service.ime/insertText", json!({"text": text, "replace": 0})).await,
        Op::Toast(msg) => request(conn, "system.notifications/createToast", json!({"message": msg})).await,
        Op::OpenUrl(url) => match request(conn, "system.launcher/open", json!({"target": url})).await {
            Ok(v) => Ok(v),
            Err(Fail::Refused(_)) => {
                request(
                    conn,
                    "com.webos.applicationManager/launch",
                    json!({"id": "com.webos.app.browser", "params": {"target": url}}),
                )
                .await
            }
            Err(lost) => Err(lost),
        },
        Op::ForegroundApp => {
            match request(conn, "com.webos.applicationManager/getForegroundAppInfo", json!({})).await {
                Ok(body) => Ok(body["appId"].as_str().filter(|s| !s.is_empty()).map_or(Value::Null, |s| json!(s))),
                Err(Fail::Refused(_)) => Ok(Value::Null),
                Err(lost) => Err(lost),
            }
        }
        Op::GetVolume => match request(conn, "audio/getVolume", json!({})).await {
            Ok(body) => Ok(read_volume(&body)),
            Err(Fail::Refused(_)) => Ok(Value::Null),
            Err(lost) => Err(lost),
        },
        Op::SetVolume(vol) => request(conn, "audio/setVolume", json!({"volume": vol})).await,
        Op::SetMute(muted) => request(conn, "audio/setMute", json!({"mute": muted})).await,
    }
}

fn read_volume(body: &Value) -> Value {
    let status = body.get("volumeStatus").unwrap_or(body);
    let vol = status["volume"].as_u64().or_else(|| body["volume"].as_u64());
    let muted = status["muteStatus"]
        .as_bool()
        .or_else(|| status["muted"].as_bool())
        .or_else(|| body["muted"].as_bool())
        .unwrap_or(false);
    match vol {
        Some(v) => json!({"volume": v.min(100), "muted": muted}),
        None => Value::Null,
    }
}

fn read_power(body: &Value) -> Value {
    match body["state"].as_str() {
        None | Some("Unknown") => Value::Null,
        Some("Power Off" | "Suspend" | "Active Standby") => json!("standby"),
        Some(_) => json!("on"),
    }
}

async fn button(conn: &mut Conn, tv: &Tv, name: &str) -> std::result::Result<(), Fail> {
    if !conn.pointer.as_ref().is_some_and(Socket::alive) {
        let reply = request(conn, "com.webos.service.networkinput/getPointerInputSocket", json!({})).await?;
        // Chỉ lấy cổng và đường dẫn: luôn nối tới chính chiếc tivi này
        let (port, tls, path) = reply["socketPath"].as_str().and_then(read_socket_path).ok_or(Fail::Lost)?;
        conn.pointer = Socket::open(tv.ip, port, tls, &path).await;
    }
    let pointer = conn.pointer.as_mut().ok_or(Fail::Lost)?;
    pointer.send(format!("type:button\nname:{name}\n\n")).await.then_some(()).ok_or(Fail::Lost)
}

fn read_socket_path(url: &str) -> Option<(u16, bool, String)> {
    let uri: Uri = url.parse().ok()?;
    let tls = match uri.scheme_str()? {
        "wss" => true,
        "ws" => false,
        _ => return None,
    };
    Some((uri.port_u16()?, tls, uri.path_and_query()?.to_string()))
}

pub fn read_apps(body: &Value) -> Vec<App> {
    let mut out: Vec<App> = Vec::new();
    for row in body["launchPoints"].as_array().into_iter().flatten() {
        let Some(id) = row["id"].as_str().filter(|s| !s.is_empty()) else { continue };
        if !out.iter().any(|a| a.id == id) {
            let name = row["title"].as_str().and_then(clean_name).unwrap_or_else(|| id.into());
            out.push(App { id: id.into(), name });
        }
    }
    out
}

pub fn read_inputs(body: &Value) -> Vec<App> {
    let mut out: Vec<App> = Vec::new();
    for row in body["devices"].as_array().into_iter().flatten() {
        let Some(id) = row["id"].as_str().filter(|s| !s.is_empty()) else { continue };
        if !out.iter().any(|a| a.id == id) {
            let name = row["label"].as_str().and_then(clean_name).unwrap_or_else(|| id.into());
            out.push(App { id: id.into(), name });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_path() {
        assert_eq!(
            read_socket_path("wss://192.168.1.9:3001/resources/ab/netinput.pointer.sock"),
            Some((3001, true, "/resources/ab/netinput.pointer.sock".into()))
        );
        for bad in ["", "http://1.2.3.4:80/x", "ws://1.2.3.4/x"] {
            assert_eq!(read_socket_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn power_states() {
        assert_eq!(read_power(&json!({"state": "Active"})), "on");
        assert_eq!(read_power(&json!({"state": "Active Standby"})), "standby");
        assert_eq!(read_power(&json!({})), Value::Null);
    }

    #[test]
    fn macs() {
        let info = json!({"wiredInfo": {"macAddress": "A8:23:FE:00:00:01"}, "wifiInfo": {"macAddress": "x"}});
        assert_eq!(read_macs(&info).as_deref(), Some("a8:23:fe:00:00:01"));
        assert_eq!(read_macs(&json!({})), None);
    }
}
