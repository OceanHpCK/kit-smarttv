//! Bộ trung tâm: phục vụ giao diện `ui/` và chuyển lệnh từ điện thoại tới lõi `tivi-core`.
//! Mọi lệnh đi qua `POST /api/<lệnh>`, cùng tên và tham số với lệnh của app Tauri.

pub mod guard;
pub mod kidtv;
pub mod telegram;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GIT_SHA: &str = env!("BUILD_GIT_SHA");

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
const MAX_FAIL_IPS: usize = 256;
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
    guard: guard::GuardStore,
    kidtv: kidtv::KidTvStore,
    http: reqwest::Client,
    public_url: Mutex<String>,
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

fn equal_hash(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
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
        let guard = guard::GuardStore::open(dir)?;
        let kidtv = kidtv::KidTvStore::open(dir)?;
        let http = telegram::client();
        let public_url = std::env::var("REMOTE_TIVI_PUBLIC_URL").unwrap_or_default().trim_end_matches('/').to_owned();
        Ok(Hub {
            remote,
            guard,
            kidtv,
            http,
            public_url: Mutex::new(public_url),
            path,
            config: Mutex::new(config),
            fails: Mutex::default(),
        })
    }

    pub fn set_public_url(&self, url: String) {
        *lock(&self.public_url) = url.trim_end_matches('/').to_owned();
    }

    pub fn public_url(&self) -> String {
        lock(&self.public_url).clone()
    }

    /// Gọi lệnh trực tiếp từ app Tauri (Android .apk / Windows .exe / Linux) mà không cần qua HTTP.
    pub async fn invoke(&self, command: &str, args: Value) -> Result<Value, String> {
        let parsed: Args = serde_json::from_value(args).map_err(|e| format!("Tham số không hợp lệ: {e}"))?;
        match self.run(command, &parsed).await {
            Some(res) => res,
            None => Err("Không có lệnh này.".into()),
        }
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

    /// Đặt mã PIN 6–20 chữ số theo ý muốn và đăng xuất mọi điện thoại.
    pub fn set_pin(&self, pin: &str) -> Result<(), String> {
        let pin = pin.trim();
        if !(6..=20).contains(&pin.len()) || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return Err("Mã PIN mới phải gồm từ 6 đến 20 chữ số.".into());
        }
        self.edit(|c| *c = Config { pin: pin.to_owned(), sessions: Vec::new() })
    }

    /// Đổi mã PIN từ giao diện web (cần nhập đúng PIN cũ); giữ nguyên phiên hiện tại, đăng xuất các máy khác.
    fn change_pin(&self, old_pin: &str, new_pin_raw: &str, current_token: &str, ip: IpAddr) -> Result<String, String> {
        {
            let mut fails = lock(&self.fails);
            fails.retain(|_, (_, last)| last.elapsed() < LOCK);
            let (count, last) = fails.entry(ip).or_insert((0, Instant::now()));
            if *count >= MAX_FAILS {
                return Err("Nhập sai nhiều lần. Đợi 1 phút rồi thử lại.".into());
            }
            if !equal_hash(&digest(old_pin.trim()), &digest(&self.pin())) {
                (*count, *last) = (*count + 1, Instant::now());
                return Err("Mã PIN hiện tại không đúng.".into());
            }
            fails.remove(&ip);
        }
        let next = new_pin_raw.trim();
        let chosen = if next.is_empty() {
            new_pin()
        } else if (6..=20).contains(&next.len()) && next.bytes().all(|b| b.is_ascii_digit()) {
            next.to_owned()
        } else {
            return Err("Mã PIN mới phải gồm từ 6 đến 20 chữ số.".into());
        };
        let keep = digest(current_token);
        self.edit(|c| {
            c.pin = chosen.clone();
            c.sessions.retain(|s| equal_hash(s, &keep));
        })?;
        Ok(chosen)
    }

    fn login(&self, pin: &str, ip: IpAddr) -> Result<String, String> {
        {
            let mut fails = lock(&self.fails);
            fails.retain(|_, (_, last)| last.elapsed() < LOCK);
            if !fails.contains_key(&ip) && fails.len() >= MAX_FAIL_IPS {
                return Err("Quá nhiều yêu cầu đăng nhập. Đợi 1 phút rồi thử lại.".into());
            }
            let (count, last) = fails.entry(ip).or_insert((0, Instant::now()));
            if *count >= MAX_FAILS {
                return Err("Nhập sai nhiều lần. Đợi 1 phút rồi thử lại.".into());
            }
            // So sánh mã băm theo thời gian hằng để không lộ thông tin mã PIN
            if !equal_hash(&digest(pin.trim()), &digest(&self.pin())) {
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

    fn logout(&self, headers: &HeaderMap) -> Result<(), String> {
        let token = headers.get("x-token").and_then(|v| v.to_str().ok()).unwrap_or_default();
        let hash = digest(token);
        self.edit(|c| c.sessions.retain(|s| !equal_hash(s, &hash)))
    }

    fn allowed(&self, headers: &HeaderMap) -> bool {
        let token = headers.get("x-token").and_then(|v| v.to_str().ok()).unwrap_or_default();
        let hash = digest(token);
        lock(&self.config).sessions.iter().any(|s| equal_hash(s, &hash))
    }

    async fn enforce(&self, action: guard::EnforceAction) {
        if let Some((tok, chat, msg)) = action.telegram {
            let http = self.http.clone();
            tokio::spawn(async move {
                let _ = telegram::send(&http, &tok, &chat, &msg).await;
            });
        }
        if action.notify {
            let _ = self.remote.notify(&action.tv_id, &action.message).await;
        }
        match action.kind {
            guard::EnforceKind::ToastOnly => {}
            guard::EnforceKind::KidTv => {
                let base = self.public_url();
                if !base.is_empty() {
                    let url = format!("{base}/kidtv/{}", action.tv_id);
                    let _ = self.remote.open_url(&action.tv_id, &url).await;
                }
            }
            guard::EnforceKind::TvScreen => {
                let base = self.public_url();
                if !base.is_empty() {
                    let url = format!("{base}/tv/{}", action.tv_id);
                    let _ = self.remote.open_url(&action.tv_id, &url).await;
                }
            }
            guard::EnforceKind::PowerOff => {
                let _ = self.remote.power_off(&action.tv_id).await;
            }
            guard::EnforceKind::Pause => {
                let _ = self.remote.key(&action.tv_id, "pause").await;
                let _ = self.remote.key(&action.tv_id, "mute").await;
            }
        }
    }

    async fn run(&self, command: &str, args: &Args) -> Option<Result<Value, String>> {
        fn out<T: Serialize>(r: Result<T, String>) -> Option<Result<Value, String>> {
            Some(r.map(|v| json!(v)))
        }
        let (r, id) = (&self.remote, args.id.as_str());
        if matches!(command, "key" | "power" | "launch" | "switch_input" | "send_text" | "set_volume") {
            if let Some(msg) = self.guard.is_blocked(id) {
                return Some(Err(msg));
            }
        }
        match command {
            "version" => out(Ok(json!({"version": VERSION, "git": GIT_SHA}))),
            "list" => out(Ok(r.list().await)),
            "key" => out(r.key(id, &args.key).await),
            "power" => out(r.power(id).await),
            "set_volume" => out(r.set_volume(id, args.volume.unwrap_or(15)).await),
            "set_mute" => out(r.set_mute(id, args.muted.unwrap_or(true)).await),
            "diagnose" => out(r.diagnose(id).await),
            "apps" => out(r.apps(id).await),
            "launch" => out(r.launch(id, &args.app).await),
            "inputs" => out(r.inputs(id).await),
            "switch_input" => out(r.switch_input(id, &args.input).await),
            "send_text" => out(r.send_text(id, &args.text).await),
            "add_app" => out(r.add_app(id, &args.app, &args.name)),
            "remove_app" => out(r.remove_app(id, &args.app)),
            "scan" => out(r.scan().await),
            "add_ip" => out(r.add_ip(&args.ip).await),
            "rename" => out(r.rename(id, &args.name)),
            "remove" => out(r.remove(id)),
            "reset" => {
                r.reset();
                out(Ok(()))
            }
            "guard_get" => out(Ok(self.guard.get(id))),
            "guard_set" => {
                let Some(cfg) = args.config.clone() else {
                    return Some(Err("Thiếu cấu hình hẹn giờ.".into()));
                };
                out(self.guard.set_config(id, cfg))
            }
            "guard_start" => out(self.guard.start(id)),
            "guard_bonus" => out(self.guard.add_bonus(id, args.mins.unwrap_or(15))),
            "guard_parent" => {
                out(self.guard.set_parent_mode(id, args.enable.unwrap_or(true), args.mins.unwrap_or(120)))
            }
            "guard_lock_now" => match self.guard.lock_now(id, &args.message, args.mins) {
                Ok((view, action)) => {
                    self.enforce(action).await;
                    out(Ok(view))
                }
                Err(e) => Some(Err(e)),
            },
            "guard_report" => out(Ok(self.guard.report(id))),
            "guard_quiz_now" => match self.guard.trigger_quiz_now(id) {
                Ok((view, action)) => {
                    self.enforce(action).await;
                    out(Ok(view))
                }
                Err(e) => Some(Err(e)),
            },
            "guard_stop" => {
                if !equal_hash(&digest(args.pin.trim()), &digest(&self.pin())) {
                    return Some(Err("Mã PIN phụ huynh không đúng.".into()));
                }
                out(self.guard.stop(id))
            }
            "guard_answer" => {
                let Some(choice) = args.choice else {
                    return Some(Err("Chưa chọn đáp án.".into()));
                };
                match self.guard.answer(id, choice) {
                    Ok((res, action)) => {
                        if let Some(act) = action {
                            self.enforce(act).await;
                        }
                        out(Ok(res))
                    }
                    Err(e) => Some(Err(e)),
                }
            }
            "telegram_test" => {
                let Some((tok, chat)) = self.guard.telegram_creds(id) else {
                    return Some(Err("Hãy nhập Bot Token + Chat ID rồi bấm Lưu trước khi gửi thử.".into()));
                };
                out(telegram::send(&self.http, &tok, &chat, "✅ Kit-SmartTV: kết nối thông báo Telegram thành công!")
                    .await)
            }
            "kidtv_state" => out(Ok(self.kidtv.state())),
            "kidtv_add" => out(self.kidtv.add_channel(&self.http, &args.channel, &args.name).await),
            "kidtv_remove" => out(self.kidtv.remove_channel(&args.channel)),
            "kidtv_clear_history" => out(self.kidtv.clear_history()),
            "kidtv_open" => {
                let base = self.public_url();
                if base.is_empty() {
                    return Some(Err("Chưa cấu hình địa chỉ máy chủ (--dia-chi).".into()));
                }
                let url = format!("{base}/kidtv/{id}");
                out(r.open_url(id, &url).await.map(|_| url))
            }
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
    input: String,
    text: String,
    ip: String,
    name: String,
    pin: String,
    new_pin: String,
    message: String,
    channel: String,
    video_id: String,
    title: String,
    channel_name: String,
    choice: Option<usize>,
    mins: Option<u32>,
    enable: Option<bool>,
    volume: Option<u8>,
    muted: Option<bool>,
    config: Option<guard::GuardConfig>,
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
    if command == "logout" {
        return match hub.logout(&headers) {
            Ok(()) => Json(Value::Null).into_response(),
            Err(why) => fail(StatusCode::INTERNAL_SERVER_ERROR, &why),
        };
    }
    if command == "change_pin" {
        let token = headers.get("x-token").and_then(|v| v.to_str().ok()).unwrap_or_default();
        return match hub.change_pin(&args.pin, &args.new_pin, token, from.ip()) {
            Ok(pin) => Json(json!(pin)).into_response(),
            Err(why) => fail(StatusCode::BAD_REQUEST, &why),
        };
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

async fn tv_state(State(hub): State<Arc<Hub>>, UrlPath(id): UrlPath<String>) -> Response {
    Json(hub.guard.get(&id)).into_response()
}

async fn tv_action(
    State(hub): State<Arc<Hub>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    UrlPath((id, action)): UrlPath<(String, String)>,
    Json(args): Json<Args>,
) -> Response {
    let fail = |code: StatusCode, why: &str| (code, Json(json!({"error": why}))).into_response();
    match action.as_str() {
        "answer" => {
            let Some(choice) = args.choice else {
                return fail(StatusCode::BAD_REQUEST, "Chưa chọn đáp án.");
            };
            match hub.guard.answer(&id, choice) {
                Ok((res, act)) => {
                    if let Some(a) = act {
                        let h = hub.clone();
                        tokio::spawn(async move { h.enforce(a).await });
                    } else if res.correct {
                        let h = hub.clone();
                        let tv_id = id.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(1800)).await;
                            let _ = h.remote.key(&tv_id, "back").await;
                        });
                    }
                    Json(res).into_response()
                }
                Err(why) => fail(StatusCode::BAD_REQUEST, &why),
            }
        }
        "power_off" => {
            if hub.guard.is_blocked(&id).is_none() {
                return fail(StatusCode::BAD_REQUEST, "Tivi không ở trạng thái khóa.");
            }
            let _ = hub.remote.power_off(&id).await;
            Json(Value::Null).into_response()
        }
        "request_extra" => match hub.guard.request_extra_time(&id) {
            Ok(view) => {
                if let Some((tok, chat)) = hub.guard.telegram_creds(&id) {
                    let http = hub.http.clone();
                    tokio::spawn(async move {
                        let _ = telegram::send(
                            &http,
                            &tok,
                            &chat,
                            "🙋 Bé vừa bấm 'Con xin xem thêm' trên TV và đang giải bài tập!",
                        )
                        .await;
                    });
                }
                Json(view).into_response()
            }
            Err(why) => fail(StatusCode::BAD_REQUEST, &why),
        },
        "unlock" => match hub.login(&args.pin, from.ip()) {
            Ok(_) => match hub.guard.stop(&id) {
                Ok(view) => {
                    let h = hub.clone();
                    let tv_id = id.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        let _ = h.remote.key(&tv_id, "back").await;
                    });
                    Json(view).into_response()
                }
                Err(why) => fail(StatusCode::BAD_REQUEST, &why),
            },
            Err(why) => fail(StatusCode::BAD_REQUEST, &why),
        },
        _ => fail(StatusCode::NOT_FOUND, "Không có lệnh này."),
    }
}

async fn kidtv_videos(State(hub): State<Arc<Hub>>, UrlPath(_id): UrlPath<String>, Json(args): Json<Args>) -> Response {
    let filter = (!args.channel.is_empty()).then_some(args.channel.as_str());
    let channels = hub.kidtv.state().channels;
    let videos = hub.kidtv.videos(&hub.http, filter).await;
    Json(json!({"channels": channels, "videos": videos})).into_response()
}

async fn kidtv_watched(State(hub): State<Arc<Hub>>, UrlPath(_id): UrlPath<String>, Json(args): Json<Args>) -> Response {
    match hub.kidtv.record_watch(&args.video_id, &args.title, &args.channel_name) {
        Ok(()) => Json(Value::Null).into_response(),
        Err(why) => (StatusCode::BAD_REQUEST, Json(json!({"error": why}))).into_response(),
    }
}

async fn api_version() -> Response {
    Json(json!({"version": VERSION, "git": GIT_SHA})).into_response()
}

pub fn router(hub: Arc<Hub>) -> Router {
    fn file(kind: &'static str, body: &'static [u8]) -> axum::routing::MethodRouter<Arc<Hub>> {
        get(move || async move { ([(header::CONTENT_TYPE, kind)], body) })
    }
    const CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https://i.ytimg.com https://i1.ytimg.com https://i2.ytimg.com https://i3.ytimg.com https://i4.ytimg.com; frame-src 'self' https://www.youtube-nocookie.com https://www.youtube.com; frame-ancestors 'none'";
    Router::new()
        .route("/", file("text/html; charset=utf-8", include_bytes!("../../ui/index.html")))
        .route("/app.js", file("text/javascript; charset=utf-8", include_bytes!("../../ui/app.js")))
        .route("/manifest.json", file("application/manifest+json", include_bytes!("../../ui/manifest.json")))
        .route("/icon.png", file("image/png", include_bytes!("../../ui/icon.png")))
        .route("/tv/{id}", file("text/html; charset=utf-8", include_bytes!("../../ui/tv.html")))
        .route("/tv-api/{id}/state", get(tv_state))
        .route("/tv-api/{id}/{action}", post(tv_action))
        .route("/kidtv/{id}", file("text/html; charset=utf-8", include_bytes!("../../ui/kidtv.html")))
        .route("/kidtv-api/{id}/videos", post(kidtv_videos))
        .route("/kidtv-api/{id}/watched", post(kidtv_watched))
        .route("/api/version", get(api_version))
        .route("/api/{command}", post(api))
        .layer(DefaultBodyLimit::max(8192))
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
    let ticker = hub.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            for action in ticker.guard.tick() {
                let h = ticker.clone();
                tokio::spawn(async move { h.enforce(action).await });
            }
        }
    });
    // Vòng giám sát TV thực tế mỗi 3 giây: tự đếm giờ hàng ngày, nhắc 10p/2p, kéo về màn đỏ/KidTiVi nhanh
    let observer = hub.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(3));
        loop {
            interval.tick().await;
            let tvs = observer.remote.list().await;
            for tv in tvs {
                let power_on = tv.online && tv.power.as_deref() != Some("standby");
                if let Some(action) =
                    observer.guard.observe_tv(&tv.id, &tv.name, tv.online, power_on, tv.foreground_app.as_deref(), 3)
                {
                    let h = observer.clone();
                    tokio::spawn(async move { h.enforce(action).await });
                }
            }
        }
    });
    axum::serve(listener, router(hub).into_make_service_with_connect_info::<SocketAddr>()).await
}
