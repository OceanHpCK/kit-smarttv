#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::path::PathBuf;
use std::sync::Arc;

use remote_tivi_hub::{serve, Hub};
use serde_json::{json, Value};
use tivi_core::{Ports, Remote};

struct Phone {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Phone {
    async fn call(&self, command: &str, args: Value) -> (u16, Value) {
        let url = format!("{}/api/{command}", self.base);
        let res = self.http.post(url).header("X-Token", &self.token).json(&args).send().await.unwrap();
        (res.status().as_u16(), res.json().await.unwrap())
    }
}

async fn start(name: &str, ports: Ports) -> (Phone, Arc<Hub>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("tivi-hub-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let hub = Arc::new(Hub::open(&dir, Remote::with_ports(dir.join("tivi.json"), ports).unwrap()).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(serve(listener, hub.clone()));
    (Phone { base, token: String::new(), http: reqwest::Client::new() }, hub, dir)
}

const NONE: Ports = Ports { rest: 1, ws: 1, xiaomi: 1, lg_tls: 1, lg: 1 };

#[tokio::test]
async fn phone_controls_lg_through_hub() {
    let fake = common::Fake::start(false).await;
    let (mut phone, hub, dir) = start("lg", Ports { rest: 1, xiaomi: 1, ..fake.ports }).await;
    for command in ["list", "key", "scan", "add_ip", "remove"] {
        assert_eq!(phone.call(command, json!({})).await.0, 401, "{command}");
    }
    let (code, token) = phone.call("login", json!({"pin": hub.pin()})).await;
    assert_eq!(code, 200);
    phone.token = token.as_str().unwrap().into();

    assert_eq!(phone.call("add_ip", json!({"ip": "127.0.0.1"})).await.1["added"], 1);
    let tvs = phone.call("list", json!({})).await.1;
    let id = tvs[0]["id"].as_str().unwrap();
    assert_eq!((tvs[0]["brand"].as_str(), tvs[0]["paired"].as_bool()), (Some("lg"), Some(false)));
    assert_eq!(phone.call("key", json!({"id": id, "key": "volup"})).await, (200, Value::Null));
    assert_eq!(phone.call("launch", json!({"id": id, "app": "netflix"})).await.0, 200);
    assert_eq!(fake.wait(3).await, ["lg hỏi Cho phép", "lg VOLUMEUP", "lg mở netflix"]);
    assert_eq!(phone.call("apps", json!({"id": id})).await.1[0]["name"], "YouTube");
    assert_eq!(phone.call("inputs", json!({"id": id})).await.1[0]["name"], "HDMI 1");
    assert_eq!(phone.call("switch_input", json!({"id": id, "input": "HDMI_2"})).await.0, 200);
    assert_eq!(phone.call("send_text", json!({"id": id, "text": "hello"})).await.0, 200);
    assert_eq!(phone.call("reset", json!({})).await.0, 200);
    assert_eq!(phone.call("add_app", json!({"id": id, "app": "demo.app", "name": "Demo"})).await.0, 200);
    assert_eq!(phone.call("remove_app", json!({"id": id, "app": "demo.app"})).await.0, 200);
    assert_eq!(phone.call("set_volume", json!({"id": id, "volume": 30})).await.0, 200);
    assert_eq!(phone.call("diagnose", json!({"id": id})).await.1["online"], true);
    assert_eq!(phone.call("guard_bonus", json!({"id": id, "mins": 15})).await.1["daily"]["bonus_mins"], 15);
    assert_eq!(phone.call("guard_parent", json!({"id": id, "enable": true, "mins": 120})).await.0, 200);
    assert_eq!(phone.call("guard_parent", json!({"id": id, "enable": false})).await.0, 200);
    assert_eq!(phone.call("guard_report", json!({"id": id})).await.0, 200);
    assert_eq!(phone.call("kidtv_state", json!({})).await.0, 200);
    let (code, body) = phone.call("key", json!({"id": id, "key": "xyz"})).await;
    assert_eq!((code, body["error"].as_str()), (400, Some("Tivi này không có phím đó.")));
    assert_eq!(phone.call("khong-co", json!({})).await.0, 404);

    // Khóa tivi và phiên gốc không được lộ ra ngoài
    assert!(!phone.call("list", json!({})).await.1.to_string().contains("khoa1"));
    assert!(!std::fs::read_to_string(dir.join("hub.json")).unwrap().contains(&phone.token));

    // Khởi động lại vẫn còn đăng nhập; đăng xuất chỉ gỡ phiên hiện tại; đổi PIN thì đăng xuất tất cả
    let again = Hub::open(&dir, Remote::with_ports(dir.join("tivi.json"), NONE).unwrap()).unwrap();
    assert_eq!(again.pin(), hub.pin());
    assert_eq!(phone.call("logout", json!({})).await.0, 200);
    assert_eq!(phone.call("list", json!({})).await.0, 401);

    let (code, token2) = phone.call("login", json!({"pin": hub.pin()})).await;
    assert_eq!(code, 200);
    phone.token = token2.as_str().unwrap().into();
    assert_eq!(phone.call("list", json!({})).await.0, 200);
    hub.reset_pin().unwrap();
    assert_eq!(phone.call("list", json!({})).await.0, 401);
}

#[tokio::test]
async fn pin_locks_after_five_wrong_tries() {
    let (phone, hub, _) = start("pin", NONE).await;
    for _ in 0..5 {
        assert_eq!(phone.call("login", json!({"pin": "sai"})).await.1["error"], "Mã PIN không đúng.");
    }
    let (code, body) = phone.call("login", json!({"pin": hub.pin()})).await;
    assert_eq!(code, 400);
    assert!(body["error"].as_str().unwrap().contains("Đợi 1 phút"));
}

#[tokio::test]
async fn serves_the_page() {
    let (phone, _, _) = start("web", NONE).await;
    for (path, kind) in [("/", "text/html"), ("/app.js", "text/javascript"), ("/icon.png", "image/png")] {
        let res = phone.http.get(format!("{}{path}", phone.base)).send().await.unwrap();
        assert_eq!(res.status(), 200);
        assert!(res.headers()["content-type"].to_str().unwrap().starts_with(kind));
        assert_eq!(res.headers()["cache-control"], "no-store");
    }
    // Trang web lạ không gửi được lệnh nếu thiếu kiểu JSON, và dữ liệu quá lớn bị từ chối
    let login = format!("{}/api/login", phone.base);
    assert_eq!(phone.http.post(&login).body("{}").send().await.unwrap().status(), 415);
    let big = json!({"pin": "1".repeat(9000)});
    assert_eq!(phone.http.post(&login).json(&big).send().await.unwrap().status(), 413);
}
