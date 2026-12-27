//! Hẹn giờ xem tivi, tự đếm giờ hàng ngày (UTC+7), khung giờ ngủ/học, chế độ Bố Mẹ xem,
//! loại trừ App/HDMI, thống kê 7 ngày, cảnh báo Telegram và thử thách giải bài tập Lớp 1–5.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use tivi_core::Brand;

const DEFAULT_MESSAGE: &str = "Hết giờ xem tivi rồi! Hãy nghỉ mắt nhé.";
const REENFORCE_MS: u64 = 15_000;
const FAST_REENFORCE_MS: u64 = 8_000;
const ATTEMPT_MS: u64 = 5_000;
const PARENT_ON: &str = "Đang ở chế độ Bố Mẹ xem. Tắt chế độ này trước.";
const TELEGRAM_DEBOUNCE_MS: u64 = 120_000;
const VN_OFFSET_SECS: i64 = 7 * 3600;
const BROWSER_APP_IDS: &[&str] = &["com.webos.app.browser", "org.tizen.browser", "3202010022079"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnforceMode {
    #[default]
    TvScreen,
    PowerOff,
    Pause,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    #[default]
    Math,
    Vietnamese,
    English,
    Mixed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GuardConfig {
    // Hẹn giờ phiên thủ công
    pub watch_mins: u32,
    pub lock_mins: u32,
    pub message: String,
    pub enforce_mode: EnforceMode,
    // Bài tập định kỳ & Xin xem thêm
    pub quiz_enabled: bool,
    pub quiz_interval_mins: u32,
    pub quiz_penalty_mins: u32,
    pub grade: u8,
    pub subject: Subject,
    pub extra_requests_per_day: u32,
    pub extra_request_bonus_mins: u32,
    // Tự động giám sát theo ngày (UTC+7) & Khung giờ cấm
    pub auto_daily: bool,
    pub weekday_limit_mins: u32,
    pub weekend_limit_mins: u32,
    pub warn_10m: bool,
    pub warn_2m: bool,
    pub sleep_enabled: bool,
    pub sleep_start: String,
    pub sleep_end: String,
    pub study_enabled: bool,
    pub study_start: String,
    pub study_end: String,
    // Loại trừ app/HDMI & Khóa YouTube gốc sang KidTiVi
    pub excluded_apps: Vec<String>,
    pub lock_youtube_to_kidtv: bool,
    // Cảnh báo Telegram
    pub telegram_bot_token: String,
    pub telegram_chat_id: String,
}

impl Default for GuardConfig {
    fn default() -> Self {
        Self {
            watch_mins: 15,
            lock_mins: 15,
            message: DEFAULT_MESSAGE.into(),
            enforce_mode: EnforceMode::TvScreen,
            quiz_enabled: false,
            quiz_interval_mins: 5,
            quiz_penalty_mins: 1,
            grade: 1,
            subject: Subject::Math,
            extra_requests_per_day: 1,
            extra_request_bonus_mins: 15,
            auto_daily: false,
            weekday_limit_mins: 60,
            weekend_limit_mins: 120,
            warn_10m: true,
            warn_2m: true,
            sleep_enabled: false,
            sleep_start: "21:00".into(),
            sleep_end: "07:00".into(),
            study_enabled: false,
            study_start: "19:00".into(),
            study_end: "20:30".into(),
            excluded_apps: Vec::new(),
            lock_youtube_to_kidtv: false,
            telegram_bot_token: String::new(),
            telegram_chat_id: String::new(),
        }
    }
}

impl GuardConfig {
    pub fn sanitize(mut self, previous_token: &str) -> Self {
        self.watch_mins = self.watch_mins.clamp(1, 480);
        self.lock_mins = self.lock_mins.clamp(1, 480);
        self.quiz_interval_mins = self.quiz_interval_mins.clamp(1, 120);
        self.quiz_penalty_mins = self.quiz_penalty_mins.clamp(1, 60);
        self.grade = self.grade.clamp(1, 5);
        self.extra_requests_per_day = self.extra_requests_per_day.min(10);
        self.extra_request_bonus_mins = self.extra_request_bonus_mins.clamp(5, 60);
        self.weekday_limit_mins = self.weekday_limit_mins.clamp(5, 720);
        self.weekend_limit_mins = self.weekend_limit_mins.clamp(5, 720);
        let msg: String = self.message.trim().chars().take(160).collect();
        self.message = if msg.is_empty() { DEFAULT_MESSAGE.into() } else { msg };
        self.sleep_start = clean_hhmm(&self.sleep_start, "21:00");
        self.sleep_end = clean_hhmm(&self.sleep_end, "07:00");
        self.study_start = clean_hhmm(&self.study_start, "19:00");
        self.study_end = clean_hhmm(&self.study_end, "20:30");
        self.excluded_apps = self
            .excluded_apps
            .into_iter()
            .map(|s| s.trim().chars().take(100).collect::<String>())
            .filter(|s| !s.is_empty())
            .collect();
        self.excluded_apps.sort();
        self.excluded_apps.dedup();
        self.telegram_chat_id = self.telegram_chat_id.trim().chars().take(64).collect();
        let tok = self.telegram_bot_token.trim();
        if tok == "__KEEP__" || (tok.is_empty() && !previous_token.is_empty() && !self.telegram_chat_id.is_empty()) {
            self.telegram_bot_token = previous_token.to_owned();
        } else {
            self.telegram_bot_token = tok.chars().take(128).collect();
        }
        self
    }

    pub fn redacted(&self) -> PublicConfig {
        PublicConfig {
            watch_mins: self.watch_mins,
            lock_mins: self.lock_mins,
            message: self.message.clone(),
            enforce_mode: self.enforce_mode,
            quiz_enabled: self.quiz_enabled,
            quiz_interval_mins: self.quiz_interval_mins,
            quiz_penalty_mins: self.quiz_penalty_mins,
            grade: self.grade,
            subject: self.subject,
            extra_requests_per_day: self.extra_requests_per_day,
            extra_request_bonus_mins: self.extra_request_bonus_mins,
            auto_daily: self.auto_daily,
            weekday_limit_mins: self.weekday_limit_mins,
            weekend_limit_mins: self.weekend_limit_mins,
            warn_10m: self.warn_10m,
            warn_2m: self.warn_2m,
            sleep_enabled: self.sleep_enabled,
            sleep_start: self.sleep_start.clone(),
            sleep_end: self.sleep_end.clone(),
            study_enabled: self.study_enabled,
            study_start: self.study_start.clone(),
            study_end: self.study_end.clone(),
            excluded_apps: self.excluded_apps.clone(),
            lock_youtube_to_kidtv: self.lock_youtube_to_kidtv,
            telegram_configured: !self.telegram_bot_token.is_empty() && !self.telegram_chat_id.is_empty(),
            telegram_chat_id: self.telegram_chat_id.clone(),
        }
    }
}

/// Bản cấu hình trả ra UI — không bao giờ lộ `telegram_bot_token`.
#[derive(Clone, Debug, Serialize)]
pub struct PublicConfig {
    pub watch_mins: u32,
    pub lock_mins: u32,
    pub message: String,
    pub enforce_mode: EnforceMode,
    pub quiz_enabled: bool,
    pub quiz_interval_mins: u32,
    pub quiz_penalty_mins: u32,
    pub grade: u8,
    pub subject: Subject,
    pub extra_requests_per_day: u32,
    pub extra_request_bonus_mins: u32,
    pub auto_daily: bool,
    pub weekday_limit_mins: u32,
    pub weekend_limit_mins: u32,
    pub warn_10m: bool,
    pub warn_2m: bool,
    pub sleep_enabled: bool,
    pub sleep_start: String,
    pub sleep_end: String,
    pub study_enabled: bool,
    pub study_start: String,
    pub study_end: String,
    pub excluded_apps: Vec<String>,
    pub lock_youtube_to_kidtv: bool,
    pub telegram_configured: bool,
    pub telegram_chat_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuizQuestion {
    pub subject: Subject,
    pub grade: u8,
    pub prompt: String,
    pub options: Vec<String>,
    pub correct_index: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct PublicQuiz {
    pub subject: Subject,
    pub grade: u8,
    pub prompt: String,
    pub options: Vec<String>,
}

impl From<&QuizQuestion> for PublicQuiz {
    fn from(q: &QuizQuestion) -> Self {
        Self { subject: q.subject, grade: q.grade, prompt: q.prompt.clone(), options: q.options.clone() }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum GuardState {
    #[default]
    Idle,
    Watching {
        ends_at_ms: u64,
        next_quiz_at_ms: Option<u64>,
    },
    QuizPending {
        question: QuizQuestion,
        watch_remaining_secs: u64,
        #[serde(default)]
        extra_reward: bool,
        /// Khóa gốc hết lúc nào, khi bé làm bài để xin thêm giờ.
        #[serde(default)]
        base_until_ms: Option<u64>,
    },
    Locked {
        until_ms: u64,
        reason: String,
        message: String,
        resume_quiz: bool,
        watch_remaining_secs: u64,
        #[serde(default)]
        extra_reward: bool,
        #[serde(default)]
        base_until_ms: Option<u64>,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DayStats {
    pub date: String,
    pub used_secs: u64,
    pub bonus_mins: u32,
    pub extra_requests_used: u32,
    pub overtime_attempts: u32,
    pub warned_10m: bool,
    pub warned_2m: bool,
    pub app_secs: HashMap<String, u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ManualLock {
    message: String,
    reason: String,
    until_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    config: GuardConfig,
    state: GuardState,
    today: DayStats,
    history: Vec<DayStats>,
    parent_mode_until_ms: Option<u64>,
    manual_lock: Option<ManualLock>,
    daily_quiz_secs: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum PublicState {
    Idle,
    Watching {
        remaining_secs: u64,
        next_quiz_secs: Option<u64>,
    },
    QuizPending {
        question: PublicQuiz,
        watch_remaining_secs: u64,
        extra_reward: bool,
    },
    Locked {
        remaining_secs: u64,
        reason: String,
        message: String,
        resume_quiz: bool,
        indefinite: bool,
        can_extra: bool,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct DailySummary {
    pub date: String,
    pub is_weekend: bool,
    pub used_mins: u32,
    pub used_secs: u64,
    pub limit_mins: u32,
    pub remaining_mins: u32,
    pub bonus_mins: u32,
    pub extra_requests_left: u32,
    pub overtime_attempts: u32,
    pub parent_mode_secs: u64,
    pub schedule_blocked: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct GuardView {
    pub config: PublicConfig,
    pub state: PublicState,
    pub daily: DailySummary,
}

#[derive(Clone, Debug, Serialize)]
pub struct AnswerResult {
    pub correct: bool,
    pub expected: String,
    pub bonus_granted: u32,
    pub view: GuardView,
}

#[derive(Clone, Debug, Serialize)]
pub struct DayBar {
    pub date: String,
    pub mins: u32,
    pub overtime_attempts: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct AppUsage {
    pub app: String,
    pub mins: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReportView {
    pub today_mins: u32,
    pub limit_mins: u32,
    pub overtime_today: u32,
    pub days: Vec<DayBar>,
    pub apps: Vec<AppUsage>,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// Thời gian hiện tại theo múi giờ Việt Nam (UTC+7): (YYYY-MM-DD, is_weekend, phút trong ngày 0..1440).
pub fn vn_clock(ms: u64) -> (String, bool, u32) {
    let secs = (ms / 1000) as i64 + VN_OFFSET_SECS;
    let days = secs.div_euclid(86_400);
    let sec_of_day = secs.rem_euclid(86_400) as u32;
    let mins_of_day = sec_of_day / 60;
    // 1970-01-01 là thứ Năm (3 nếu T2=0..CN=6)
    let weekday = (days + 3).rem_euclid(7);
    let is_weekend = weekday >= 5;
    // Howard Hinnant civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (format!("{year:04}-{m:02}-{d:02}"), is_weekend, mins_of_day)
}

fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let h: u32 = h.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}

fn clean_hhmm(raw: &str, fallback: &str) -> String {
    match parse_hhmm(raw) {
        Some(mins) => format!("{:02}:{:02}", mins / 60, mins % 60),
        None => fallback.to_owned(),
    }
}

fn in_window(now_mins: u32, start: &str, end: &str) -> bool {
    let (Some(s), Some(e)) = (parse_hhmm(start), parse_hhmm(end)) else { return false };
    if s == e {
        return false;
    }
    if s < e {
        now_mins >= s && now_mins < e
    } else {
        now_mins >= s || now_mins < e
    }
}

fn schedule_block_reason(cfg: &GuardConfig, mins_of_day: u32) -> Option<(&'static str, String)> {
    if cfg.sleep_enabled && in_window(mins_of_day, &cfg.sleep_start, &cfg.sleep_end) {
        return Some((
            "Giờ ngủ buổi tối",
            format!("Đã đến giờ ngủ ({} – {}). Chúc con ngủ ngon nhé!", cfg.sleep_start, cfg.sleep_end),
        ));
    }
    if cfg.study_enabled && in_window(mins_of_day, &cfg.study_start, &cfg.study_end) {
        return Some((
            "Giờ học bài",
            format!(
                "Đang trong khung giờ học bài ({} – {}). Học xong rồi xem tiếp nhé!",
                cfg.study_start, cfg.study_end
            ),
        ));
    }
    None
}

fn rand_u32() -> u32 {
    let mut b = [0u8; 4];
    let _ = SystemRandom::new().fill(&mut b);
    u32::from_le_bytes(b)
}

fn rand_range(lo: u32, hi: u32) -> u32 {
    if hi <= lo {
        return lo;
    }
    lo + (rand_u32() % (hi - lo + 1))
}

fn ensure_today(entry: &mut Entry, now: u64) -> bool {
    let (date, _, _) = vn_clock(now);
    if entry.today.date == date {
        return false;
    }
    if !entry.today.date.is_empty() {
        entry.history.push(entry.today.clone());
        let extra = entry.history.len().saturating_sub(6);
        entry.history.drain(..extra);
    }
    entry.today = DayStats { date, ..DayStats::default() };
    entry.daily_quiz_secs = 0;
    // Bài xin thêm giờ của hôm qua không còn ý nghĩa: hạn mức đã làm mới
    if matches!(
        entry.state,
        GuardState::QuizPending { extra_reward: true, base_until_ms: None, .. }
            | GuardState::Locked { extra_reward: true, base_until_ms: None, .. }
    ) {
        entry.state = GuardState::Idle;
    }
    true
}

fn daily_limit_mins(cfg: &GuardConfig, is_weekend: bool, bonus: u32) -> u32 {
    let base = if is_weekend { cfg.weekend_limit_mins } else { cfg.weekday_limit_mins };
    base.saturating_add(bonus)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnforceKind {
    TvScreen,
    PowerOff,
    Pause,
    ToastOnly,
    KidTv,
}

#[derive(Debug)]
pub struct EnforceAction {
    pub message: String,
    pub kind: EnforceKind,
    pub notify: bool,
    pub telegram: Option<(String, String, String)>,
}

/// Trang của hub đang hiện trên tivi. Trang tự báo về vài giây một lần.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Lock,
    Kid,
}

/// Những gì hub biết về tivi ở một lần nhìn.
#[derive(Clone, Copy, Debug)]
pub struct Seen<'a> {
    pub name: &'a str,
    pub brand: Brand,
    /// None khi tivi không cho biết đang bật hay tắt: khi đó không đếm giờ và không khóa.
    pub power: Option<bool>,
    pub app: Option<&'a str>,
    pub page: Option<Page>,
}

/// Vì sao đang khóa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    Manual,
    Schedule,
    Daily,
    Session,
    Penalty,
}

struct Block {
    why: Why,
    reason: String,
    message: String,
    until_ms: Option<u64>,
}

/// Kết luận duy nhất về việc bé có được xem không. Mọi nơi đều hỏi `decide`, không tự suy ra.
enum Decision {
    Open,
    Quiz,
    Locked(Block),
}

/// Việc khóa đang diễn ra trên tivi; chỉ giữ trong bộ nhớ.
#[derive(Default)]
struct Live {
    /// Cách khóa đang áp dụng; None khi được xem.
    kind: Option<EnforceKind>,
    /// Tivi đã yên (tắt, hoặc đang hiện màn hình khóa). Rời khỏi trạng thái này là bé cố mở.
    settled: bool,
    last_enforce: u64,
    last_telegram: u64,
}

pub struct GuardStore {
    path: PathBuf,
    entries: Mutex<HashMap<String, Entry>>,
    live: Mutex<HashMap<String, Live>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Đọc file JSON. File hỏng thì dùng bản sao lưu `.bak` và giữ file hỏng lại để xem; cả hai đều hỏng thì báo lỗi.
pub(crate) fn load_or_backup<T: Default + serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(format!("Không đọc được {}: {e}", path.display())),
    };
    let broken = match serde_json::from_slice(&raw) {
        Ok(value) => return Ok(value),
        Err(e) => format!("File {} bị hỏng: {e}", path.display()),
    };
    let saved = std::fs::read(path.with_extension("bak")).ok().and_then(|raw| serde_json::from_slice(&raw).ok());
    let value = saved.ok_or_else(|| broken.clone())?;
    let _ = std::fs::copy(path, path.with_extension("hong"));
    eprintln!("{broken}. Đã dùng bản sao lưu gần nhất.");
    Ok(value)
}

fn advance(entry: &mut Entry, now: u64) -> bool {
    let mut dirty = ensure_today(entry, now);
    if entry.parent_mode_until_ms.is_some_and(|u| now >= u) {
        entry.parent_mode_until_ms = None;
        dirty = true;
    }
    if entry.manual_lock.as_ref().and_then(|m| m.until_ms).is_some_and(|u| now >= u) {
        entry.manual_lock = None;
        dirty = true;
    }
    let next = match &entry.state {
        GuardState::Idle => None,
        // Hết phiên được xét trước bài tập, để bài tập không nuốt mất lượt khóa
        GuardState::Watching { ends_at_ms, .. } if now >= *ends_at_ms => Some(GuardState::Locked {
            until_ms: now + u64::from(entry.config.lock_mins) * 60_000,
            reason: "Hết giờ xem tivi".into(),
            message: entry.config.message.clone(),
            resume_quiz: false,
            watch_remaining_secs: 0,
            extra_reward: false,
            base_until_ms: None,
        }),
        GuardState::Watching { ends_at_ms, next_quiz_at_ms } if next_quiz_at_ms.is_some_and(|t| now >= t) => {
            Some(GuardState::QuizPending {
                question: generate_question(entry.config.grade, entry.config.subject),
                watch_remaining_secs: (ends_at_ms - now).div_ceil(1000),
                extra_reward: false,
                base_until_ms: None,
            })
        }
        GuardState::Watching { .. } => None,
        // Khóa gốc đã hết trong lúc bé làm bài xin thêm giờ
        GuardState::QuizPending { extra_reward: true, base_until_ms: Some(u), .. }
        | GuardState::Locked { extra_reward: true, base_until_ms: Some(u), .. }
            if now >= *u =>
        {
            Some(GuardState::Idle)
        }
        GuardState::QuizPending { .. } => None,
        GuardState::Locked { until_ms, .. } if now < *until_ms => None,
        GuardState::Locked { resume_quiz: true, watch_remaining_secs, extra_reward, base_until_ms, .. } => {
            Some(GuardState::QuizPending {
                question: generate_question(entry.config.grade, entry.config.subject),
                watch_remaining_secs: *watch_remaining_secs,
                extra_reward: *extra_reward,
                base_until_ms: *base_until_ms,
            })
        }
        GuardState::Locked { .. } => Some(GuardState::Idle),
    };
    if let Some(state) = next {
        entry.state = state;
        dirty = true;
    }
    dirty
}

/// Thứ tự: Bố Mẹ xem → khóa tay → giờ ngủ/học → bài xin thêm giờ → hạn mức ngày → phiên → bài tập.
fn decide(entry: &Entry, now: u64) -> Decision {
    if parent_secs(entry, now) > 0 {
        return Decision::Open;
    }
    if let Some(m) = entry.manual_lock.as_ref().filter(|m| m.until_ms.is_none_or(|u| u > now)) {
        return Decision::Locked(Block {
            why: Why::Manual,
            reason: m.reason.clone(),
            message: m.message.clone(),
            until_ms: m.until_ms,
        });
    }
    let (_, is_weekend, mins_of_day) = vn_clock(now);
    if let Some((reason, message)) = schedule_block_reason(&entry.config, mins_of_day) {
        return Decision::Locked(Block { why: Why::Schedule, reason: reason.into(), message, until_ms: None });
    }
    let by_state = match &entry.state {
        GuardState::QuizPending { extra_reward, .. } => Some((Decision::Quiz, *extra_reward)),
        GuardState::Locked { until_ms, reason, message, resume_quiz, extra_reward, .. } if *until_ms > now => {
            let block = Block {
                why: if *resume_quiz { Why::Penalty } else { Why::Session },
                reason: reason.clone(),
                message: message.clone(),
                until_ms: Some(*until_ms),
            };
            Some((Decision::Locked(block), *extra_reward))
        }
        _ => None,
    };
    if let Some((decision, true)) = by_state {
        return decision;
    }
    if entry.config.auto_daily && entry.today.used_secs >= daily_limit_secs(entry, is_weekend) {
        let message = if entry.config.message == DEFAULT_MESSAGE {
            format!("Con đã xem đủ {} phút hôm nay rồi! Nghỉ mắt thôi nào.", entry.today.used_secs / 60)
        } else {
            entry.config.message.clone()
        };
        return Decision::Locked(Block {
            why: Why::Daily,
            reason: "Hết hạn mức xem hôm nay".into(),
            message,
            until_ms: None,
        });
    }
    by_state.map_or(Decision::Open, |(decision, _)| decision)
}

fn parent_secs(entry: &Entry, now: u64) -> u64 {
    entry.parent_mode_until_ms.map_or(0, |u| u.saturating_sub(now).div_ceil(1000))
}

fn daily_limit_secs(entry: &Entry, is_weekend: bool) -> u64 {
    u64::from(daily_limit_mins(&entry.config, is_weekend, entry.today.bonus_mins)) * 60
}

/// Bài tập chỉ hẹn khi phiên còn thời gian sau đó.
fn next_quiz(cfg: &GuardConfig, now: u64, ends_at_ms: u64) -> Option<u64> {
    let at = now + u64::from(cfg.quiz_interval_mins) * 60_000;
    (cfg.quiz_enabled && at < ends_at_ms).then_some(at)
}

/// Cho xem thêm `secs` giây theo phiên; 0 nghĩa là không có phiên nào.
fn watch_for(entry: &mut Entry, now: u64, secs: u64) {
    entry.state = if secs == 0 {
        GuardState::Idle
    } else {
        let ends_at_ms = now + secs * 1000;
        GuardState::Watching { ends_at_ms, next_quiz_at_ms: next_quiz(&entry.config, now, ends_at_ms) }
    };
}

/// Cộng phút vào hạn mức ngày, bảo đảm bé thực sự còn ít nhất `mins` phút dù đã xem quá hạn.
fn add_daily_bonus(entry: &mut Entry, now: u64, mins: u32) {
    let (_, is_weekend, _) = vn_clock(now);
    let over = entry.today.used_secs.saturating_sub(daily_limit_secs(entry, is_weekend)).div_ceil(60) as u32;
    let over = if entry.config.auto_daily { over } else { 0 };
    entry.today.bonus_mins = entry.today.bonus_mins.saturating_add(over).saturating_add(mins);
    entry.today.warned_10m = false;
    entry.today.warned_2m = false;
}

/// Cách khóa hợp với hãng tivi. Bài tập phải hiện được đề nên luôn dùng màn hình trên tivi.
fn kind_for(brand: Brand, mode: EnforceMode, quiz: bool) -> EnforceKind {
    match (brand, mode) {
        (Brand::Lg, _) if quiz => EnforceKind::TvScreen,
        (Brand::Lg, EnforceMode::TvScreen) => EnforceKind::TvScreen,
        (_, EnforceMode::Pause) => EnforceKind::Pause,
        _ => EnforceKind::PowerOff,
    }
}

fn telegram(entry: &Entry, live: &mut Live, now: u64, text: String) -> Option<(String, String, String)> {
    let (token, chat) = (&entry.config.telegram_bot_token, &entry.config.telegram_chat_id);
    if token.is_empty() || chat.is_empty() || now.saturating_sub(live.last_telegram) < TELEGRAM_DEBOUNCE_MS {
        return None;
    }
    live.last_telegram = now;
    Some((token.clone(), chat.clone(), text))
}

fn to_view(entry: &Entry, now: u64) -> GuardView {
    let (date, is_weekend, mins_of_day) = vn_clock(now);
    let limit_mins = daily_limit_mins(&entry.config, is_weekend, entry.today.bonus_mins);
    let used_mins = (entry.today.used_secs / 60) as u32;
    let parent_mode_secs = parent_secs(entry, now);
    let schedule_blocked = (parent_mode_secs == 0)
        .then(|| schedule_block_reason(&entry.config, mins_of_day).map(|(r, _)| r.to_owned()))
        .flatten();
    let extra_left = entry.config.extra_requests_per_day.saturating_sub(entry.today.extra_requests_used);
    let daily = DailySummary {
        date,
        is_weekend,
        used_mins,
        used_secs: entry.today.used_secs,
        limit_mins,
        remaining_mins: limit_mins.saturating_sub(used_mins),
        bonus_mins: entry.today.bonus_mins,
        extra_requests_left: extra_left,
        overtime_attempts: entry.today.overtime_attempts,
        parent_mode_secs,
        schedule_blocked,
    };
    let state = match (decide(entry, now), &entry.state) {
        (Decision::Locked(b), _) => PublicState::Locked {
            remaining_secs: b.until_ms.map_or(0, |u| u.saturating_sub(now).div_ceil(1000)),
            indefinite: b.until_ms.is_none(),
            resume_quiz: b.why == Why::Penalty,
            can_extra: extra_left > 0 && matches!(b.why, Why::Daily | Why::Session),
            reason: b.reason,
            message: b.message,
        },
        (Decision::Quiz, GuardState::QuizPending { question, watch_remaining_secs, extra_reward, .. }) => {
            PublicState::QuizPending {
                question: PublicQuiz::from(question),
                watch_remaining_secs: *watch_remaining_secs,
                extra_reward: *extra_reward,
            }
        }
        (_, GuardState::Watching { ends_at_ms, next_quiz_at_ms }) => PublicState::Watching {
            remaining_secs: ends_at_ms.saturating_sub(now).div_ceil(1000),
            next_quiz_secs: next_quiz_at_ms.map(|t| t.saturating_sub(now).div_ceil(1000)),
        },
        _ => PublicState::Idle,
    };
    GuardView { config: entry.config.redacted(), state, daily }
}

/// Mọi hàm nhận `uid` của tivi (không phải `id`), để luật còn nguyên khi gỡ rồi thêm lại tivi.
impl GuardStore {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let path = dir.join("guard.json");
        let entries = load_or_backup(&path)?;
        Ok(Self { path, entries: Mutex::new(entries), live: Mutex::default() })
    }

    fn save(&self, map: &HashMap<String, Entry>) -> Result<(), String> {
        tivi_core::write_private(&self.path, map).map_err(|e| format!("Không lưu được cấu hình hẹn giờ: {e}"))
    }

    /// Sửa một tivi rồi lưu.
    fn change<R>(&self, uid: &str, f: impl FnOnce(&mut Entry, u64) -> Result<R, String>) -> Result<R, String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(uid.to_owned()).or_default();
        advance(entry, now);
        let out = f(entry, now)?;
        self.save(&map)?;
        Ok(out)
    }

    /// Bản trước v0.2.2 lưu luật theo `id`: chuyển sang `uid`.
    pub fn migrate(&self, identities: &[(String, String)]) -> Result<(), String> {
        let mut map = lock(&self.entries);
        let mut dirty = false;
        for (id, uid) in identities {
            if let Some(entry) = map.remove(id) {
                map.entry(uid.clone()).or_insert(entry);
                dirty = true;
            }
        }
        if dirty {
            self.save(&map)?;
        }
        Ok(())
    }

    pub fn get(&self, uid: &str) -> GuardView {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(uid.to_owned()).or_default();
        let changed = advance(entry, now);
        let view = to_view(entry, now);
        if changed {
            let _ = self.save(&map);
        }
        view
    }

    pub fn telegram_creds(&self, uid: &str) -> Option<(String, String)> {
        let map = lock(&self.entries);
        let cfg = &map.get(uid)?.config;
        (!cfg.telegram_bot_token.is_empty() && !cfg.telegram_chat_id.is_empty())
            .then(|| (cfg.telegram_bot_token.clone(), cfg.telegram_chat_id.clone()))
    }

    pub fn set_config(&self, uid: &str, cfg: GuardConfig) -> Result<GuardView, String> {
        let view = self.change(uid, |entry, now| {
            let token = entry.config.telegram_bot_token.clone();
            entry.config = cfg.sanitize(&token);
            if let GuardState::Watching { ends_at_ms, .. } = entry.state {
                let next_quiz_at_ms = next_quiz(&entry.config, now, ends_at_ms);
                entry.state = GuardState::Watching { ends_at_ms, next_quiz_at_ms };
            }
            Ok(to_view(entry, now))
        })?;
        let map = lock(&self.entries);
        let _ = tivi_core::write_private(&self.path.with_extension("bak"), &*map);
        Ok(view)
    }

    pub fn start(&self, uid: &str) -> Result<GuardView, String> {
        self.change(uid, |entry, now| {
            if parent_secs(entry, now) > 0 {
                return Err(PARENT_ON.into());
            }
            if !matches!(decide(entry, now), Decision::Open) {
                return Err("Tivi đang bị khóa hoặc chờ giải bài tập. Nhập mã PIN phụ huynh để mở khóa.".into());
            }
            let secs = u64::from(entry.config.watch_mins) * 60;
            watch_for(entry, now, secs);
            Ok(to_view(entry, now))
        })
    }

    /// Ra một bài tập ngay. Giải đúng thì trở lại đúng việc đang làm: phiên cũ, hoặc không có phiên.
    pub fn trigger_quiz_now(&self, uid: &str) -> Result<GuardView, String> {
        self.change(uid, |entry, now| {
            if parent_secs(entry, now) > 0 {
                return Err(PARENT_ON.into());
            }
            if let Decision::Locked(b) = decide(entry, now) {
                return Err(format!("Tivi đang khóa ({}), chưa ra bài tập được.", b.reason));
            }
            let (watch_remaining_secs, extra_reward, base_until_ms) = match entry.state {
                GuardState::Watching { ends_at_ms, .. } => ((ends_at_ms - now).div_ceil(1000), false, None),
                GuardState::QuizPending { watch_remaining_secs, extra_reward, base_until_ms, .. } => {
                    (watch_remaining_secs, extra_reward, base_until_ms)
                }
                _ => (0, false, None),
            };
            let question = generate_question(entry.config.grade, entry.config.subject);
            entry.state = GuardState::QuizPending { question, watch_remaining_secs, extra_reward, base_until_ms };
            Ok(to_view(entry, now))
        })
    }

    /// Bé bấm "Con xin xem thêm" trên tivi. Chỉ được khi hết giờ; khóa tay và giờ ngủ/học thì không.
    pub fn request_extra_time(&self, uid: &str) -> Result<GuardView, String> {
        self.change(uid, |entry, now| {
            let Decision::Locked(Block { why: why @ (Why::Daily | Why::Session), until_ms, .. }) = decide(entry, now)
            else {
                return Err("Lúc này con chưa xin xem thêm được.".into());
            };
            if entry.today.extra_requests_used >= entry.config.extra_requests_per_day {
                return Err("Hôm nay con đã dùng hết lượt xin xem thêm rồi.".into());
            }
            // Đang khóa vì hết phiên: thưởng bằng một phiên mới, không thả hẳn
            let session =
                why == Why::Session || matches!(entry.state, GuardState::Locked { until_ms, .. } if until_ms > now);
            entry.state = GuardState::QuizPending {
                question: generate_question(entry.config.grade, entry.config.subject),
                watch_remaining_secs: if session { u64::from(entry.config.extra_request_bonus_mins) * 60 } else { 0 },
                extra_reward: true,
                base_until_ms: if why == Why::Session { until_ms } else { None },
            };
            Ok(to_view(entry, now))
        })
    }

    /// Bố mẹ thưởng thêm phút. Mở khóa cho đúng số phút đó, trừ khi đang trong giờ ngủ/học.
    pub fn add_bonus(&self, uid: &str, mins: u32) -> Result<GuardView, String> {
        let mins = mins.clamp(1, 180);
        self.change(uid, |entry, now| {
            add_daily_bonus(entry, now, mins);
            let had_manual = entry.manual_lock.take().is_some();
            let bonus = u64::from(mins) * 60;
            let secs = match &entry.state {
                GuardState::Watching { ends_at_ms, .. } => ends_at_ms.saturating_sub(now).div_ceil(1000) + bonus,
                GuardState::Locked { resume_quiz: false, .. } => bonus,
                GuardState::QuizPending { extra_reward: true, watch_remaining_secs: 1.., .. }
                | GuardState::Locked { extra_reward: true, watch_remaining_secs: 1.., .. } => bonus,
                GuardState::QuizPending { watch_remaining_secs: rem @ 1.., .. }
                | GuardState::Locked { watch_remaining_secs: rem @ 1.., .. } => rem + bonus,
                // Vừa gỡ khóa tay mà không có hạn mức nào khác canh thì canh bằng phiên
                _ if had_manual && !entry.config.auto_daily => bonus,
                _ => 0,
            };
            watch_for(entry, now, secs);
            Ok(to_view(entry, now))
        })
    }

    /// Chế độ Bố Mẹ xem (mặc định 120 phút): tạm miễn mọi giới hạn & không cộng giờ xem của con.
    pub fn set_parent_mode(&self, uid: &str, enable: bool, mins: u32) -> Result<GuardView, String> {
        self.change(uid, |entry, now| {
            entry.parent_mode_until_ms = enable.then(|| now + u64::from(mins.clamp(15, 480)) * 60_000);
            if enable {
                entry.manual_lock = None;
                entry.state = GuardState::Idle;
            }
            Ok(to_view(entry, now))
        })
    }

    /// Bố mẹ khóa tay, có thể kèm lời nhắn (vd: "🍚 Ra ăn cơm"). Phiên đang chạy vẫn được giữ.
    pub fn lock_now(&self, uid: &str, message: &str, mins: Option<u32>) -> Result<GuardView, String> {
        let message: String = message.trim().chars().take(160).collect();
        self.change(uid, |entry, now| {
            entry.parent_mode_until_ms = None;
            entry.manual_lock = Some(ManualLock {
                message: if message.is_empty() { entry.config.message.clone() } else { message },
                reason: "Bố mẹ vừa khóa TV".into(),
                until_ms: mins.filter(|m| *m > 0).map(|m| now + u64::from(m.min(480)) * 60_000),
            });
            Ok(to_view(entry, now))
        })
    }

    pub fn stop(&self, uid: &str) -> Result<GuardView, String> {
        self.change(uid, |entry, now| {
            entry.state = GuardState::Idle;
            entry.manual_lock = None;
            // Còn bị khóa bởi giờ ngủ/học hoặc hạn mức ngày: bật tạm chế độ Bố Mẹ xem 30 phút
            if !matches!(decide(entry, now), Decision::Open) {
                entry.parent_mode_until_ms = Some(now + 30 * 60_000);
            }
            Ok(to_view(entry, now))
        })
    }

    pub fn answer(&self, uid: &str, choice: usize) -> Result<AnswerResult, String> {
        self.change(uid, |entry, now| {
            let (
                Decision::Quiz,
                GuardState::QuizPending { question, watch_remaining_secs, extra_reward, base_until_ms },
            ) = (decide(entry, now), entry.state.clone())
            else {
                return Err("Hiện không có bài tập nào đang chờ giải.".into());
            };
            let expected = question.options.get(question.correct_index).cloned().unwrap_or_default();
            let correct = choice == question.correct_index;
            let mut bonus_granted = 0;
            if correct {
                if extra_reward {
                    bonus_granted = entry.config.extra_request_bonus_mins;
                    entry.today.extra_requests_used += 1;
                    add_daily_bonus(entry, now, bonus_granted);
                }
                entry.daily_quiz_secs = 0;
                watch_for(entry, now, watch_remaining_secs);
            } else {
                let penalty = entry.config.quiz_penalty_mins;
                entry.state = GuardState::Locked {
                    until_ms: now + u64::from(penalty) * 60_000,
                    reason: format!("Trả lời sai · Đáp án đúng: {expected}"),
                    message: format!("Trả lời chưa đúng! Khóa thêm {penalty} phút rồi thử lại nhé."),
                    resume_quiz: true,
                    watch_remaining_secs,
                    extra_reward,
                    base_until_ms,
                };
            }
            Ok(AnswerResult { correct, expected, bonus_granted, view: to_view(entry, now) })
        })
    }

    /// Lời nhắn khi đang khóa hoặc chờ giải bài; None khi được xem.
    pub fn is_blocked(&self, uid: &str) -> Option<String> {
        let now = now_ms();
        let map = lock(&self.entries);
        match decide(map.get(uid)?, now) {
            Decision::Open => None,
            Decision::Quiz => Some("Tivi đang tạm khóa để giải bài tập. Giải đúng để xem tiếp!".into()),
            Decision::Locked(b) => Some(match b.until_ms.map(|u| u.saturating_sub(now) / 1000) {
                Some(secs) => format!("{} (Còn {:02}:{:02})", b.message, secs / 60, secs % 60),
                None => b.message,
            }),
        }
    }

    pub fn report(&self, uid: &str) -> ReportView {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(uid.to_owned()).or_default();
        advance(entry, now);
        let (_, is_weekend, _) = vn_clock(now);
        let limit_mins = daily_limit_mins(&entry.config, is_weekend, entry.today.bonus_mins);

        let mut days: Vec<DayBar> = entry
            .history
            .iter()
            .map(|d| DayBar {
                date: d.date.clone(),
                mins: (d.used_secs / 60) as u32,
                overtime_attempts: d.overtime_attempts,
            })
            .collect();
        days.push(DayBar {
            date: entry.today.date.clone(),
            mins: (entry.today.used_secs / 60) as u32,
            overtime_attempts: entry.today.overtime_attempts,
        });

        let mut app_totals: HashMap<String, u64> = HashMap::new();
        for d in entry.history.iter().chain(std::iter::once(&entry.today)) {
            for (app, secs) in &d.app_secs {
                *app_totals.entry(app.clone()).or_default() += *secs;
            }
        }
        let mut apps: Vec<AppUsage> = app_totals
            .into_iter()
            .map(|(app, secs)| AppUsage { app, mins: ((secs + 30) / 60) as u32 })
            .filter(|a| a.mins > 0)
            .collect();
        apps.sort_by_key(|a| std::cmp::Reverse(a.mins));
        apps.truncate(12);

        ReportView {
            today_mins: (entry.today.used_secs / 60) as u32,
            limit_mins,
            overtime_today: entry.today.overtime_attempts,
            days,
            apps,
        }
    }

    /// Gọi vài giây một lần cho từng tivi: đếm giờ, nhắc trước, và khóa khi cần.
    pub fn observe(&self, uid: &str, seen: Seen<'_>, elapsed_secs: u64, now: u64) -> Option<EnforceAction> {
        let mut map = lock(&self.entries);
        let entry = map.entry(uid.to_owned()).or_default();
        let mut all = lock(&self.live);
        let live = all.entry(uid.to_owned()).or_default();
        let mut dirty = advance(entry, now);
        // Chỉ LG hiện được đề bài; tivi khác thì bỏ qua để bé không bị kẹt
        if let (true, GuardState::QuizPending { watch_remaining_secs, .. }) = (seen.brand != Brand::Lg, &entry.state) {
            let secs = *watch_remaining_secs;
            watch_for(entry, now, secs);
            dirty = true;
        }
        let action = match decide(entry, now) {
            Decision::Open => {
                (live.kind, live.settled) = (None, false);
                count(entry, live, seen, elapsed_secs, now, &mut dirty)
            }
            Decision::Quiz => {
                let kind = kind_for(seen.brand, entry.config.enforce_mode, true);
                hold(entry, live, seen, kind, "Hãy giải xong bài tập để xem tiếp nhé!", false, now, &mut dirty)
            }
            Decision::Locked(b) => {
                let kind = kind_for(seen.brand, entry.config.enforce_mode, b.why == Why::Penalty);
                let timed_out = matches!(b.why, Why::Daily | Why::Session);
                hold(entry, live, seen, kind, &b.message, timed_out, now, &mut dirty)
            }
        };
        drop(all);
        if dirty {
            let _ = self.save(&map);
        }
        action
    }

    /// Gọi mỗi giây để hết giờ phiên, giờ phạt, chế độ Bố Mẹ xem đúng lúc kể cả khi tivi đang tắt.
    pub fn tick(&self) {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let changed = map.values_mut().fold(false, |any, entry| advance(entry, now) | any);
        if changed {
            let _ = self.save(&map);
        }
    }
}

/// Tivi đang bị khóa: làm gì để giữ khóa ở lần nhìn này.
#[allow(clippy::too_many_arguments)]
fn hold(
    entry: &mut Entry,
    live: &mut Live,
    seen: Seen<'_>,
    kind: EnforceKind,
    message: &str,
    timed_out: bool,
    now: u64,
    dirty: &mut bool,
) -> Option<EnforceAction> {
    if !seen.power? {
        (live.kind, live.settled) = (Some(kind), true);
        return None;
    }
    if seen.app.is_some_and(|app| entry.config.excluded_apps.iter().any(|a| a == app)) {
        return None;
    }
    let in_browser = seen.app.is_none_or(|a| BROWSER_APP_IDS.contains(&a));
    if kind == EnforceKind::TvScreen && in_browser && seen.page == Some(Page::Lock) {
        (live.kind, live.settled) = (Some(kind), true);
        return None;
    }
    let fresh = live.kind != Some(kind);
    let attempt = !fresh && live.settled;
    // Chờ đủ lâu để trình duyệt tivi mở xong, hoặc tivi tắt xong
    let wait = match (attempt, kind) {
        (true, _) => ATTEMPT_MS,
        (_, EnforceKind::TvScreen) if !in_browser => FAST_REENFORCE_MS,
        _ => REENFORCE_MS,
    };
    if !fresh && now.saturating_sub(live.last_enforce) < wait {
        return None;
    }
    (live.kind, live.settled, live.last_enforce) = (Some(kind), false, now);
    let name = seen.name;
    let telegram = if attempt {
        entry.today.overtime_attempts += 1;
        *dirty = true;
        let app = seen.app.map(|a| format!(" ({a})")).unwrap_or_default();
        let n = entry.today.overtime_attempts;
        telegram(entry, live, now, format!("🚨 [{name}] Bé vừa cố mở TV{app} trong lúc đang khóa! (Lần {n} hôm nay)"))
    } else if fresh && timed_out {
        telegram(entry, live, now, format!("⏰ [{name}] {message}"))
    } else {
        None
    };
    Some(EnforceAction { message: message.to_owned(), kind, notify: fresh, telegram })
}

/// Tivi đang được xem: đếm giờ, nhắc trước, ra bài tập, chuyển YouTube sang KidTiVi.
fn count(
    entry: &mut Entry,
    live: &mut Live,
    seen: Seen<'_>,
    elapsed_secs: u64,
    now: u64,
    dirty: &mut bool,
) -> Option<EnforceAction> {
    if seen.power != Some(true) || parent_secs(entry, now) > 0 {
        return None;
    }
    let app = seen.app.unwrap_or("tv");
    if entry.config.excluded_apps.iter().any(|a| a == app) {
        return None;
    }
    let in_browser = seen.app.is_none_or(|a| BROWSER_APP_IDS.contains(&a));
    let app = match seen.page {
        Some(Page::Lock) if in_browser => return None, // đang ở trang "được phép xem", chưa xem gì
        Some(Page::Kid) if in_browser => "KidTiVi",
        _ => app,
    };
    let toast =
        |message: &str, kind| Some(EnforceAction { message: message.to_owned(), kind, notify: true, telegram: None });
    if entry.config.lock_youtube_to_kidtv
        && app == "youtube.leanback.v4"
        && now.saturating_sub(live.last_enforce) >= FAST_REENFORCE_MS
    {
        live.last_enforce = now;
        return toast("Đang chuyển sang Kênh sạch KidTiVi!", EnforceKind::KidTv);
    }
    if !entry.config.auto_daily {
        return None;
    }
    entry.today.used_secs += elapsed_secs;
    *entry.today.app_secs.entry(app.to_owned()).or_default() += elapsed_secs;
    *dirty = true;

    let (_, is_weekend, _) = vn_clock(now);
    let left = daily_limit_secs(entry, is_weekend).saturating_sub(entry.today.used_secs);
    if left == 0 {
        return None; // lần nhìn sau `decide` sẽ khóa
    }
    if entry.config.warn_2m && !entry.today.warned_2m && left <= 120 {
        entry.today.warned_2m = true;
        return toast("⏰ Còn 2 phút nữa sẽ hết giờ xem TV hôm nay nhé!", EnforceKind::ToastOnly);
    }
    if entry.config.warn_10m && !entry.today.warned_10m && left <= 600 && left > 120 {
        entry.today.warned_10m = true;
        return toast("⏰ Còn 10 phút nữa hết giờ xem TV hôm nay!", EnforceKind::ToastOnly);
    }
    if entry.config.quiz_enabled && seen.brand == Brand::Lg && matches!(entry.state, GuardState::Idle) {
        entry.daily_quiz_secs += elapsed_secs;
        if entry.daily_quiz_secs >= u64::from(entry.config.quiz_interval_mins) * 60 {
            entry.daily_quiz_secs = 0;
            entry.state = GuardState::QuizPending {
                question: generate_question(entry.config.grade, entry.config.subject),
                watch_remaining_secs: 0,
                extra_reward: false,
                base_until_ms: None,
            };
        }
    }
    None
}

pub fn generate_question(grade: u8, subject: Subject) -> QuizQuestion {
    let grade = grade.clamp(1, 5);
    let actual = match subject {
        Subject::Mixed => match rand_range(0, 2) {
            0 => Subject::Math,
            1 => Subject::Vietnamese,
            _ => Subject::English,
        },
        other => other,
    };
    match actual {
        Subject::Math => gen_math(grade),
        Subject::Vietnamese => gen_bank(grade, Subject::Vietnamese, vn_bank(grade)),
        Subject::English => gen_bank(grade, Subject::English, en_bank(grade)),
        Subject::Mixed => unreachable!(),
    }
}

fn shuffle_options(correct: String, distractors: Vec<String>) -> (Vec<String>, usize) {
    let mut items = vec![(correct, true)];
    for d in distractors {
        if !items.iter().any(|(x, _)| x == &d) {
            items.push((d, false));
        }
        if items.len() == 4 {
            break;
        }
    }
    for i in (1..items.len()).rev() {
        let j = (rand_u32() as usize) % (i + 1);
        items.swap(i, j);
    }
    let idx = items.iter().position(|(_, ok)| *ok).unwrap_or(0);
    (items.into_iter().map(|(s, _)| s).collect(), idx)
}

fn num_distractors(ans: i32, step: i32) -> Vec<String> {
    let mut out = Vec::new();
    let offsets = [step, -step, step * 2, -step * 2, step + 1, -(step + 1), 10, -10];
    for off in offsets {
        let v = ans + off;
        if v >= 0 && v != ans {
            let s = v.to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

fn gen_math(grade: u8) -> QuizQuestion {
    let (prompt, ans, step) = match grade {
        1 => {
            if rand_range(0, 1) == 0 {
                let a = rand_range(2, 11) as i32;
                let b = rand_range(1, 9) as i32;
                (format!("{a} + {b} = ?"), a + b, 1)
            } else {
                let a = rand_range(6, 19) as i32;
                let b = rand_range(1, a as u32 - 1) as i32;
                (format!("{a} - {b} = ?"), a - b, 1)
            }
        }
        2 => match rand_range(0, 2) {
            0 => {
                let a = rand_range(12, 55) as i32;
                let b = rand_range(11, 44) as i32;
                (format!("{a} + {b} = ?"), a + b, 2)
            }
            1 => {
                let a = rand_range(35, 95) as i32;
                let b = rand_range(11, 34) as i32;
                (format!("{a} - {b} = ?"), a - b, 2)
            }
            _ => {
                let a = rand_range(2, 5) as i32;
                let b = rand_range(2, 9) as i32;
                (format!("{a} × {b} = ?"), a * b, a)
            }
        },
        3 => match rand_range(0, 2) {
            0 => {
                let a = rand_range(6, 9) as i32;
                let b = rand_range(3, 9) as i32;
                (format!("{a} × {b} = ?"), a * b, a)
            }
            1 => {
                let b = rand_range(3, 9) as i32;
                let ans = rand_range(2, 9) as i32;
                (format!("{} : {b} = ?", b * ans), ans, 1)
            }
            _ => {
                let a = rand_range(120, 480) as i32;
                let b = rand_range(110, 420) as i32;
                (format!("{a} + {b} = ?"), a + b, 10)
            }
        },
        4 => match rand_range(0, 2) {
            0 => {
                let a = rand_range(4, 12) as i32;
                let b = rand_range(3, 9) as i32;
                let c = rand_range(5, 25) as i32;
                (format!("{a} × {b} + {c} = ?"), a * b + c, 4)
            }
            1 => {
                let a = rand_range(10, 40) as i32 * 2;
                let b = rand_range(10, 40) as i32 * 2;
                (format!("Trung bình cộng của {a} và {b} là bao nhiêu?"), (a + b) / 2, 2)
            }
            _ => {
                let h = rand_range(2, 5) as i32;
                let m = rand_range(5, 45) as i32;
                (format!("{h} giờ {m} phút = ? phút"), h * 60 + m, 10)
            }
        },
        _ => match rand_range(0, 2) {
            0 => {
                let v = rand_range(30, 60) as i32;
                let t = rand_range(2, 5) as i32;
                (format!("Xe đi với vận tốc {v} km/giờ trong {t} giờ được bao nhiêu km?"), v * t, 10)
            }
            1 => {
                let base = rand_range(2, 9) as i32 * 20;
                let pct = [10, 20, 25, 50][(rand_u32() as usize) % 4];
                (format!("{pct}% của {base} là bao nhiêu?"), base * pct / 100, 5)
            }
            _ => {
                let a = rand_range(6, 16) as i32 * 2;
                let h = rand_range(4, 12) as i32;
                (format!("Diện tích hình tam giác có đáy {a} cm và chiều cao {h} cm là ? cm²"), a * h / 2, 4)
            }
        },
    };
    let (options, correct_index) = shuffle_options(ans.to_string(), num_distractors(ans, step));
    QuizQuestion { subject: Subject::Math, grade, prompt, options, correct_index }
}

type BankItem = (&'static str, &'static str, [&'static str; 3]);

fn gen_bank(grade: u8, subject: Subject, bank: &[BankItem]) -> QuizQuestion {
    let (prompt, ans, wrong) = bank[(rand_u32() as usize) % bank.len()];
    let (options, correct_index) = shuffle_options(ans.to_owned(), wrong.iter().map(|s| (*s).to_owned()).collect());
    QuizQuestion { subject, grade, prompt: prompt.to_owned(), options, correct_index }
}

fn vn_bank(grade: u8) -> &'static [BankItem] {
    match grade {
        1 => &[
            ("Từ nào viết đúng chính tả?", "con cá", ["con ká", "kon cá", "con cã"]),
            ("Từ nào viết đúng chính tả?", "quả cam", ["kả cam", "quả kam", "qả cam"]),
            ("Từ nào viết đúng chính tả?", "ngôi nhà", ["ngôi nà", "nghôi nhà", "ngôi nhá"]),
            ("Từ nào viết đúng chính tả?", "cây xanh", ["kây xanh", "cây sanh", "cây xah"]),
            ("Điền chữ thích hợp: ...i học", "đi", ["bi", "di", "ti"]),
            ("Con vật nào kêu 'meo meo'?", "Con mèo", ["Con chó", "Con gà", "Con vịt"]),
            ("Từ nào chỉ đồ dùng học tập?", "Bút chì", ["Cái bát", "Cái chổi", "Quả bóng"]),
        ],
        2 => &[
            ("Từ nào viết đúng chính tả?", "chim sẻ", ["chim xẻ", "trim sẻ", "chim sể"]),
            ("Từ trái nghĩa với 'cao' là gì?", "thấp", ["dài", "to", "nhanh"]),
            ("Từ trái nghĩa với 'nóng' là gì?", "lạnh", ["ấm", "khô", "sáng"]),
            ("Điền vào chỗ trống: 'Học ăn, học nói, học gói, học ...'", "mở", ["đóng", "xem", "chơi"]),
            ("Từ nào chỉ hoạt động?", "chạy bộ", ["bàn học", "màu đỏ", "xinh đẹp"]),
            ("Từ nào viết đúng chính tả?", "lấp lánh", ["nấp nánh", "lấp nánh", "nấp lánh"]),
        ],
        3 => &[
            ("Từ nào đồng nghĩa với 'chăm chỉ'?", "siêng năng", ["lười biếng", "vội vàng", "nhút nhát"]),
            ("Trong câu 'Bạn Lan học rất giỏi', từ nào là từ chỉ đặc điểm?", "giỏi", ["bạn", "Lan", "học"]),
            ("Điền từ đúng: 'Gần mực thì đen, gần đèn thì ...'", "rạng", ["tối", "mờ", "chói"]),
            ("Từ nào viết đúng chính tả?", "trung thực", ["chung thực", "trung thựt", "chung thựt"]),
            ("Từ trái nghĩa với 'dũng cảm' là gì?", "hèn nhát", ["gan dạ", "mạnh mẽ", "thông minh"]),
            ("Câu 'Mặt trời như quả cầu lửa' dùng biện pháp gì?", "So sánh", ["Nhân hóa", "Điệp từ", "Nói quá"]),
        ],
        4 => &[
            ("Từ nào là danh từ?", "dòng sông", ["chảy xiết", "trong xanh", "mênh mông"]),
            ("Từ nào là động từ?", "khám phá", ["bầu trời", "rực rỡ", "nhẹ nhàng"]),
            (
                "Thành ngữ nào nói về lòng biết ơn?",
                "Uống nước nhớ nguồn",
                ["Nước đổ đầu vịt", "Ếch ngồi đáy giếng", "Đứng núi này trông núi nọ"],
            ),
            ("Từ đồng nghĩa với 'bảo vệ' là gì?", "gìn giữ", ["phá hủy", "bỏ rơi", "chia tách"]),
            ("Từ nào là từ láy?", "lung linh", ["bàn ghế", "quần áo", "sách vở"]),
            ("Điền từ đúng: 'Đi một ngày đàng, học một sàng ...'", "khôn", ["vui", "hay", "giỏi"]),
        ],
        _ => &[
            ("Từ đồng nghĩa với 'tổ quốc' là gì?", "đất nước", ["thành phố", "làng quê", "con đường"]),
            ("Từ nào là quan hệ từ?", "tuy nhiên", ["chạy nhảy", "xinh đẹp", "bông hoa"]),
            (
                "Trong câu 'Vì trời mưa nên đường trơn', cặp quan hệ từ biểu thị điều gì?",
                "Nguyên nhân - kết quả",
                ["Tương phản", "Điều kiện - giả thiết", "Tăng tiến"],
            ),
            ("Từ nào dùng theo nghĩa chuyển?", "chân núi", ["chân người", "chân gà", "chân mèo"]),
            (
                "Thành ngữ 'Chịu thương chịu khó' ca ngợi đức tính gì?",
                "Cần cù, nhẫn nại",
                ["Thông minh, lanh lợi", "Thật thà, chất phác", "Dũng cảm, gan dạ"],
            ),
            ("Từ nào viết đúng chính tả?", "sáng suốt", ["xáng xuốt", "sáng xuốt", "xáng suốt"]),
        ],
    }
}

fn en_bank(grade: u8) -> &'static [BankItem] {
    match grade {
        1 => &[
            ("'Red' nghĩa là màu gì?", "Màu đỏ", ["Màu xanh", "Màu vàng", "Màu đen"]),
            ("'Cat' là con vật nào?", "Con mèo", ["Con chó", "Con chim", "Con cá"]),
            ("Số 5 trong tiếng Anh là gì?", "Five", ["Four", "Six", "Three"]),
            ("'Apple' là quả gì?", "Quả táo", ["Quả chuối", "Quả cam", "Quả xoài"]),
            ("'Hello' nghĩa là gì?", "Xin chào", ["Tạm biệt", "Cảm ơn", "Xin lỗi"]),
            ("'Blue' nghĩa là màu gì?", "Màu xanh dương", ["Màu đỏ", "Màu trắng", "Màu hồng"]),
            ("'Dog' là con vật nào?", "Con chó", ["Con mèo", "Con vịt", "Con lợn"]),
        ],
        2 => &[
            ("'Mother' nghĩa là ai?", "Mẹ", ["Bố", "Anh trai", "Chị gái"]),
            ("'Book' là đồ vật nào?", "Quyển sách", ["Cái bút", "Cái thước", "Cục tẩy"]),
            ("'Thank you' nghĩa là gì?", "Cảm ơn", ["Xin chào", "Chúc ngủ ngon", "Tạm biệt"]),
            ("Số 10 trong tiếng Anh là gì?", "Ten", ["Eight", "Nine", "Twelve"]),
            ("'Pencil' nghĩa là gì?", "Bút chì", ["Cặp sách", "Bảng đen", "Ghế ngồi"]),
            ("'Sun' nghĩa là gì?", "Mặt trời", ["Mặt trăng", "Ngôi sao", "Đám mây"]),
        ],
        3 => &[
            ("Điền từ đúng: 'My name ___ Nam.'", "is", ["am", "are", "be"]),
            ("'Sunny' chỉ thời tiết thế nào?", "Có nắng", ["Có mưa", "Có gió", "Có tuyết"]),
            ("'School' nghĩa là gì?", "Trường học", ["Bệnh viện", "Công viên", "Siêu thị"]),
            ("Điền từ đúng: 'I ___ a student.'", "am", ["is", "are", "was"]),
            ("'Swim' nghĩa là làm gì?", "Bơi lội", ["Chạy bộ", "Đọc sách", "Nấu ăn"]),
            ("'Friday' là thứ mấy?", "Thứ Sáu", ["Thứ Năm", "Thứ Bảy", "Chủ Nhật"]),
        ],
        4 => &[
            ("Điền từ đúng: 'She ___ to school every day.'", "goes", ["go", "going", "went"]),
            ("'Doctor' là nghề gì?", "Bác sĩ", ["Giáo viên", "Kỹ sư", "Nông dân"]),
            ("Điền từ đúng: 'They ___ playing football now.'", "are", ["is", "am", "do"]),
            ("'In front of' nghĩa là gì?", "Ở phía trước", ["Ở phía sau", "Ở bên cạnh", "Ở bên trong"]),
            (
                "Hỏi giờ bằng tiếng Anh là câu nào?",
                "What time is it?",
                ["How old are you?", "Where are you from?", "What is your name?"],
            ),
            ("'Library' nghĩa là gì?", "Thư viện", ["Nhà bếp", "Phòng ngủ", "Sân bay"]),
        ],
        _ => &[
            ("Điền từ đúng: 'Yesterday, I ___ my grandmother.'", "visited", ["visit", "visiting", "visits"]),
            ("So sánh hơn của 'tall' là gì?", "taller", ["tallest", "more tall", "most tall"]),
            ("Điền từ đúng: 'How ___ books do you have?'", "many", ["much", "long", "far"]),
            ("'Environment' nghĩa là gì?", "Môi trường", ["Giao thông", "Thể thao", "Lịch sử"]),
            ("Quá khứ của động từ 'go' là gì?", "went", ["goed", "gone", "going"]),
            ("Điền từ đúng: 'We should ___ trees to protect Earth.'", "plant", ["planting", "planted", "plants"]),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn windows_handle_overnight() {
        assert!(in_window(22 * 60, "21:00", "07:00"));
        assert!(in_window(6 * 60 + 30, "21:00", "07:00"));
        assert!(!in_window(12 * 60, "21:00", "07:00"));
        assert!(in_window(19 * 60 + 30, "19:00", "20:30"));
        assert!(!in_window(20 * 60 + 30, "19:00", "20:30"));
    }

    #[test]
    fn vn_date_is_accurate() {
        // 2026-12-26 17:00:00 UTC -> 2026-12-27 00:00:00 UTC+7 (Chủ Nhật)
        let ms = 1_798_304_400_000u64;
        let (date, weekend, mins) = vn_clock(ms);
        assert_eq!((date.as_str(), weekend, mins), ("2026-12-27", true, 0));
    }

    const TV: &str = "lg:thu";

    fn store(name: &str, config: serde_json::Value) -> GuardStore {
        let dir = std::env::temp_dir().join(format!("tivi-guard-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = GuardStore::open(&dir).unwrap();
        store.set_config(TV, serde_json::from_value(config).unwrap()).unwrap();
        store
    }

    impl GuardStore {
        fn edit(&self, f: impl FnOnce(&mut Entry)) {
            f(lock(&self.entries).get_mut(TV).unwrap());
        }

        fn right(&self) -> usize {
            match &lock(&self.entries)[TV].state {
                GuardState::QuizPending { question, .. } => question.correct_index,
                other => panic!("không có bài tập: {other:?}"),
            }
        }

        /// Đưa phiên hoặc giờ khóa hiện tại tới lúc hết.
        fn expire(&self) {
            self.edit(|e| match &mut e.state {
                GuardState::Watching { ends_at_ms, next_quiz_at_ms } => {
                    *ends_at_ms = now_ms();
                    *next_quiz_at_ms = next_quiz_at_ms.map(|_| now_ms());
                }
                GuardState::Locked { until_ms, .. } => *until_ms = now_ms(),
                other => panic!("không có gì để hết giờ: {other:?}"),
            });
        }

        fn phase(&self) -> &'static str {
            match self.get(TV).state {
                PublicState::Idle => "idle",
                PublicState::Watching { .. } => "watching",
                PublicState::QuizPending { .. } => "quiz",
                PublicState::Locked { .. } => "locked",
            }
        }

        fn used(&self) -> u64 {
            self.get(TV).daily.used_secs
        }

        fn attempts(&self) -> u32 {
            self.get(TV).daily.overtime_attempts
        }
    }

    fn lg(app: &str) -> Seen<'_> {
        Seen { name: "LG", brand: Brand::Lg, power: Some(true), app: Some(app), page: None }
    }

    fn samsung(power: Option<bool>) -> Seen<'static> {
        Seen { name: "Samsung", brand: Brand::Samsung, power, app: None, page: None }
    }

    const BROWSER: &str = "com.webos.app.browser";

    #[test]
    fn child_cannot_undo_a_manual_lock() {
        let s = store("tay", json!({}));
        s.lock_now(TV, "Ăn cơm", None).unwrap();
        assert!(matches!(s.get(TV).state, PublicState::Locked { can_extra: false, .. }));
        assert!(s.request_extra_time(TV).is_err());
        assert_eq!(s.phase(), "locked");
    }

    #[test]
    fn extra_time_after_a_session_is_limited() {
        let s = store("xin", json!({"extra_request_bonus_mins": 15}));
        s.start(TV).unwrap();
        s.expire();
        assert_eq!(s.phase(), "locked");
        s.request_extra_time(TV).unwrap();
        let res = s.answer(TV, s.right()).unwrap();
        assert!(res.correct);
        let PublicState::Watching { remaining_secs, .. } = res.view.state else {
            panic!("phải là phiên có hạn")
        };
        assert!((890..=900).contains(&remaining_secs), "{remaining_secs}");
        s.expire();
        assert_eq!(s.phase(), "locked");
    }

    #[test]
    fn quiz_at_session_end_does_not_skip_the_lock() {
        let s = store("trung", json!({"watch_mins": 5, "quiz_enabled": true, "quiz_interval_mins": 5}));
        s.start(TV).unwrap();
        s.expire();
        assert_eq!(s.phase(), "locked");
    }

    #[test]
    fn bonus_always_gives_the_minutes() {
        let s = store("thuong", json!({"auto_daily": true, "weekday_limit_mins": 60, "weekend_limit_mins": 60}));
        s.edit(|e| e.today.used_secs = 100 * 60);
        assert_eq!(s.phase(), "locked");
        let v = s.add_bonus(TV, 15).unwrap();
        assert!(matches!(v.state, PublicState::Idle));
        assert_eq!(v.daily.remaining_mins, 15);
    }

    #[test]
    fn quiz_now_keeps_the_previous_state() {
        let s = store("ngay", json!({"auto_daily": true}));
        s.trigger_quiz_now(TV).unwrap();
        assert!(matches!(s.answer(TV, s.right()).unwrap().view.state, PublicState::Idle));
    }

    #[test]
    fn wrong_answer_locks_then_asks_again() {
        let s = store("sai", json!({"quiz_penalty_mins": 1}));
        s.trigger_quiz_now(TV).unwrap();
        assert!(!s.answer(TV, (s.right() + 1) % 4).unwrap().correct);
        assert_eq!(s.phase(), "locked");
        s.expire();
        assert_eq!(s.phase(), "quiz");
    }

    #[test]
    fn parent_mode_wins_and_blocks_sessions() {
        let s = store("bome", json!({"auto_daily": true}));
        s.set_parent_mode(TV, true, 120).unwrap();
        assert!(s.start(TV).is_err());
        s.observe(TV, lg("netflix"), 60, now_ms());
        assert_eq!(s.used(), 0);
    }

    #[test]
    fn browser_and_kidtv_are_counted() {
        let s = store("dem", json!({"auto_daily": true}));
        s.observe(TV, lg(BROWSER), 10, now_ms());
        s.observe(TV, Seen { page: Some(Page::Kid), ..lg(BROWSER) }, 10, now_ms());
        assert_eq!(s.used(), 20);
        s.observe(TV, Seen { page: Some(Page::Lock), ..lg(BROWSER) }, 10, now_ms());
        assert_eq!(s.used(), 20);
        assert_eq!(lock(&s.entries)[TV].today.app_secs["KidTiVi"], 10);
    }

    #[test]
    fn unknown_or_off_power_is_neither_counted_nor_locked() {
        let s = store("nguon", json!({"auto_daily": true}));
        s.observe(TV, samsung(None), 10, now_ms());
        s.observe(TV, samsung(Some(false)), 10, now_ms());
        assert_eq!(s.used(), 0);
        s.lock_now(TV, "", None).unwrap();
        assert!(s.observe(TV, samsung(None), 3, now_ms()).is_none());
    }

    #[test]
    fn browser_is_pulled_back_and_the_lock_page_is_left_alone() {
        let s = store("keo", json!({}));
        s.lock_now(TV, "", None).unwrap();
        let t = now_ms();
        assert_eq!(s.observe(TV, lg("netflix"), 3, t).unwrap().kind, EnforceKind::TvScreen);
        // Trang khóa đã hiện: để yên, không tính là cố mở
        let page = Seen { page: Some(Page::Lock), ..lg(BROWSER) };
        for i in 1..20 {
            assert!(s.observe(TV, page, 3, t + i * 3000).is_none());
        }
        assert_eq!(s.attempts(), 0);
        // Bé sang trang web khác trong trình duyệt: kéo về và tính một lần
        let again = s.observe(TV, lg(BROWSER), 3, t + 70_000).unwrap();
        assert!(!again.notify);
        assert_eq!(s.attempts(), 1);
        assert!(s.observe(TV, lg(BROWSER), 3, t + 73_000).is_none());
    }

    #[test]
    fn power_off_counts_only_real_attempts() {
        let s = store("samsung", json!({}));
        s.lock_now(TV, "", None).unwrap();
        let t = now_ms();
        // Màn hình đỏ không mở được trên Samsung: tắt tivi thay thế
        assert_eq!(s.observe(TV, samsung(Some(true)), 3, t).unwrap().kind, EnforceKind::PowerOff);
        assert!(s.observe(TV, samsung(Some(true)), 3, t + 3000).is_none());
        assert!(s.observe(TV, samsung(Some(false)), 3, t + 6000).is_none());
        assert_eq!(s.attempts(), 0);
        assert!(s.observe(TV, samsung(Some(true)), 3, t + 60_000).is_some());
        assert_eq!(s.attempts(), 1);
    }

    #[test]
    fn quiz_is_shown_even_when_locking_means_power_off() {
        let s = store("de", json!({"enforce_mode": "power_off"}));
        s.trigger_quiz_now(TV).unwrap();
        assert_eq!(s.observe(TV, lg("netflix"), 3, now_ms()).unwrap().kind, EnforceKind::TvScreen);
    }

    #[test]
    fn broken_file_uses_the_backup_or_fails_loudly() {
        let s = store("hong", json!({"weekday_limit_mins": 33}));
        let dir = s.path.parent().unwrap().to_owned();
        std::fs::write(&s.path, "{hỏng").unwrap();
        assert_eq!(GuardStore::open(&dir).unwrap().get(TV).config.weekday_limit_mins, 33);
        std::fs::write(&s.path, "{hỏng").unwrap();
        std::fs::remove_file(s.path.with_extension("bak")).unwrap();
        assert!(GuardStore::open(&dir).is_err());
    }

    #[test]
    fn old_rules_move_from_id_to_uid() {
        let s = store("chuyen", json!({"weekday_limit_mins": 33}));
        s.migrate(&[(TV.into(), "lg:moi".into())]).unwrap();
        assert_eq!(s.get("lg:moi").config.weekday_limit_mins, 33);
    }
}
