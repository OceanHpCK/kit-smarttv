//! Hẹn giờ xem tivi, khóa đếm ngược và thử thách giải bài tập (Toán, Tiếng Việt, Tiếng Anh lớp 1–5).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

const DEFAULT_MESSAGE: &str = "Hết giờ xem tivi rồi! Hãy nghỉ ngơi nhé.";
const REENFORCE_MS: u64 = 15_000;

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
    pub watch_mins: u32,
    pub lock_mins: u32,
    pub message: String,
    pub enforce_mode: EnforceMode,
    pub quiz_enabled: bool,
    pub quiz_interval_mins: u32,
    pub quiz_penalty_mins: u32,
    pub grade: u8,
    pub subject: Subject,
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
        }
    }
}

impl GuardConfig {
    pub fn sanitize(mut self) -> Self {
        self.watch_mins = self.watch_mins.clamp(1, 480);
        self.lock_mins = self.lock_mins.clamp(1, 480);
        self.quiz_interval_mins = self.quiz_interval_mins.clamp(1, 120);
        self.quiz_penalty_mins = self.quiz_penalty_mins.clamp(1, 60);
        self.grade = self.grade.clamp(1, 5);
        let msg: String = self.message.trim().chars().take(160).collect();
        self.message = if msg.is_empty() { DEFAULT_MESSAGE.into() } else { msg };
        self
    }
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
    },
    Locked {
        until_ms: u64,
        reason: String,
        message: String,
        resume_quiz: bool,
        watch_remaining_secs: u64,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    config: GuardConfig,
    #[serde(default)]
    state: GuardState,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum PublicState {
    Idle,
    Watching { remaining_secs: u64, next_quiz_secs: Option<u64> },
    QuizPending { question: PublicQuiz, watch_remaining_secs: u64 },
    Locked { remaining_secs: u64, reason: String, message: String, resume_quiz: bool },
}

#[derive(Clone, Debug, Serialize)]
pub struct GuardView {
    pub config: GuardConfig,
    pub state: PublicState,
}

#[derive(Clone, Debug, Serialize)]
pub struct AnswerResult {
    pub correct: bool,
    pub expected: String,
    pub view: GuardView,
}

pub struct EnforceAction {
    pub tv_id: String,
    pub message: String,
    pub mode: EnforceMode,
    pub notify: bool,
}

pub struct GuardStore {
    path: PathBuf,
    entries: Mutex<HashMap<String, Entry>>,
    last_enforce: Mutex<HashMap<String, u64>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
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

impl GuardStore {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let path = dir.join("guard.json");
        let entries = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(e) => return Err(format!("Không đọc được {}: {e}", path.display())),
        };
        Ok(Self { path, entries: Mutex::new(entries), last_enforce: Mutex::default() })
    }

    fn save(&self, map: &HashMap<String, Entry>) -> Result<(), String> {
        tivi_core::write_private(&self.path, map).map_err(|e| format!("Không lưu được cấu hình hẹn giờ: {e}"))
    }

    fn to_view(entry: &Entry, now: u64) -> GuardView {
        let state = match &entry.state {
            GuardState::Idle => PublicState::Idle,
            GuardState::Watching { ends_at_ms, next_quiz_at_ms } => PublicState::Watching {
                remaining_secs: ends_at_ms.saturating_sub(now) / 1000,
                next_quiz_secs: next_quiz_at_ms.map(|t| t.saturating_sub(now) / 1000),
            },
            GuardState::QuizPending { question, watch_remaining_secs } => PublicState::QuizPending {
                question: PublicQuiz::from(question),
                watch_remaining_secs: *watch_remaining_secs,
            },
            GuardState::Locked { until_ms, reason, message, resume_quiz, .. } => PublicState::Locked {
                remaining_secs: until_ms.saturating_sub(now) / 1000,
                reason: reason.clone(),
                message: message.clone(),
                resume_quiz: *resume_quiz,
            },
        };
        GuardView { config: entry.config.clone(), state }
    }

    pub fn get(&self, tv_id: &str) -> GuardView {
        let now = now_ms();
        let map = lock(&self.entries);
        match map.get(tv_id) {
            Some(entry) => Self::to_view(entry, now),
            None => Self::to_view(&Entry::default(), now),
        }
    }

    pub fn set_config(&self, tv_id: &str, cfg: GuardConfig) -> Result<GuardView, String> {
        let cfg = cfg.sanitize();
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        entry.config = cfg;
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
        if matches!(entry.state, GuardState::Locked { .. } | GuardState::QuizPending { .. }) {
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

    /// Kích hoạt ngay 1 bài tập (để phụ huynh kiểm tra hoặc yêu cầu bé giải ngay).
    pub fn trigger_quiz_now(&self, tv_id: &str) -> Result<(GuardView, EnforceAction), String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        if matches!(entry.state, GuardState::Locked { .. }) {
            return Err("Tivi đang bị khóa đếm ngược.".into());
        }
        let watch_remaining_secs = match entry.state {
            GuardState::Watching { ends_at_ms, .. } => ends_at_ms.saturating_sub(now) / 1000,
            GuardState::QuizPending { watch_remaining_secs, .. } => watch_remaining_secs,
            _ => u64::from(entry.config.watch_mins) * 60,
        };
        let question = generate_question(entry.config.grade, entry.config.subject);
        entry.state = GuardState::QuizPending { question, watch_remaining_secs };
        let action = EnforceAction {
            tv_id: tv_id.to_owned(),
            message: "Đến giờ giải 1 bài tập nhỏ để xem tiếp nhé!".into(),
            mode: entry.config.enforce_mode,
            notify: true,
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
        entry.state = GuardState::Idle;
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        lock(&self.last_enforce).remove(tv_id);
        Ok(view)
    }

    pub fn answer(&self, tv_id: &str, choice: usize) -> Result<(AnswerResult, Option<EnforceAction>), String> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let entry = map.entry(tv_id.to_owned()).or_default();
        let (question, watch_remaining_secs) = match &entry.state {
            GuardState::QuizPending { question, watch_remaining_secs } => (question.clone(), *watch_remaining_secs),
            _ => return Err("Hiện không có bài tập nào đang chờ giải.".into()),
        };
        let expected = question.options.get(question.correct_index).cloned().unwrap_or_default();
        let mut action = None;
        let correct = choice == question.correct_index;
        if correct {
            if watch_remaining_secs == 0 {
                entry.state = GuardState::Idle;
            } else {
                let ends_at_ms = now + watch_remaining_secs * 1000;
                let next_quiz_at_ms = entry
                    .config
                    .quiz_enabled
                    .then(|| now + u64::from(entry.config.quiz_interval_mins) * 60_000)
                    .filter(|t| *t < ends_at_ms);
                entry.state = GuardState::Watching { ends_at_ms, next_quiz_at_ms };
            }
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
            };
            action = Some(EnforceAction {
                tv_id: tv_id.to_owned(),
                message: msg,
                mode: entry.config.enforce_mode,
                notify: true,
            });
            lock(&self.last_enforce).insert(tv_id.to_owned(), now);
        }
        let view = Self::to_view(entry, now);
        self.save(&map)?;
        Ok((AnswerResult { correct, expected, view }, action))
    }

    pub fn is_blocked(&self, tv_id: &str) -> Option<String> {
        let now = now_ms();
        let map = lock(&self.entries);
        match &map.get(tv_id)?.state {
            GuardState::QuizPending { .. } => Some("Tivi đang tạm khóa để giải bài tập. Giải đúng để xem tiếp!".into()),
            GuardState::Locked { until_ms, message, .. } if *until_ms > now => {
                let secs = (until_ms - now) / 1000;
                Some(format!("{message} (Còn {:02}:{:02})", secs / 60, secs % 60))
            }
            _ => None,
        }
    }

    /// Gọi mỗi giây bởi tác vụ nền để cập nhật trạng thái và trả về các lệnh cần áp xuống TV.
    pub fn tick(&self) -> Vec<EnforceAction> {
        let now = now_ms();
        let mut map = lock(&self.entries);
        let mut last = lock(&self.last_enforce);
        let mut actions = Vec::new();
        let mut dirty = false;

        for (tv_id, entry) in map.iter_mut() {
            match entry.state.clone() {
                GuardState::Idle => {}
                GuardState::Watching { ends_at_ms, next_quiz_at_ms } => {
                    if let Some(quiz_at) = next_quiz_at_ms {
                        if now >= quiz_at && (now < ends_at_ms || quiz_at == ends_at_ms) {
                            let rem = ends_at_ms.saturating_sub(now) / 1000;
                            let question = generate_question(entry.config.grade, entry.config.subject);
                            entry.state = GuardState::QuizPending { question, watch_remaining_secs: rem };
                            actions.push(EnforceAction {
                                tv_id: tv_id.clone(),
                                message: "Đến giờ giải 1 bài tập nhỏ để xem tiếp nhé!".into(),
                                mode: entry.config.enforce_mode,
                                notify: true,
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
                        };
                        actions.push(EnforceAction {
                            tv_id: tv_id.clone(),
                            message: msg,
                            mode: entry.config.enforce_mode,
                            notify: true,
                        });
                        last.insert(tv_id.clone(), now);
                        dirty = true;
                    }
                }
                GuardState::QuizPending { .. } => {
                    if matches!(entry.config.enforce_mode, EnforceMode::PowerOff | EnforceMode::TvScreen)
                        && now.saturating_sub(*last.get(tv_id).unwrap_or(&0)) >= REENFORCE_MS
                    {
                        actions.push(EnforceAction {
                            tv_id: tv_id.clone(),
                            message: "Hãy giải xong bài tập để xem tiếp nhé!".into(),
                            mode: entry.config.enforce_mode,
                            notify: false,
                        });
                        last.insert(tv_id.clone(), now);
                    }
                }
                GuardState::Locked { until_ms, resume_quiz, watch_remaining_secs, message, .. } => {
                    if now >= until_ms {
                        if resume_quiz {
                            let question = generate_question(entry.config.grade, entry.config.subject);
                            entry.state = GuardState::QuizPending { question, watch_remaining_secs };
                        } else {
                            entry.state = GuardState::Idle;
                            last.remove(tv_id);
                        }
                        dirty = true;
                    } else if matches!(entry.config.enforce_mode, EnforceMode::PowerOff | EnforceMode::TvScreen)
                        && now.saturating_sub(*last.get(tv_id).unwrap_or(&0)) >= REENFORCE_MS
                    {
                        actions.push(EnforceAction {
                            tv_id: tv_id.clone(),
                            message,
                            mode: entry.config.enforce_mode,
                            notify: false,
                        });
                        last.insert(tv_id.clone(), now);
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
