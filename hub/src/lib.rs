//! Bộ trung tâm: phục vụ giao diện `ui/` và chuyển lệnh từ điện thoại tới lõi `tivi-core`.
//! Mọi lệnh đi qua `POST /api/<lệnh>`, cùng tên và tham số với lệnh của app Tauri.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as UrlPath, State};
use axum::http::{header, HeaderMap, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tivi_core::Remote;

const MAX_FAILS: u32 = 5;
const LOCK: Duration = Duration::from_secs(60);
const MAX_SESSIONS: usize = 20;

#[derive(Clone, Serialize, Deserialize)]
struct Config {
    pin: String,
    /// SHA-256 của các phiên đang đăng nhập; không lưu phiên gốc.
    sessions: Vec<String>,
}

pub struct Hub {
    remote: Remote,
    path: PathBuf,
    config: Mutex<Config>,
    fails: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).expect("hệ điều hành không cấp được số ngẫu nhiên");
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(text: &str) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, text.as_bytes()).as_ref())
}

fn new_pin() -> String {
    format!("{:06}", u64::from_le_bytes(random()) % 1_000_000)
}

impl Hub {
    /// `dir/hub.json` giữ mã PIN và phiên đăng nhập.
    pub fn open(dir: &Path, remote: Remote) -> Result<Hub, String> {
        let path = dir.join("hub.json");
        let config = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| format!("File {} bị hỏng: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let config = Config { pin: new_pin(), sessions: Vec::new() };
                tivi_core::write_private(&path, &config)
                    .map_err(|e| format!("Không ghi được {}: {e}", path.display()))?;
                config
            }
            Err(e) => return Err(format!("Không đọc được {}: {e}", path.display())),
        };
        Ok(Hub { remote, path, config: Mutex::new(config), fails: Mutex::default() })
    }

    pub fn pin(&self) -> String {
        lock(&self.config).pin.clone()
    }

    fn edit(&self, change: impl FnOnce(&mut Config)) -> Result<(), String> {
        let mut config = lock(&self.config);
        let mut next = config.clone();
        change(&mut next);
        tivi_core::write_private(&self.path, &next).map_err(|e| format!("Không lưu được cấu hình: {e}"))?;
        *config = next;
        Ok(())
    }

    /// Mã PIN mới, đăng xuất mọi điện thoại.
    pub fn reset_pin(&self) -> Result<(), String> {
        self.edit(|c| *c = Config { pin: new_pin(), sessions: Vec::new() })
    }

    fn login(&self, pin: &str, ip: IpAddr) -> Result<String, String> {
        {
            let mut fails = lock(&self.fails);
            fails.retain(|_, (_, last)| last.elapsed() < LOCK);
            let (count, last) = fails.entry(ip).or_insert((0, Instant::now()));
            if *count >= MAX_FAILS {
                return Err("Nhập sai nhiều lần. Đợi 1 phút rồi thử lại.".into());
            }
            // So sánh mã băm để thời gian trả lời không lộ số nào đúng
            if digest(pin.trim()) != digest(&self.pin()) {
                (*count, *last) = (*count + 1, Instant::now());
                return Err("Mã PIN không đúng.".into());
            }
            fails.remove(&ip);
        }
        let token = hex(&random::<32>());
        self.edit(|c| {
            c.sessions.push(digest(&token));
            let extra = c.sessions.len().saturating_sub(MAX_SESSIONS);
            c.sessions.drain(..extra);
        })?;
        Ok(token)
    }

    fn allowed(&self, headers: &HeaderMap) -> bool {
        let token = headers.get("x-token").and_then(|v| v.to_str().ok()).unwrap_or_default();
        let hash = digest(token);
        lock(&self.config).sessions.contains(&hash)
    }

    async fn run(&self, command: &str, args: &Args) -> Option<Result<Value, String>> {
        fn out<T: Serialize>(r: Result<T, String>) -> Option<Result<Value, String>> {
            Some(r.map(|v| json!(v)))
        }
        let (r, id) = (&self.remote, args.id.as_str());
        match command {
            "list" => out(Ok(r.list().await)),
            "key" => out(r.key(id, &args.key).await),
            "power" => out(r.power(id).await),
            "apps" => out(r.apps(id).await),
            "launch" => out(r.launch(id, &args.app).await),
            "scan" => out(r.scan().await),
            "add_ip" => out(r.add_ip(&args.ip).await),
            "rename" => out(r.rename(id, &args.name)),
            "remove" => out(r.remove(id)),
            _ => None,
        }
    }
}

/// Tham số của mọi lệnh; lệnh nào dùng phần nào thì đọc phần đó.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Args {
    id: String,
    key: String,
    app: String,
    ip: String,
    name: String,
    pin: String,
}

async fn api(
    State(hub): State<Arc<Hub>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    UrlPath(command): UrlPath<String>,
    headers: HeaderMap,
    Json(args): Json<Args>,
) -> Response {
    let fail = |code: StatusCode, why: &str| (code, Json(json!({"error": why}))).into_response();
    if command == "login" {
        return match hub.login(&args.pin, from.ip()) {
            Ok(token) => Json(json!(token)).into_response(),
            Err(why) => fail(StatusCode::BAD_REQUEST, &why),
        };
    }
    if !hub.allowed(&headers) {
        return fail(StatusCode::UNAUTHORIZED, "Cần nhập mã PIN.");
    }
    // Tách tác vụ: điện thoại ngắt giữa chừng thì việc ghép nối và lưu khóa vẫn chạy xong
    let done = tokio::spawn(async move { hub.run(&command, &args).await }).await;
    match done {
        Ok(Some(Ok(value))) => Json(value).into_response(),
        Ok(Some(Err(why))) => fail(StatusCode::BAD_REQUEST, &why),
        Ok(None) => fail(StatusCode::NOT_FOUND, "Không có lệnh này."),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "Bộ trung tâm gặp lỗi."),
    }
}

pub fn router(hub: Arc<Hub>) -> Router {
    fn file(kind: &'static str, body: &'static [u8]) -> axum::routing::MethodRouter<Arc<Hub>> {
        get(move || async move { ([(header::CONTENT_TYPE, kind)], body) })
    }
    const CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'";
    Router::new()
        .route("/", file("text/html; charset=utf-8", include_bytes!("../../ui/index.html")))
        .route("/app.js", file("text/javascript; charset=utf-8", include_bytes!("../../ui/app.js")))
        .route("/manifest.json", file("application/manifest+json", include_bytes!("../../ui/manifest.json")))
        .route("/icon.png", file("image/png", include_bytes!("../../ui/icon.png")))
        .route("/api/{command}", post(api))
        .layer(DefaultBodyLimit::max(4096))
        .layer(axum::middleware::map_response(|mut res: Response| async {
            let add: [(HeaderName, &str); 3] = [
                (header::CACHE_CONTROL, "no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::CONTENT_SECURITY_POLICY, CSP),
            ];
            for (name, value) in add {
                res.headers_mut().insert(name, value.parse().expect("giá trị cố định hợp lệ"));
            }
            res
        }))
        .with_state(hub)
}

pub async fn serve(listener: tokio::net::TcpListener, hub: Arc<Hub>) -> std::io::Result<()> {
    axum::serve(listener, router(hub).into_make_service_with_connect_info::<SocketAddr>()).await
}
