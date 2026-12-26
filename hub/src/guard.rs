//! Hẹn giờ xem tivi, tự đếm giờ hàng ngày (UTC+7), khung giờ ngủ/học, chế độ Bố Mẹ xem,
//! loại trừ App/HDMI, thống kê 7 ngày, cảnh báo Telegram và thử thách giải bài tập Lớp 1–5.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

const DEFAULT_MESSAGE: &str = "Hết giờ xem tivi rồi! Hãy nghỉ mắt nhé.";
const REENFORCE_MS: u64 = 15_000;
const FAST_REENFORCE_MS: u64 = 3_000;
const TELEGRAM_DEBOUNCE_MS: u64 = 120_000;
const VN_OFFSET_SECS: i64 = 7 * 3600;
const BROWSER_APP_IDS: &[&str] = &["com.webos.app.browser", "org.tizen.browser"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnforceMode {
    TvScreen,
    PowerOff,
    Pause,
}

impl Default for EnforceMode {
    fn default() -> Self {
        Self::TvScreen
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    Math,
    Vietnamese,
    English,
    Mixed,
}

impl Default for Subject {
    fn default() -> Self {
        Self::Math
    }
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
    },
    Locked {
        until_ms: u64,
        reason: String,
        message: String,
        resume_quiz: bool,
        watch_remaining_secs: u64,
        #[serde(default)]
        extra_reward: bool,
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
    Watching { remaining_secs: u64, next_quiz_secs: Option<u64> },
    QuizPending { question: PublicQuiz, watch_remaining_secs: u64, extra_reward: bool },
    Locked { remaining_secs: u64, reason: String, message: String, resume_quiz: bool, indefinite: bool },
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnforceKind {
    TvScreen,
    PowerOff,
    Pause,
    ToastOnly,
    KidTv,
}

pub struct EnforceAction {
    pub tv_id: String,
    pub message: String,
    pub kind: EnforceKind,
    pub notify: bool,
    pub telegram: Option<(String, String, String)>,
}

pub struct GuardStore {
    path: PathBuf,
    entries: Mutex<HashMap<String, Entry>>,
    last_enforce: Mutex<HashMap<String, u64>>,
    last_telegram: Mutex<HashMap<String, u64>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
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

fn mode_to_kind(mode: EnforceMode) -> EnforceKind {
    match mode {
        EnforceMode::TvScreen => EnforceKind::TvScreen,
        EnforceMode::PowerOff => EnforceKind::PowerOff,
        EnforceMode::Pause => EnforceKind::Pause,
    }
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
    true
}

fn daily_limit_mins(cfg: &GuardConfig, is_weekend: bool, bonus: u32) -> u32 {
    let base = if is_weekend { cfg.weekend_limit_mins } else { cfg.weekday_limit_mins };
    base.saturating_add(bonus)
}

impl GuardStore {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let path = dir.join("guard.json");
        let entries = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(e) => return Err(format!("Không đọc được {}: {e}", path.display())),
        };
        Ok(Self { path, entries: Mutex::new(entries), last_enforce: Mutex::default(), last_telegram: Mutex::default() })
    }

    fn save(&self, map: &HashMap<String, Entry>) -> Result<(), String> {
        tivi_core::write_private(&self.path, map).map_err(|e| format!("Không lưu được cấu hình hẹn giờ: {e}"))
    }

    fn active_parent_secs(entry: &Entry, now: u64) -> u64 {
        entry.parent_mode_until_ms.map_or(0, |u| u.saturating_sub(now) / 1000)
    }

    fn effective_block(entry: &Entry, now: u64) -> Option<(String, String, u64, bool)> {
        if Self::active_parent_secs(entry, now) > 0 {
            return None;
        }
        if let Some(m) = &entry.manual_lock {
            match m.until_ms {
                Some(u) if u > now => return Some((m.reason.clone(), m.message.clone(), (u - now) / 1000, false)),
                None => return Some((m.reason.clone(), m.message.clone(), 0, true)),
                _ => {}
            }
        }
        let (_, is_weekend, mins_of_day) = vn_clock(now);
        if let Some((reason, msg)) = schedule_block_reason(&entry.config, mins_of_day) {
            return Some((reason.into(), msg, 0, true));
        }
        if entry.config.auto_daily {
            let limit_secs = u64::from(daily_limit_mins(&entry.config, is_weekend, entry.today.bonus_mins)) * 60;
            if entry.today.used_secs >= limit_secs {
                let used_m = (entry.today.used_secs / 60) as u32;
                let msg = if entry.config.message == DEFAULT_MESSAGE {
                    format!("Con đã xem đủ {used_m} phút hôm nay rồi! Nghỉ mắt thôi nào.")
                } else {
                    entry.config.message.clone()
                };
                return Some(("Hết hạn mức xem hôm nay".into(), msg, 0, true));
            }
        }
        None
    }

    fn to_view(entry: &Entry, now: u64) -> GuardView {
        let (date, is_weekend, mins_of_day) = vn_clock(now);
        let used_secs = if entry.today.date == date { entry.today.used_secs } else { 0 };
        let bonus_mins = if entry.today.date == date { entry.today.bonus_mins } else { 0 };
        let extra_used = if entry.today.date == date { entry.today.extra_requests_used } else { 0 };
        let overtime = if entry.today.date == date { entry.today.overtime_attempts } else { 0 };
        let limit_mins = daily_limit_mins(&entry.config, is_weekend, bonus_mins);
        let used_mins = (used_secs / 60) as u32;
        let remaining_mins = limit_mins.saturating_sub(used_mins);
        let parent_mode_secs = Self::active_parent_secs(entry, now);
        let schedule_blocked = if parent_mode_secs == 0 {
            schedule_block_reason(&entry.config, mins_of_day).map(|(r, _)| r.to_owned())
        } else {
            None
        };

        let daily = DailySummary {
            date,
            is_weekend,
            used_mins,
            used_secs,
            limit_mins,
            remaining_mins,
            bonus_mins,
            extra_requests_left: entry.config.extra_requests_per_day.saturating_sub(extra_used),
            overtime_attempts: overtime,
            parent_mode_secs,
            schedule_blocked,
        };

        let state = match &entry.state {
            GuardState::QuizPending { question, watch_remaining_secs, extra_reward } => PublicState::QuizPending {
                question: PublicQuiz::from(question),
                watch_remaining_secs: *watch_remaining_secs,
                extra_reward: *extra_reward,
            },
            GuardState::Locked { until_ms, reason, message, resume_quiz, .. } if *until_ms > now => {
                PublicState::Locked {
                    remaining_secs: (until_ms - now) / 1000,
                    reason: reason.clone(),
                    message: message.clone(),
                    resume_quiz: *resume_quiz,
                    indefinite: false,
                }
            }
            _ => {
                if let Some((reason, message, rem, indefinite)) = Self::effective_block(entry, now) {
                    PublicState::Locked { remaining_secs: rem, reason, message, resume_quiz: false, indefinite }
                } else if let GuardState::Watching { ends_at_ms, next_quiz_at_ms } = &entry.state {
                    PublicState::Watching {
                        remaining_secs: ends_at_ms.saturating_sub(now) / 1000,
                        next_quiz_secs: next_quiz_at_ms.map(|t| t.saturating_sub(now) / 1000),
                    }
                } else {
                    PublicState::Idle
                }
            }
        };
        GuardView { config: entry.config.redacted(), state, daily }
    }

    pub fn get(&self, tv_id: &str) -> GuardView {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        let changed = ensure_today(entry, now);
        let view = Self::to_view(entry, now);
        if changed {
            let _ = self.save(&map);
        }
        view
    }

    pub fn telegram_creds(&self, tv_id: &str) -> Option<(String, String)> {
        let map = lock(&self.entries);
        let cfg = &map.get(tv_id)?.config;
        (!cfg.telegram_bot_token.is_empty() && !cfg.telegram_chat_id.is_empty())
            .then(|| (cfg.telegram_bot_token.clone(), cfg.telegram_chat_id.clone()))
    }

    pub fn set_config(&self, tv_id: &str, cfg: GuardConfig) -> Result<GuardView, String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
        let prev_tok = entry.config.telegram_bot_token.clone();
        entry.config = cfg.sanitize(&prev_tok);
        if let GuardState::Watching { ends_at_ms, .. } = entry.state {
            let next_quiz_at_ms = entry
                .config
                .quiz_enabled
                .then(|| now + u64::from(entry.config.quiz_interval_mins) * 60_000)
                .map(|t| t.min(ends_at_ms));
            entry.state = GuardState::Watching { ends_at_ms, next_quiz_at_ms };
        }
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        Ok(view)
    }

    pub fn start(&self, tv_id: &str) -> Result<GuardView, String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
        if matches!(entry.state, GuardState::Locked { .. } | GuardState::QuizPending { .. })
            || Self::effective_block(entry, now).is_some()
        {
            return Err("Tivi đang bị khóa hoặc chờ giải bài tập. Nhập mã PIN phụ huynh để mở khóa.".into());
        }
        let watch_ms = u64::from(entry.config.watch_mins) * 60_000;
        let ends_at_ms = now + watch_ms;
        let next_quiz_at_ms = entry
            .config
            .quiz_enabled
            .then(|| now + u64::from(entry.config.quiz_interval_mins) * 60_000)
            .filter(|t| *t <= ends_at_ms);
        entry.state = GuardState::Watching { ends_at_ms, next_quiz_at_ms };
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        Ok(view)
    }

    pub fn trigger_quiz_now(&self, tv_id: &str) -> Result<(GuardView, EnforceAction), String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
        let watch_remaining_secs = match entry.state {
            GuardState::Watching { ends_at_ms, .. } => ends_at_ms.saturating_sub(now) / 1000,
            GuardState::QuizPending { watch_remaining_secs, .. } => watch_remaining_secs,
            _ => u64::from(entry.config.watch_mins) * 60,
        };
        let question = generate_question(entry.config.grade, entry.config.subject);
        entry.state = GuardState::QuizPending { question, watch_remaining_secs, extra_reward: false };
        let action = EnforceAction {
            tv_id: tv_id.to_owned(),
            message: "Đến giờ giải 1 bài tập nhỏ để xem tiếp nhé!".into(),
            kind: mode_to_kind(entry.config.enforce_mode),
            notify: true,
            telegram: None,
        };
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        lock(&self.last_enforce).insert(tv_id.to_owned(), now);
        Ok((view, action))
    }

    /// Bé bấm "Con xin xem thêm" trên màn hình đỏ TV → hiện 1 bài tập, giải đúng sẽ cộng phút thưởng!
    pub fn request_extra_time(&self, tv_id: &str) -> Result<GuardView, String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
        if entry.today.extra_requests_used >= entry.config.extra_requests_per_day {
            return Err("Hôm nay con đã dùng hết lượt xin xem thêm rồi.".into());
        }
        let question = generate_question(entry.config.grade, entry.config.subject);
        entry.state = GuardState::QuizPending { question, watch_remaining_secs: 0, extra_reward: true };
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        Ok(view)
    }

    /// Thưởng thêm phút cho bé (+15p) và tự mở khóa nếu đang bị khóa do hết giờ.
    pub fn add_bonus(&self, tv_id: &str, mins: u32) -> Result<GuardView, String> {
        let mins = mins.clamp(1, 180);
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
        entry.today.bonus_mins = entry.today.bonus_mins.saturating_add(mins);
        entry.today.warned_10m = false;
        entry.today.warned_2m = false;
        entry.manual_lock = None;
        if let GuardState::Watching { ends_at_ms, next_quiz_at_ms } = entry.state {
            entry.state = GuardState::Watching { ends_at_ms: ends_at_ms + u64::from(mins) * 60_000, next_quiz_at_ms };
        } else if matches!(entry.state, GuardState::Locked { .. }) {
            entry.state = GuardState::Idle;
        }
        lock(&self.last_enforce).remove(tv_id);
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        Ok(view)
    }

    /// Chế độ Bố Mẹ xem (mặc định 120 phút): tạm miễn mọi giới hạn & không cộng giờ xem của con.
    pub fn set_parent_mode(&self, tv_id: &str, enable: bool, mins: u32) -> Result<GuardView, String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
        if enable {
            let dur = u64::from(mins.clamp(15, 480)) * 60_000;
            entry.parent_mode_until_ms = Some(now + dur);
            entry.manual_lock = None;
            entry.state = GuardState::Idle;
            lock(&self.last_enforce).remove(tv_id);
        } else {
            entry.parent_mode_until_ms = None;
        }
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        Ok(view)
    }

    /// Khóa TV ngay lập tức hoặc bắn cảnh báo đỏ tức thì lên TV (vd: "🍚 Ra ăn cơm").
    pub fn lock_now(
        &self,
        tv_id: &str,
        message: &str,
        mins: Option<u32>,
    ) -> Result<(GuardView, EnforceAction), String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
        entry.parent_mode_until_ms = None;
        let msg: String = message.trim().chars().take(160).collect();
        let msg = if msg.is_empty() { entry.config.message.clone() } else { msg };
        let until_ms = mins.filter(|m| *m > 0).map(|m| now + u64::from(m.min(480)) * 60_000);
        entry.manual_lock =
            Some(ManualLock { message: msg.clone(), reason: "Bố mẹ vừa khóa TV".into(), until_ms });
        entry.state = GuardState::Idle;
        let action = EnforceAction {
            tv_id: tv_id.to_owned(),
            message: msg,
            kind: mode_to_kind(entry.config.enforce_mode),
            notify: true,
            telegram: None,
        };
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        lock(&self.last_enforce).insert(tv_id.to_owned(), now);
        Ok((view, action))
    }

    pub fn stop(&self, tv_id: &str) -> Result<GuardView, String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
        entry.state = GuardState::Idle;
        entry.manual_lock = None;
        // Nếu đang bị khóa bởi lịch ngủ/học hoặc hết hạn mức ngày, bật tạm chế độ Bố Mẹ xem 30p để mở khóa thực sự
        if Self::effective_block(entry, now).is_some() {
            entry.parent_mode_until_ms = Some(now + 30 * 60_000);
        }
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        lock(&self.last_enforce).remove(tv_id);
        Ok(view)
    }

    pub fn answer(&self, tv_id: &str, choice: usize) -> Result<(AnswerResult, Option<EnforceAction>), String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
        let (question, watch_remaining_secs, extra_reward) = match &entry.state {
            GuardState::QuizPending { question, watch_remaining_secs, extra_reward } => {
                (question.clone(), *watch_remaining_secs, *extra_reward)
            }
            _ => return Err("Hiện không có bài tập nào đang chờ giải.".into()),
        };
        let expected = question.options.get(question.correct_index).cloned().unwrap_or_default();
        let mut action = None;
        let mut bonus_granted = 0;
        let correct = choice == question.correct_index;
        if correct {
            if extra_reward {
                bonus_granted = entry.config.extra_request_bonus_mins;
                entry.today.extra_requests_used += 1;
                entry.today.bonus_mins = entry.today.bonus_mins.saturating_add(bonus_granted);
                entry.today.warned_10m = false;
                entry.today.warned_2m = false;
                entry.manual_lock = None;
                entry.state = GuardState::Idle;
            } else if watch_remaining_secs == 0 {
                entry.state = GuardState::Idle;
            } else {
                let ends_at_ms = now + watch_remaining_secs * 1000;
                let next_quiz_at_ms = entry
                    .config
                    .quiz_enabled
                    .then(|| now + u64::from(entry.config.quiz_interval_mins) * 60_000)
                    .filter(|t| *t <= ends_at_ms);
                entry.state = GuardState::Watching { ends_at_ms, next_quiz_at_ms };
            }
            entry.daily_quiz_secs = 0;
            lock(&self.last_enforce).remove(tv_id);
        } else {
            let penalty = entry.config.quiz_penalty_mins;
            let until_ms = now + u64::from(penalty) * 60_000;
            let msg = format!("Trả lời chưa đúng! Khóa thêm {penalty} phút rồi thử lại nhé.");
            entry.state = GuardState::Locked {
                until_ms,
                reason: format!("Trả lời sai · Đáp án đúng: {expected}"),
                message: msg.clone(),
                resume_quiz: true,
                watch_remaining_secs,
                extra_reward,
            };
            action = Some(EnforceAction {
                tv_id: tv_id.to_owned(),
                message: msg,
                kind: mode_to_kind(entry.config.enforce_mode),
                notify: true,
                telegram: None,
            });
            lock(&self.last_enforce).insert(tv_id.to_owned(), now);
        }
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        Ok((AnswerResult { correct, expected, bonus_granted, view }, action))
    }

    pub fn is_blocked(&self, tv_id: &str) -> Option<String> {
        let now = now_ms();
        let map = lock(&self.entries);
        let entry = map.get(tv_id)?;
        match &entry.state {
            GuardState::QuizPending { .. } => {
                return Some("Tivi đang tạm khóa để giải bài tập. Giải đúng để xem tiếp!".into());
            }
            GuardState::Locked { until_ms, message, .. } if *until_ms > now => {
                let secs = (until_ms - now) / 1000;
                return Some(format!("{message} (Còn {:02}:{:02})", secs / 60, secs % 60));
            }
            _ => {}
        }
        if let Some((_, msg, secs, indefinite)) = Self::effective_block(entry, now) {
            return Some(if indefinite { msg } else { format!("{msg} (Còn {:02}:{:02})", secs / 60, secs % 60) });
        }
        None
    }

    pub fn report(&self, tv_id: &str) -> ReportView {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        ensure_today(entry, now);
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
        apps.sort_by(|a, b| b.mins.cmp(&a.mins));
        apps.truncate(12);

        ReportView {
            today_mins: (entry.today.used_secs / 60) as u32,
            limit_mins,
            overtime_today: entry.today.overtime_attempts,
            days,
            apps,
        }
    }

    fn make_telegram(
        entry: &Entry,
        tv_id: &str,
        now: u64,
        last_tg: &mut HashMap<String, u64>,
        text: String,
    ) -> Option<(String, String, String)> {
        if entry.config.telegram_bot_token.is_empty() || entry.config.telegram_chat_id.is_empty() {
            return None;
        }
        if now.saturating_sub(*last_tg.get(tv_id).unwrap_or(&0)) < TELEGRAM_DEBOUNCE_MS {
            return None;
        }
        last_tg.insert(tv_id.to_owned(), now);
        Some((entry.config.telegram_bot_token.clone(), entry.config.telegram_chat_id.clone(), text))
    }

    /// Gọi mỗi 3 giây cho từng TV từ vòng giám sát thực tế (đếm giờ, nhắc 10p/2p, kéo về màn đỏ/KidTiVi nhanh).
    pub fn observe_tv(
        &self,
        tv_id: &str,
        tv_name: &str,
        online: bool,
        power_on: bool,
        fg_app: Option<&str>,
        elapsed_secs: u64,
    ) -> Option<EnforceAction> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        let mut dirty = ensure_today(entry, now);

        if let Some(u) = entry.parent_mode_until_ms {
            if now >= u {
                entry.parent_mode_until_ms = None;
                dirty = true;
            } else {
                if dirty {
                    let _ = self.save(&map);
                }
                return None;
            }
        }
        if let Some(m) = &entry.manual_lock {
            if m.until_ms.is_some_and(|u| now >= u) {
                entry.manual_lock = None;
                dirty = true;
            }
        }
        if !online || !power_on {
            if dirty {
                let _ = self.save(&map);
            }
            return None;
        }

        let app_name = fg_app.unwrap_or("tv");
        let is_browser = BROWSER_APP_IDS.contains(&app_name);
        let is_excluded = entry.config.excluded_apps.iter().any(|a| a == app_name);
        if is_excluded {
            if dirty {
                let _ = self.save(&map);
            }
            return None;
        }

        // 1) Nếu đang bị khóa hoặc chờ bài tập mà TV mở app khác trình duyệt -> kéo về màn đỏ ngay (2–3s)
        let locked_msg = match &entry.state {
            GuardState::QuizPending { .. } => Some("Hãy giải xong bài tập để xem tiếp nhé!".to_owned()),
            GuardState::Locked { until_ms, message, .. } if *until_ms > now => Some(message.clone()),
            _ => Self::effective_block(entry, now).map(|(_, msg, _, _)| msg),
        };
        if let Some(msg) = locked_msg {
            let mut last = lock(&self.last_enforce);
            let interval = if fg_app.is_some() && !is_browser { FAST_REENFORCE_MS } else { REENFORCE_MS };
            if !is_browser && now.saturating_sub(*last.get(tv_id).unwrap_or(&0)) >= interval {
                last.insert(tv_id.to_owned(), now);
                entry.today.overtime_attempts += 1;
                let mut last_tg = lock(&self.last_telegram);
                let tg = Self::make_telegram(
                    entry,
                    tv_id,
                    now,
                    &mut last_tg,
                    format!(
                        "🚨 [{tv_name}] Bé vừa cố mở TV ({app_name}) trong lúc đang khóa! (Lần {} hôm nay)",
                        entry.today.overtime_attempts
                    ),
                );
                let kind = mode_to_kind(entry.config.enforce_mode);
                let _ = self.save(&map);
                return Some(EnforceAction {
                    tv_id: tv_id.to_owned(),
                    message: msg,
                    kind,
                    notify: false,
                    telegram: tg,
                });
            }
            if dirty {
                let _ = self.save(&map);
            }
            return None;
        }

        // 2) Khóa YouTube gốc -> tự chuyển sang KidTiVi trong 2–3 giây
        if entry.config.lock_youtube_to_kidtv && app_name == "youtube.leanback.v4" {
            let mut last = lock(&self.last_enforce);
            if now.saturating_sub(*last.get(tv_id).unwrap_or(&0)) >= FAST_REENFORCE_MS {
                last.insert(tv_id.to_owned(), now);
                return Some(EnforceAction {
                    tv_id: tv_id.to_owned(),
                    message: "Đang chuyển sang Kênh sạch KidTiVi!".into(),
                    kind: EnforceKind::KidTv,
                    notify: true,
                    telegram: None,
                });
            }
        }

        // 3) Tự động đếm giờ xem hàng ngày + nhắc trước 10p & 2p + bài tập định kỳ
        if entry.config.auto_daily && !is_browser {
            entry.today.used_secs += elapsed_secs;
            *entry.today.app_secs.entry(app_name.to_owned()).or_default() += elapsed_secs;
            dirty = true;

            let (_, is_weekend, _) = vn_clock(now);
            let limit_secs = u64::from(daily_limit_mins(&entry.config, is_weekend, entry.today.bonus_mins)) * 60;
            let rem_secs = limit_secs.saturating_sub(entry.today.used_secs);

            if rem_secs == 0 {
                let used_m = (entry.today.used_secs / 60) as u32;
                let msg = format!("Con đã xem đủ {used_m} phút hôm nay rồi! Nghỉ mắt thôi nào.");
                let mut last_tg = lock(&self.last_telegram);
                let tg = Self::make_telegram(entry, tv_id, now, &mut last_tg, format!("⏰ [{tv_name}] {msg}"));
                let kind = mode_to_kind(entry.config.enforce_mode);
                let _ = self.save(&map);
                lock(&self.last_enforce).insert(tv_id.to_owned(), now);
                return Some(EnforceAction { tv_id: tv_id.to_owned(), message: msg, kind, notify: true, telegram: tg });
            }

            if entry.config.warn_2m && !entry.today.warned_2m && rem_secs <= 120 {
                entry.today.warned_2m = true;
                let _ = self.save(&map);
                return Some(EnforceAction {
                    tv_id: tv_id.to_owned(),
                    message: "⏰ Còn 2 phút nữa sẽ hết giờ xem TV hôm nay nhé!".into(),
                    kind: EnforceKind::ToastOnly,
                    notify: true,
                    telegram: None,
                });
            }
            if entry.config.warn_10m && !entry.today.warned_10m && rem_secs <= 600 && rem_secs > 120 {
                entry.today.warned_10m = true;
                let _ = self.save(&map);
                return Some(EnforceAction {
                    tv_id: tv_id.to_owned(),
                    message: "⏰ Còn 10 phút nữa hết giờ xem TV hôm nay!".into(),
                    kind: EnforceKind::ToastOnly,
                    notify: true,
                    telegram: None,
                });
            }

            if entry.config.quiz_enabled && matches!(entry.state, GuardState::Idle) {
                entry.daily_quiz_secs += elapsed_secs;
                let interval_secs = u64::from(entry.config.quiz_interval_mins) * 60;
                if entry.daily_quiz_secs >= interval_secs {
                    entry.daily_quiz_secs = 0;
                    let question = generate_question(entry.config.grade, entry.config.subject);
                    entry.state = GuardState::QuizPending { question, watch_remaining_secs: 0, extra_reward: false };
                    let kind = mode_to_kind(entry.config.enforce_mode);
                    let _ = self.save(&map);
                    lock(&self.last_enforce).insert(tv_id.to_owned(), now);
                    return Some(EnforceAction {
                        tv_id: tv_id.to_owned(),
                        message: "Đến giờ giải 1 bài tập nhỏ để xem tiếp nhé!".into(),
                        kind,
                        notify: true,
                        telegram: None,
                    });
                }
            }
        }

        if dirty {
            let _ = self.save(&map);
        }
        None
    }

    /// Gọi mỗi giây bởi tác vụ nền để cập nhật đồng hồ phiên và hết giờ phạt.
    pub fn tick(&self) -> Vec<EnforceAction> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let mut last = lock(&self.last_enforce);
        let mut actions = Vec::new();
        let mut dirty = false;

        for (tv_id, entry) in map.iter_mut() {
            if ensure_today(entry, now) {
                dirty = true;
            }
            match entry.state.clone() {
                GuardState::Idle => {}
                GuardState::Watching { ends_at_ms, next_quiz_at_ms } => {
                    if let Some(quiz_at) = next_quiz_at_ms {
                        if now >= quiz_at && (now < ends_at_ms || quiz_at == ends_at_ms) {
                            let rem = ends_at_ms.saturating_sub(now) / 1000;
                            let question = generate_question(entry.config.grade, entry.config.subject);
                            entry.state =
                                GuardState::QuizPending { question, watch_remaining_secs: rem, extra_reward: false };
                            actions.push(EnforceAction {
                                tv_id: tv_id.clone(),
                                message: "Đến giờ giải 1 bài tập nhỏ để xem tiếp nhé!".into(),
                                kind: mode_to_kind(entry.config.enforce_mode),
                                notify: true,
                                telegram: None,
                            });
                            last.insert(tv_id.clone(), now);
                            dirty = true;
                            continue;
                        }
                    }
                    if now >= ends_at_ms {
                        let until_ms = now + u64::from(entry.config.lock_mins) * 60_000;
                        let msg = entry.config.message.clone();
                        entry.state = GuardState::Locked {
                            until_ms,
                            reason: "Hết giờ xem tivi".into(),
                            message: msg.clone(),
                            resume_quiz: false,
                            watch_remaining_secs: 0,
                            extra_reward: false,
                        };
                        let mut last_tg = lock(&self.last_telegram);
                        let tg = Self::make_telegram(
                            entry,
                            tv_id,
                            now,
                            &mut last_tg,
                            format!("⏰ Hết giờ hẹn xem TV: {msg}"),
                        );
                        actions.push(EnforceAction {
                            tv_id: tv_id.clone(),
                            message: msg,
                            kind: mode_to_kind(entry.config.enforce_mode),
                            notify: true,
                            telegram: tg,
                        });
                        last.insert(tv_id.clone(), now);
                        dirty = true;
                    }
                }
                GuardState::QuizPending { .. } => {}
                GuardState::Locked { until_ms, resume_quiz, watch_remaining_secs, extra_reward, .. } => {
                    if now >= until_ms {
                        if resume_quiz {
                            let question = generate_question(entry.config.grade, entry.config.subject);
                            entry.state = GuardState::QuizPending { question, watch_remaining_secs, extra_reward };
                        } else {
                            entry.state = GuardState::Idle;
                            last.remove(tv_id);
                        }
                        dirty = true;
                    }
                }
            }
        }
        if dirty {
            let _ = self.save(&map);
        }
        actions
    }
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
}
