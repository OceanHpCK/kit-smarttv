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
use tivi_core::{Brand, Remote, View};

const MAX_FAILS: u32 = 5;
const MAX_FAIL_IPS: usize = 256;
const LOCK: Duration = Duration::from_secs(60);
const MAX_SESSIONS: usize = 20;
/// Vòng giám sát nhìn tivi vài giây một lần.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// Máy chạy hub ngủ hay tivi trả lời quá chậm thì không cộng dồn cả quãng đó vào giờ xem.
const MAX_ELAPSED: u64 = 15;
/// Trang trên tivi báo về mỗi 2–3 giây; quá lâu không báo nghĩa là không còn hiện.
const PAGE_FRESH: Duration = Duration::from_secs(8);

#[derive(Clone, Serialize, Deserialize)]
struct Config {
    pin: String,
    /// SHA-256 của các phiên đang đăng nhập; không lưu phiên gốc.
    sessions: Vec<String>,
    /// Bí mật sinh ra khóa riêng cho trang của từng tivi (`/tv/<id>/<khóa>`).
    #[serde(default)]
    page_secret: String,
}

impl Config {
    fn new() -> Self {
        Self { pin: new_pin(), sessions: Vec::new(), page_secret: hex(&random::<32>()) }
    }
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
    /// Trang của hub đang hiện trên từng tivi, theo lần trang tự báo về gần nhất.
    pages: Mutex<HashMap<String, (guard::Page, Instant)>>,
    /// Đánh thức vòng giám sát để luật mới có hiệu lực ngay.
    wake: tokio::sync::Notify,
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

/// Tivi đang bật hay tắt; None khi tivi không cho biết.
fn is_on(tv: &View) -> Option<bool> {
    match tv.power.as_deref() {
        _ if !tv.online => Some(false),
        Some(state) => Some(state == "on"),
        // LG đời cũ không có lệnh hỏi nguồn, nhưng trả lời được app đang mở nghĩa là đang bật
        None if tv.foreground_app.is_some() => Some(true),
        None => None,
    }
}

fn new_pin() -> String {
    format!("{:06}", u64::from_le_bytes(random()) % 1_000_000)
}

impl Hub {
    /// `dir/hub.json` giữ mã PIN và phiên đăng nhập.
    pub fn open(dir: &Path, remote: Remote) -> Result<Hub, String> {
        let path = dir.join("hub.json");
        let (mut config, mut is_new) = match std::fs::read(&path) {
            Ok(raw) => (
                serde_json::from_slice::<Config>(&raw).map_err(|e| format!("File {} bị hỏng: {e}", path.display()))?,
                false,
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::new(), true),
            Err(e) => return Err(format!("Không đọc được {}: {e}", path.display())),
        };
        if config.page_secret.is_empty() {
            config.page_secret = hex(&random::<32>());
            is_new = true;
        }
        if is_new {
            tivi_core::write_private(&path, &config).map_err(|e| format!("Không ghi được {}: {e}", path.display()))?;
        }
        let guard = guard::GuardStore::open(dir)?;
        guard.migrate(&remote.identities())?;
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
            pages: Mutex::default(),
            wake: tokio::sync::Notify::new(),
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
        // App chạy ngay trên máy này không có cửa sổ dòng lệnh để in mã PIN
        match command {
            "pin" => return Ok(json!(self.pin())),
            "set_pin" => return self.set_pin(&parsed.new_pin).map(|_| json!(self.pin())),
            _ => {}
        }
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
        self.edit(|c| {
            c.pin = new_pin();
            c.sessions.clear();
        })
    }

    /// Đặt mã PIN 6–20 chữ số theo ý muốn và đăng xuất mọi điện thoại.
    pub fn set_pin(&self, pin: &str) -> Result<(), String> {
        let pin = pin.trim();
        if !(6..=20).contains(&pin.len()) || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return Err("Mã PIN mới phải gồm từ 6 đến 20 chữ số.".into());
        }
        self.edit(|c| {
            c.pin = pin.to_owned();
            c.sessions.clear();
        })
    }

