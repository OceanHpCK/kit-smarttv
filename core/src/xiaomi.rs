//! Xiaomi/Redmi bản MIUI TV, PatchWall: HTTP cổng 6095, không cần ghép nối.
//! API do cộng đồng ghi lại, Xiaomi không công bố.

use std::net::Ipv4Addr;
use std::time::Duration;

use reqwest::Client;
use serde_json::Value;

use crate::{clean_name, net, new_id, App, Brand, Ports, Result, Tv, NOT_FOUND};

pub const KEYS: &[(&str, &str)] = &[
    ("up", "up"),
    ("down", "down"),
    ("left", "left"),
    ("right", "right"),
    ("ok", "enter"),
    ("back", "back"),
    ("home", "home"),
    ("menu", "menu"),
    ("volup", "volumeup"),
    ("voldown", "volumedown"),
];

/// Gọi API. `query` chỉ gồm ký tự đã kiểm tra nên không cần mã hóa URL.
async fn call(http: &Client, ip: Ipv4Addr, ports: Ports, path_query: &str) -> Option<Value> {
    let url = format!("http://{ip}:{}/{path_query}", ports.xiaomi);
    read_answer(net::json(http.get(url).timeout(Duration::from_secs(3))).await?)
}

fn read_answer(mut body: Value) -> Option<Value> {
    let map = body.as_object()?;
    let ok = match (map.get("status"), map.get("request_result")) {
        (None, None) => map.get("msg")?.as_str()?.eq_ignore_ascii_case("success"),
        (status, result) => {
            status.is_some_and(|v| v.as_i64() == Some(0)) || result.is_some_and(|v| v.as_i64() == Some(200))
        }
    };
    if !ok {
        return None;
    }
    let data = body["data"].take();
    // Một số firmware trả data dưới dạng chuỗi JSON
    Some(data.as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(data))
}

async fn alive(http: &Client, ip: Ipv4Addr, ports: Ports) -> Option<Value> {
    call(http, ip, ports, "request?action=isalive").await
}

/// MAC do tivi tự báo; không phải firmware nào cũng trả lời.
async fn mac(http: &Client, ip: Ipv4Addr, ports: Ports) -> Option<String> {
    let info = call(http, ip, ports, "controller?action=getsysteminfo").await?;
    ["wifimac", "ethmac"].iter().find_map(|k| net::norm_mac(info[*k].as_str()?))
}

/// Đúng chiếc tivi đã lưu và đang trả lời.
pub async fn is_ours(http: &Client, tv: &Tv) -> bool {
    if alive(http, tv.ip, tv.ports).await.is_none() {
        return false;
    }
    match tv.uid.strip_prefix("mac:") {
        Some(known) => mac(http, tv.ip, tv.ports).await.is_none_or(|m| m == known),
        None => true,
    }
}

async fn control(http: &Client, tv: &Tv, query: &str) -> Result<Value> {
    if !is_ours(http, tv).await {
        return Err(NOT_FOUND.into());
    }
    call(http, tv.ip, tv.ports, &format!("controller?action={query}"))
        .await
        .ok_or_else(|| "Tivi không nhận lệnh, thử bấm lại.".into())
}

pub async fn key(http: &Client, tv: &Tv, code: &str) -> Result<()> {
    control(http, tv, &format!("keyevent&keycode={code}")).await.map(|_| ())
}

fn is_package(s: &str) -> bool {
    (1..=200).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
}

pub async fn apps(http: &Client, tv: &Tv) -> Result<Vec<App>> {
    let data = control(http, tv, "getinstalledapp&count=999&changeIcon=1").await?;
    let rows = data["AppInfo"].as_array().or(data.as_array()).cloned().unwrap_or_default();
    let mut out: Vec<App> = Vec::new();
    for row in rows {
        let id = row["PackageName"].as_str().unwrap_or_default();
        if is_package(id) && !out.iter().any(|a| a.id == id) {
            let name = row["AppName"].as_str().and_then(clean_name).unwrap_or_else(|| id.into());
            out.push(App { id: id.into(), name });
        }
    }
    Ok(out)
}

pub async fn launch(http: &Client, tv: &Tv, app: &str) -> Result<()> {
    if !is_package(app) {
        return Err("Mã ứng dụng không hợp lệ.".into());
    }
    control(http, tv, &format!("startapp&type=packagename&packagename={app}")).await.map(|_| ())
}

pub async fn probe(http: &Client, ip: Ipv4Addr, ports: Ports) -> Option<Tv> {
    let info = alive(http, ip, ports).await?;
    let mac = mac(http, ip, ports).await;
    Some(Tv {
        id: new_id(),
        brand: Brand::Xiaomi,
        name: info["devicename"].as_str().and_then(clean_name).unwrap_or_else(|| "Tivi Xiaomi".into()),
        ip,
        uid: mac.as_ref().map_or_else(|| format!("ip:{ip}"), |m| format!("mac:{m}")),
        mac,
        token: None,
        ports,
        extra_apps: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn answers() {
        assert_eq!(read_answer(json!({"status": 0, "data": "{\"a\":1}"})), Some(json!({"a": 1})));
        assert_eq!(read_answer(json!({"request_result": 200, "data": {"a": 1}})), Some(json!({"a": 1})));
        assert_eq!(read_answer(json!({"msg": "success"})), Some(Value::Null));
        for bad in [json!({"status": 1, "msg": "success"}), json!({}), json!([1]), json!("x")] {
            assert_eq!(read_answer(bad), None);
        }
    }

    #[test]
    fn packages() {
        assert!(is_package("com.vtv.go_1"));
        for bad in ["", "a b", "a&b", "a/../b", "ạ"] {
            assert!(!is_package(bad), "{bad}");
        }
    }
}
