//! Khóa tivi từ đầu tới cuối: hub thật, tivi giả lập.
#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::Fake;
use remote_tivi_hub::{serve, Hub};
use serde_json::{json, Value};
use tivi_core::Remote;

struct Home {
    fake: Arc<Fake>,
    hub: Arc<Hub>,
    base: String,
    token: String,
    http: reqwest::Client,
    dir: PathBuf,
}

impl Home {
    /// Một tivi đã ghép nối, một điện thoại đã đăng nhập.
    async fn new(name: &str, brand: &str) -> Home {
        let fake = Fake::start(false).await;
        let dir = std::env::temp_dir().join(format!("tivi-khoa-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (uid, token) = match brand {
            "samsung" => ("uuid:gia", json!("tk1")),
            "xiaomi" => ("mac:aa:bb:cc:00:11:22", Value::Null),
            _ => ("lg:uuid:gia", json!("khoa1")),
        };
        let tv = json!([{"id": "t", "brand": brand, "name": brand, "ip": "127.0.0.1", "uid": uid,
                         "token": token, "ports": fake.ports}]);
        std::fs::write(dir.join("tivi.json"), tv.to_string()).unwrap();
        let remote = Remote::with_ports(dir.join("tivi.json"), fake.ports).unwrap();
        let hub = Arc::new(Hub::open(&dir, remote).unwrap());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        hub.set_public_url(base.clone());
        tokio::spawn(serve(listener, hub.clone()));
        let mut home = Home { fake, hub, base, token: String::new(), http: reqwest::Client::new(), dir };
        let pin = home.hub.pin();
        home.token = home.call("login", json!({"pin": pin})).await.1.as_str().unwrap().into();
        home
    }

    async fn post(&self, url: String, args: Value) -> (u16, Value) {
        let res = self.http.post(url).header("X-Token", &self.token).json(&args).send().await.unwrap();
        (res.status().as_u16(), res.json().await.unwrap_or_default())
    }

    async fn call(&self, command: &str, args: Value) -> (u16, Value) {
        self.post(format!("{}/api/{command}", self.base), args).await
    }

    async fn ok(&self, command: &str, mut args: Value) -> Value {
        args["id"] = json!("t");
        let (code, body) = self.call(command, args).await;
        assert_eq!(code, 200, "{command}: {body}");
        body
    }

    /// Gọi lệnh như trang đang mở trên tivi.
    async fn page(&self, action: &str, args: Value) -> (u16, Value) {
        let url = self.hub.page_url("tv", "t").unwrap().replace("/tv/", "/tv-api/");
        self.post(format!("{url}/{action}"), args).await
    }

    async fn watch(&self, secs: u64) -> Vec<String> {
        tokio::time::sleep(Duration::from_secs(secs)).await;
        self.fake.take()
    }
}

fn count(log: &[String], what: &str) -> usize {
    log.iter().filter(|line| line.contains(what)).count()
}

#[tokio::test]
async fn lg_shows_the_lock_page_and_pulls_the_browser_back() {
    let home = Home::new("lg", "lg").await;
    home.ok("guard_lock_now", json!({"message": "Ăn cơm"})).await;
    let log = home.watch(2).await;
    assert_eq!(count(&log, "lg open http"), 1, "phải khóa ngay: {log:?}");
    let url = home.hub.page_url("tv", "t").unwrap();
    assert!(log.iter().any(|l| l.ends_with(&url)));
    assert_eq!(home.http.get(&url).send().await.unwrap().status(), 200);

    // Trang khóa đang hiện thì hub để yên
    for _ in 0..4 {
        assert_eq!(home.page("state", json!({})).await.1["state"]["phase"], "locked");
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    assert_eq!(count(&home.fake.take(), "lg open"), 0);
    assert_eq!(home.ok("guard_get", json!({})).await["daily"]["overtime_attempts"], 0);

    // Bé rời trang khóa sang trang web khác, vẫn trong trình duyệt
    let log = home.watch(13).await;
    assert_eq!(count(&log, "lg open"), 1, "{log:?}");
    assert_eq!(home.ok("guard_get", json!({})).await["daily"]["overtime_attempts"], 1);
}

#[tokio::test]
async fn lg_pause_mutes_without_toggling() {
    let home = Home::new("lg-pause", "lg").await;
    home.ok("guard_set", json!({"config": {"enforce_mode": "pause"}})).await;
    home.ok("guard_lock_now", json!({})).await;
    let log = home.watch(17).await;
    assert_eq!(count(&log, "MUTE"), 0, "{log:?}");
    assert_eq!(count(&log, "lg mute true"), 2, "{log:?}");
}

#[tokio::test]
async fn samsung_is_turned_off_once() {
    let home = Home::new("ss", "samsung").await;
    home.ok("guard_lock_now", json!({})).await;
    let log = home.watch(2).await;
    assert_eq!(count(&log, "KEY_POWER"), 1, "{log:?}");
    *home.fake.samsung_power.lock().unwrap() = "standby".into();
    assert_eq!(count(&home.watch(17).await, "KEY_POWER"), 0);
    assert_eq!(home.ok("guard_get", json!({})).await["daily"]["overtime_attempts"], 0);
    assert_eq!(home.call("guard_quiz_now", json!({"id": "t"})).await.0, 400);
}

#[tokio::test]
async fn xiaomi_is_never_sent_the_power_toggle() {
    let home = Home::new("mi", "xiaomi").await;
    let config = json!({"enforce_mode": "power_off", "auto_daily": true, "sleep_enabled": true,
                        "sleep_start": "00:00", "sleep_end": "23:59"});
    home.ok("guard_set", json!({"config": config})).await;
    let (code, body) = home.call("guard_lock_now", json!({"id": "t"})).await;
    assert_eq!(code, 400);
    assert!(body["error"].as_str().unwrap().contains("chưa khóa"));
    let log = home.watch(7).await;
    assert!(log.is_empty(), "{log:?}");
    assert_eq!(home.ok("guard_get", json!({})).await["daily"]["used_secs"], 0);
    // Không khóa được thì cũng không chặn điện thoại
    home.ok("key", json!({"key": "volup"})).await;
}

#[tokio::test]
async fn parents_keep_power_and_volume_while_locked() {
    let home = Home::new("bome", "lg").await;
    home.ok("guard_lock_now", json!({})).await;
    home.ok("key", json!({"key": "voldown"})).await;
    home.ok("set_volume", json!({"volume": 5})).await;
    assert_eq!(home.call("launch", json!({"id": "t", "app": "netflix"})).await.0, 400);
    home.ok("power", json!({})).await;
    let log = home.watch(1).await;
    assert_eq!((count(&log, "VOLUMEDOWN"), count(&log, "lg tắt")), (1, 1), "{log:?}");
}

#[tokio::test]
async fn unlocking_on_the_tv_keeps_the_phone_logged_in() {
    let home = Home::new("pin", "lg").await;
    let pin = home.hub.pin();
    for _ in 0..22 {
        assert_eq!(home.page("unlock", json!({"pin": pin})).await.0, 200);
    }
    home.ok("guard_get", json!({})).await;
}

#[tokio::test]
async fn tv_pages_need_their_key_and_hide_the_rules() {
    let home = Home::new("khoa-trang", "lg").await;
    home.ok("guard_set", json!({"config": {"telegram_chat_id": "987654321"}})).await;
    let (_, body) = home.page("state", json!({})).await;
    assert!(!body.to_string().contains("987654321"));
    assert!(body["config"]["sleep_start"].is_null());
    for path in ["tv-api/t/sai/state", "tv-api/bia/sai/state", "kidtv-api/t/sai/videos"] {
        assert_eq!(home.post(format!("{}/{path}", home.base), json!({})).await.0, 403, "{path}");
    }
    assert!(!std::fs::read_to_string(home.dir.join("guard.json")).unwrap().contains("bia"));
}

#[tokio::test]
async fn rules_survive_removing_the_tv() {
    let home = Home::new("go", "samsung").await;
    home.ok("guard_set", json!({"config": {"weekday_limit_mins": 33}})).await;
    home.ok("remove", json!({})).await;
    home.call("add_ip", json!({"ip": "127.0.0.1"})).await;
    let tvs = home.call("list", json!({})).await.1;
    let id = tvs.as_array().unwrap().iter().find(|t| t["brand"] == "samsung").unwrap()["id"].clone();
    assert_ne!(id, "t");
    assert_eq!(home.call("guard_get", json!({"id": id})).await.1["config"]["weekday_limit_mins"], 33);
}

#[tokio::test]
async fn two_phones_always_see_the_lg_app() {
    let home = Home::new("hai", "lg").await;
    let ask = || async {
        for _ in 0..40 {
            assert_eq!(home.call("list", json!({})).await.1[0]["foreground_app"], "youtube.leanback.v4");
        }
    };
    tokio::join!(ask(), ask());
}

#[tokio::test]
async fn the_app_can_show_and_change_the_pin() {
    let home = Home::new("app", "lg").await;
    assert_eq!(home.hub.invoke("pin", json!({})).await.unwrap(), home.hub.pin());
    home.hub.invoke("set_pin", json!({"new_pin": "246810"})).await.unwrap();
    assert_eq!(home.hub.pin(), "246810");
    // Qua mạng thì không có lệnh này
    let token = home.call("login", json!({"pin": "246810"})).await.1;
    let res = home.http.post(format!("{}/api/pin", home.base)).header("X-Token", token.as_str().unwrap());
    assert_eq!(res.json(&json!({})).send().await.unwrap().status(), 404);
}