    /// Đổi mã PIN từ giao diện web (cần nhập đúng PIN cũ); giữ nguyên phiên hiện tại, đăng xuất các máy khác.
    fn change_pin(&self, old_pin: &str, new_pin_raw: &str, current_token: &str, ip: IpAddr) -> Result<String, String> {
        self.check_pin(old_pin, ip)?;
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

    /// So mã PIN và đếm số lần nhập sai của từng máy; không tạo phiên đăng nhập.
    fn check_pin(&self, pin: &str, ip: IpAddr) -> Result<(), String> {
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
        Ok(())
    }

    fn login(&self, pin: &str, ip: IpAddr) -> Result<String, String> {
        self.check_pin(pin, ip)?;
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

    /// Khóa trong địa chỉ trang của một tivi: chỉ hub và chính tivi đó biết.
    fn page_key(&self, id: &str) -> String {
        digest(&format!("{}:{id}", lock(&self.config).page_secret))[..32].to_owned()
    }

    /// Địa chỉ trang `kind` (`tv` hoặc `kidtv`) để tivi mở.
    pub fn page_url(&self, kind: &str, id: &str) -> Result<String, String> {
        let base = self.public_url();
        if base.is_empty() {
            return Err("Chưa biết địa chỉ của máy chạy hub. Kiểm tra mạng rồi mở lại hub, hoặc dùng --dia-chi.".into());
        }
        Ok(format!("{base}/{kind}/{id}/{}", self.page_key(id)))
    }

    /// Mã máy của tivi, khi khóa trong địa chỉ đúng và tivi còn trong danh sách.
    fn page_tv(&self, id: &str, key: &str) -> Option<String> {
        let ok = equal_hash(key, &self.page_key(id));
        ok.then(|| self.remote.identity(id).ok()).flatten().map(|(uid, _)| uid)
    }

    fn page_seen(&self, id: &str, page: guard::Page) {
        lock(&self.pages).insert(id.to_owned(), (page, Instant::now()));
    }

    /// Nhìn mọi tivi một lượt rồi áp dụng luật.
    async fn look(self: &Arc<Self>, elapsed_secs: u64) {
        for tv in self.remote.list().await {
            let Ok((uid, brand)) = self.remote.identity(&tv.id) else { continue };
            let page = lock(&self.pages).get(&tv.id).filter(|(_, at)| at.elapsed() < PAGE_FRESH).map(|(p, _)| *p);
            let seen =
                guard::Seen { name: &tv.name, brand, power: is_on(&tv), app: tv.foreground_app.as_deref(), page };
            if let Some(action) = self.guard.observe(&uid, seen, elapsed_secs, guard::now_ms()) {
                let hub = self.clone();
                tokio::spawn(async move { hub.enforce(&tv.id, brand, action).await });
            }
        }
    }

    async fn enforce(&self, id: &str, brand: Brand, action: guard::EnforceAction) {
        if let Some((tok, chat, msg)) = action.telegram {
            let http = self.http.clone();
            tokio::spawn(async move {
                let _ = telegram::send(&http, &tok, &chat, &msg).await;
            });
        }
        if action.notify {
            let _ = self.remote.notify(id, &action.message).await;
        }
        let done = match action.kind {
            guard::EnforceKind::ToastOnly => Ok(()),
            guard::EnforceKind::KidTv => self.open_page("kidtv", id).await,
            guard::EnforceKind::TvScreen => self.open_page("tv", id).await,
            guard::EnforceKind::PowerOff => self.remote.power_off(id).await,
            guard::EnforceKind::Pause => {
                let paused = self.remote.key(id, "pause").await;
                // Ngoài LG, tắt tiếng là phím bật/tắt nên chỉ bấm một lần cho mỗi lượt khóa
                if brand == Brand::Lg || action.notify {
                    let _ = self.remote.set_mute(id, true).await;
                }
                paused
            }
        };
        if let Err(why) = done {
            eprintln!("Chưa khóa được tivi {id}: {why}");
        }
    }

    async fn open_page(&self, kind: &str, id: &str) -> Result<(), String> {
        self.remote.open_url(id, &self.page_url(kind, id)?).await
    }

    /// Sau khi mở khóa: đợi trang trên tivi hiện lời chúc rồi bấm Quay lại, nếu lúc đó vẫn được xem.
    fn leave_page(self: &Arc<Self>, id: &str, uid: &str, wait: Duration) {
        let (hub, id, uid) = (self.clone(), id.to_owned(), uid.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            if hub.guard.is_blocked(&uid).is_none() {
                let _ = hub.remote.key(&id, "back").await;
            }
        });
    }

    /// Đang khóa: bố mẹ vẫn tắt được tivi và chỉnh tiếng, các lệnh khác phải mở khóa trước.
    async fn run_blocked(&self, command: &str, args: &Args, why: String) -> Option<Result<Value, String>> {
        match command {
            "key" if matches!(args.key.as_str(), "volup" | "voldown" | "mute") => None,
            "power" => {
                let on = self.remote.look(&args.id).await.is_ok_and(|tv| is_on(&tv) == Some(true));
                Some(match on {
                    true => self.remote.power_off(&args.id).await.map(|_| json!("Đã gửi lệnh tắt tivi")),
                    false => Err(why),
                })
            }
            "key" | "launch" | "switch_input" | "send_text" | "kidtv_open" => Some(Err(why)),
            _ => None,
        }
    }

    async fn run(&self, command: &str, args: &Args) -> Option<Result<Value, String>> {
        let (r, id) = (&self.remote, args.id.as_str());
        let uid = if command.starts_with("guard_") || command == "telegram_test" || !id.is_empty() {
            match r.identity(id) {
                Ok((uid, brand)) => {
                    if brand != Brand::Xiaomi {
                        if let Some(msg) = self.guard.is_blocked(&uid) {
                            if let Some(res) = self.run_blocked(command, args, msg).await {
                                return Some(res);
                            }
                        }
                    }
                    if matches!(command, "guard_start" | "guard_lock_now" | "guard_quiz_now") {
                        match r.look(id).await {
                            Ok(tv) if tv.lock_note.is_some() => {
                                return Some(Err(tv.lock_note.unwrap_or_default().into()))
                            }
                            Err(e) => return Some(Err(e)),
                            _ => {}
                        }
                        if command == "guard_quiz_now" && brand != Brand::Lg {
                            return Some(Err("Chỉ tivi LG hiện được bài tập trên màn hình.".into()));
                        }
                    }
                    uid
                }
                Err(e) => return Some(Err(e)),
            }
        } else {
            String::new()
        };
        let uid = uid.as_str();
        let done = self.run_command(command, args, uid).await;
        if command.starts_with("guard_") && !matches!(command, "guard_get" | "guard_report") {
            self.wake.notify_one();
        }
        done
    }

    async fn run_command(&self, command: &str, args: &Args, uid: &str) -> Option<Result<Value, String>> {
        fn out<T: Serialize>(r: Result<T, String>) -> Option<Result<Value, String>> {
            Some(r.map(|v| json!(v)))
        }
        let (r, id) = (&self.remote, args.id.as_str());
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
            "guard_get" => out(Ok(self.guard.get(uid))),
            "guard_set" => match args.config.clone() {
                Some(cfg) => out(self.guard.set_config(uid, cfg)),
                None => Some(Err("Thiếu cấu hình hẹn giờ.".into())),
            },
            "guard_start" => out(self.guard.start(uid)),
            "guard_bonus" => out(self.guard.add_bonus(uid, args.mins.unwrap_or(15))),
            "guard_parent" => {
                out(self.guard.set_parent_mode(uid, args.enable.unwrap_or(true), args.mins.unwrap_or(120)))
            }
            "guard_lock_now" => out(self.guard.lock_now(uid, &args.message, args.mins)),
            "guard_report" => out(Ok(self.guard.report(uid))),
            "guard_quiz_now" => out(self.guard.trigger_quiz_now(uid)),
            // Điện thoại đã đăng nhập dùng chung một lượt đếm nhập sai, tách khỏi màn hình đăng nhập
            "guard_stop" => match self.check_pin(&args.pin, IpAddr::from([0, 0, 0, 0])) {
                Ok(()) => out(self.guard.stop(uid)),
                Err(e) => Some(Err(e)),
            },
            "guard_answer" => match args.choice {
                Some(choice) => out(self.guard.answer(uid, choice)),
                None => Some(Err("Chưa chọn đáp án.".into())),
            },
            "telegram_test" => {
                let Some((tok, chat)) = self.guard.telegram_creds(uid) else {
                    return Some(Err("Hãy nhập Bot Token + Chat ID rồi bấm Lưu trước khi gửi thử.".into()));
                };
                out(telegram::send(&self.http, &tok, &chat, "✅ Kit-SmartTV: kết nối thông báo Telegram thành công!")
                    .await)
            }
            "kidtv_state" => out(Ok(self.kidtv.state())),
            "kidtv_add" => out(self.kidtv.add_channel(&self.http, &args.channel, &args.name).await),
            "kidtv_remove" => out(self.kidtv.remove_channel(&args.channel)),
            "kidtv_clear_history" => out(self.kidtv.clear_history()),
            "kidtv_open" => out(self.open_page("kidtv", id).await),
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

fn page_error(code: StatusCode, why: &str) -> Response {
    (code, Json(json!({"error": why}))).into_response()
}

fn page_denied() -> Response {
    page_error(StatusCode::FORBIDDEN, "Địa chỉ này không còn đúng. Mở lại trang từ điện thoại.")
}

/// Phần trạng thái mà trang trên tivi cần; không kèm luật hay cấu hình Telegram.
fn page_view(view: &guard::GuardView) -> Value {
    let c = &view.config;
    json!({
        "state": view.state,
        "daily": {
            "used_mins": view.daily.used_mins,
            "remaining_mins": view.daily.remaining_mins,
            "extra_requests_left": view.daily.extra_requests_left,
        },
        "config": {"auto_daily": c.auto_daily, "extra_request_bonus_mins": c.extra_request_bonus_mins},
    })
}

async fn tv_action(
    State(hub): State<Arc<Hub>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    UrlPath((id, key, action)): UrlPath<(String, String, String)>,
    Json(args): Json<Args>,
) -> Response {
    let Some(uid) = hub.page_tv(&id, &key) else { return page_denied() };
    let done = match action.as_str() {
        "state" => {
            hub.page_seen(&id, guard::Page::Lock);
            return Json(page_view(&hub.guard.get(&uid))).into_response();
        }
        "answer" => match args.choice {
            Some(choice) => hub.guard.answer(&uid, choice).map(|res| {
                if res.correct {
                    hub.leave_page(&id, &uid, Duration::from_millis(1800));
                }
                json!({
                    "correct": res.correct,
                    "expected": res.expected,
                    "bonus_granted": res.bonus_granted,
                    "view": page_view(&res.view),
                })
            }),
            None => Err("Chưa chọn đáp án.".into()),
        },
        "power_off" => match hub.guard.is_blocked(&uid) {
            Some(_) => hub.remote.power_off(&id).await.map(|_| Value::Null),
            None => Err("Tivi không ở trạng thái khóa.".into()),
        },
        "request_extra" => hub.guard.request_extra_time(&uid).map(|view| {
            if let Some((tok, chat)) = hub.guard.telegram_creds(&uid) {
                let http = hub.http.clone();
                tokio::spawn(async move {
                    let text = "🙋 Bé vừa bấm 'Con xin xem thêm' trên TV và đang giải bài tập!";
                    let _ = telegram::send(&http, &tok, &chat, text).await;
                });
            }
            page_view(&view)
        }),
        "unlock" => hub.check_pin(&args.pin, from.ip()).and_then(|()| hub.guard.stop(&uid)).map(|view| {
            hub.leave_page(&id, &uid, Duration::from_millis(800));
            page_view(&view)
        }),
        _ => return page_error(StatusCode::NOT_FOUND, "Không có lệnh này."),
    };
    match done {
        Ok(value) => Json(value).into_response(),
        Err(why) => page_error(StatusCode::BAD_REQUEST, &why),
    }
}

async fn kidtv_action(
    State(hub): State<Arc<Hub>>,
    UrlPath((id, key, action)): UrlPath<(String, String, String)>,
    Json(args): Json<Args>,
) -> Response {
    let Some(uid) = hub.page_tv(&id, &key) else { return page_denied() };
    match action.as_str() {
        "state" => {
            hub.page_seen(&id, guard::Page::Kid);
            Json(page_view(&hub.guard.get(&uid))).into_response()
        }
        "videos" => {
            let filter = (!args.channel.is_empty()).then_some(args.channel.as_str());
            let channels = hub.kidtv.state().channels;
            let videos = hub.kidtv.videos(&hub.http, filter).await;
            Json(json!({"channels": channels, "videos": videos})).into_response()
        }
        "watched" => match hub.kidtv.record_watch(&args.video_id, &args.title, &args.channel_name) {
            Ok(()) => Json(Value::Null).into_response(),
            Err(why) => page_error(StatusCode::BAD_REQUEST, &why),
        },
        _ => page_error(StatusCode::NOT_FOUND, "Không có lệnh này."),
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
        .route("/tv/{id}/{key}", file("text/html; charset=utf-8", include_bytes!("../../ui/tv.html")))
        .route("/tv-api/{id}/{key}/{action}", post(tv_action))
        .route("/kidtv/{id}/{key}", file("text/html; charset=utf-8", include_bytes!("../../ui/kidtv.html")))
        .route("/kidtv-api/{id}/{key}/{action}", post(kidtv_action))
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
            ticker.guard.tick();
        }
    });
    // Vòng giám sát: đếm giờ theo thời gian thật giữa hai lần nhìn, nhắc trước, giữ khóa
    let observer = hub.clone();
    tokio::spawn(async move {
        let mut last = Instant::now();
        let mut carry = Duration::ZERO;
        loop {
            // Lệnh từ điện thoại đánh thức vòng này để khóa ngay, không đợi hết 3 giây
            let _ = tokio::time::timeout(LOOK_EVERY, observer.wake.notified()).await;
            let passed = carry + last.elapsed();
            last = Instant::now();
            carry = Duration::from_millis(u64::from(passed.subsec_millis()));
            observer.look(passed.as_secs().min(MAX_ELAPSED)).await;
        }
    });
    axum::serve(listener, router(hub).into_make_service_with_connect_info::<SocketAddr>()).await
}
