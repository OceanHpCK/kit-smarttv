//! Lõi điều khiển tivi Samsung, LG, Xiaomi/Redmi, không phụ thuộc giao diện.
//! Dùng chung cho app (`src-tauri`) và bộ trung tâm (`hub`).
//!
//! Trước mỗi lần kết nối đều kiểm tra đúng chiếc tivi đã lưu, vì IP do DHCP cấp có thể
//! đã chuyển sang một thiết bị khác.

mod lg;
mod net;
mod samsung;
mod ws;
mod xiaomi;

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;

/// Lỗi là câu tiếng Việt hiện thẳng cho người dùng.
pub type Result<T> = std::result::Result<T, String>;

pub(crate) const NOT_FOUND: &str = "Không thấy tivi. Tivi đang tắt, khác mạng hoặc đã đổi IP: bấm Tìm tivi.";

pub(crate) const NOT_ALLOWED: &str = "Tivi chưa cho phép. Bấm lại rồi chọn Cho phép trên tivi.";
/// Đợi lệnh khác tới cùng tivi xong trong bao lâu khi hỏi trạng thái.
const BUSY: std::time::Duration = std::time::Duration::from_secs(3);
const LOST: &str = "Mất kết nối với tivi, thử bấm lại.";

/// IP của máy này trong Wi-Fi hoặc mạng dây.
pub use net::local_ip;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Brand {
    Samsung,
    Lg,
    Xiaomi,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tv {
    pub id: String,
    pub brand: Brand,
    pub name: String,
    pub ip: Ipv4Addr,
    /// Mã máy: DUID của Samsung, `lg:…` của LG, `mac:…` hoặc `ip:…` của Xiaomi.
    pub uid: String,
    /// Dùng để bật từ xa. LG có cả mạng dây và Wi-Fi nên có thể gồm hai địa chỉ, cách nhau dấu phẩy.
    #[serde(default)]
    pub mac: Option<String>,
    /// Token Samsung hoặc khóa LG, tivi cấp sau khi người dùng chọn Cho phép.
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub ports: Ports,
    /// Ứng dụng người dùng tự thêm (hữu ích khi Samsung không trả danh sách đầy đủ).
    #[serde(default)]
    pub extra_apps: Vec<App>,
}

/// Cổng của tivi. Chỉ khác mặc định khi kiểm tra với tivi giả lập.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ports {
    pub rest: u16,
    pub ws: u16,
    pub xiaomi: u16,
    pub lg_tls: u16,
    pub lg: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Ports { rest: 8001, ws: 8002, xiaomi: 6095, lg_tls: 3001, lg: 3000 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeInfo {
    pub volume: u8,
    pub muted: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiagReport {
    pub id: String,
    pub name: String,
    pub brand: Brand,
    pub ip: Ipv4Addr,
    pub ports_open: Vec<u16>,
    pub online: bool,
    pub paired: bool,
    pub power: Option<String>,
    pub foreground_app: Option<String>,
    pub hint: String,
}

/// Trạng thái một tivi để hiện lên giao diện (không bao giờ chứa token).
#[derive(Clone, Debug, Serialize)]
pub struct View {
    pub id: String,
    pub name: String,
    pub brand: Brand,
    pub ip: Ipv4Addr,
    pub keys: Vec<&'static str>,
    pub paired: bool,
    pub online: bool,
    /// "on", "standby", hoặc None khi tivi không cho biết.
    pub power: Option<String>,
    pub has_inputs: bool,
    pub has_text: bool,
    pub foreground_app: Option<String>,
    pub volume: Option<VolumeInfo>,
    /// Vì sao chưa khóa được tivi này; None khi khóa được.
    pub lock_note: Option<&'static str>,
}

const NO_LOCK_XIAOMI: &str = "Tivi Xiaomi/Redmi không cho biết màn hình đang bật hay tắt, nên hub chỉ điều khiển được, chưa khóa và đếm giờ được.";
const NO_LOCK_UNPAIRED: &str = "Chưa ghép nối nên chưa khóa được: bấm một phím bất kỳ rồi chọn Cho phép trên tivi.";
const NO_LOCK_SAMSUNG: &str =
    "Tivi Samsung này không cho biết đang bật hay tắt, nên hub chỉ điều khiển được, chưa khóa và đếm giờ được.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Found {
    pub found: usize,
    pub added: usize,
    pub moved: usize,
}

/// Kết nối điều khiển đang mở. LG gửi phím qua một kết nối phụ, mở khi cần.
pub(crate) struct Conn {
    main: ws::Socket,
    pointer: Option<ws::Socket>,
    last_id: u64,
}

impl Conn {
    fn new(main: ws::Socket) -> Conn {
        Conn { main, pointer: None, last_id: 0 }
    }
}

pub(crate) struct Opened {
    conn: Conn,
    /// Token hoặc khóa mới, và MAC mới biết, cần lưu lại.
    token: Option<String>,
    mac: Option<String>,
}

pub(crate) enum Fail {
    /// Kết nối đứt: nối lại rồi thử lần nữa.
    Lost,
    /// Tivi trả lời là không làm.
    Refused(String),
}

/// Lệnh đi qua kết nối điều khiển. Samsung chỉ dùng `Key`.
#[derive(Clone, Copy)]
pub(crate) enum Op<'a> {
    Key(&'a str),
    PowerState,
    Off,
    Apps,
    Launch(&'a str),
    Inputs,
    SwitchInput(&'a str),
    Text(&'a str),
    Toast(&'a str),
    OpenUrl(&'a str),
    ForegroundApp,
    GetVolume,
    SetVolume(u8),
    SetMute(bool),
}

type Slot = Arc<AsyncMutex<Option<Conn>>>;

pub struct Remote {
    path: PathBuf,
    tvs: Mutex<Vec<Tv>>,
    conns: Mutex<HashMap<String, Slot>>,
    scanning: AsyncMutex<()>,
    http: reqwest::Client,
    ports: Ports,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Remote {
    pub fn open(path: impl AsRef<Path>) -> Result<Remote> {
        Self::with_ports(path, Ports::default())
    }

    /// Như `open`, nhưng dò tivi ở các cổng khác (dùng cho kiểm tra).
    pub fn with_ports(path: impl AsRef<Path>, ports: Ports) -> Result<Remote> {
        let path = path.as_ref().to_path_buf();
        let tvs = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw)
                .map_err(|e| format!("File danh sách tivi bị hỏng ({}): {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("Không đọc được danh sách tivi: {e}")),
        };
        Ok(Remote {
            path,
            tvs: Mutex::new(tvs),
            conns: Mutex::default(),
            scanning: AsyncMutex::new(()),
            http: net::client()?,
            ports,
        })
    }

    /// Sửa danh sách rồi lưu; lưu hỏng thì giữ nguyên danh sách cũ.
    fn edit<R>(&self, change: impl FnOnce(&mut Vec<Tv>) -> Result<R>) -> Result<R> {
        let mut tvs = lock(&self.tvs);
        let mut next = tvs.clone();
        let out = change(&mut next)?;
        write_private(&self.path, &next).map_err(|e| format!("Không lưu được danh sách tivi: {e}"))?;
        *tvs = next;
        Ok(out)
    }

    fn get(&self, id: &str) -> Result<Tv> {
        lock(&self.tvs).iter().find(|t| t.id == id).cloned().ok_or_else(|| "Không có tivi này.".into())
    }

    fn slot(&self, id: &str) -> Slot {
        lock(&self.conns).entry(id.into()).or_default().clone()
    }

    fn drop_conn(&self, id: &str) {
        lock(&self.conns).remove(id);
    }

    /// Bỏ mọi kết nối cũ. Gọi khi app trở lại màn hình: lúc điện thoại ngủ, kết nối có thể
    /// đã đứt mà không báo, khiến phím bấm đầu tiên bị mất.
    pub fn reset(&self) {
        lock(&self.conns).clear();
    }

    /// Mã máy và hãng của tivi. Mã máy không đổi khi gỡ rồi thêm lại tivi.
    pub fn identity(&self, id: &str) -> Result<(String, Brand)> {
        self.get(id).map(|tv| (tv.uid, tv.brand))
    }

    /// Cặp (id, mã máy) của mọi tivi đã lưu.
    pub fn identities(&self) -> Vec<(String, String)> {
        lock(&self.tvs).iter().map(|t| (t.id.clone(), t.uid.clone())).collect()
    }

    /// Trạng thái hiện tại của một tivi.
    pub async fn look(&self, id: &str) -> Result<View> {
        Ok(self.view(&self.get(id)?).await)
    }

    pub async fn list(&self) -> Vec<View> {
        let tvs = lock(&self.tvs).clone();
        futures_util::future::join_all(tvs.iter().map(|tv| self.view(tv))).await
    }

    async fn view(&self, tv: &Tv) -> View {
        let (online, power, keys, foreground_app, volume) = match tv.brand {
            Brand::Samsung => {
                let dev = samsung::device(&self.http, tv).await;
                (dev.is_some(), dev.and_then(|d| d.power), samsung::KEYS, None, None)
            }
            Brand::Lg => {
                let (online, power, fg, vol) = self.lg_state(tv).await;
                (online, power, lg::KEYS, fg, vol)
            }
            // Cổng 6095 vẫn trả lời khi tivi ở chế độ chờ nên không biết màn hình có bật không
            Brand::Xiaomi => (xiaomi::is_ours(&self.http, tv).await, None, xiaomi::KEYS, None, None),
        };
        if !online {
            self.drop_conn(&tv.id);
        }
        let paired = tv.brand == Brand::Xiaomi || self.get(&tv.id).is_ok_and(|t| t.token.is_some());
        let lock_note = match tv.brand {
            Brand::Xiaomi => Some(NO_LOCK_XIAOMI),
            _ if !paired => Some(NO_LOCK_UNPAIRED),
            Brand::Samsung if online && power.is_none() => Some(NO_LOCK_SAMSUNG),
            _ => None,
        };
        View {
            id: tv.id.clone(),
            name: tv.name.clone(),
            brand: tv.brand,
            ip: tv.ip,
            keys: keys.iter().map(|k| k.0).collect(),
            paired,
            online,
            power,
            has_inputs: tv.brand == Brand::Lg,
            has_text: tv.brand == Brand::Lg,
            foreground_app,
            volume,
            lock_note,
        }
    }

    /// Đang trả lời hay không, "on"/"standby", app đang mở và âm lượng nếu biết. Không bao giờ làm tivi hiện câu hỏi ghép nối.
    async fn lg_state(&self, tv: &Tv) -> (bool, Option<String>, Option<String>, Option<VolumeInfo>) {
        let slot = self.slot(&tv.id);
        // Nơi khác đang hỏi cùng lúc thì đợi một chút. Bận lâu nghĩa là đang chờ người dùng chọn Cho phép.
        let busy = tv.token.is_none() || tokio::time::timeout(BUSY, slot.lock()).await.is_err();
        if busy {
            return (lg::hello(tv).await.is_some(), None, None, None);
        }
        match self.run(&tv.id, false, Op::PowerState).await {
            Ok(state) => {
                let power = state.as_str().map(str::to_owned);
                let (fg, vol) = if power.as_deref() == Some("standby") {
                    (None, None)
                } else {
                    let fg = self
                        .run(&tv.id, false, Op::ForegroundApp)
                        .await
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned));
                    let vol = self
                        .run(&tv.id, false, Op::GetVolume)
                        .await
                        .ok()
                        .and_then(|v| serde_json::from_value::<VolumeInfo>(v).ok());
                    (fg, vol)
                };
                (true, power, fg, vol)
            }
            Err(e) if e == lg::NEED_PAIRING => {
                // Khóa đã bị gỡ trên tivi: chờ người dùng bấm phím rồi mới hỏi lại
                let _ = self.learn(&tv.id, |t| t.token = None);
                (true, None, None, None)
            }
            Err(_) => (false, None, None, None),
        }
    }

    fn learn(&self, id: &str, change: impl FnOnce(&mut Tv)) -> Result<()> {
        self.edit(|tvs| {
            if let Some(tv) = tvs.iter_mut().find(|t| t.id == id) {
                change(tv);
            }
            Ok(())
        })
    }

    pub async fn key(&self, id: &str, key: &str) -> Result<()> {
        let tv = self.get(id)?;
        let keys = match tv.brand {
            Brand::Samsung => samsung::KEYS,
            Brand::Lg => lg::KEYS,
            Brand::Xiaomi => xiaomi::KEYS,
        };
        let code = keys.iter().find(|k| k.0 == key).ok_or("Tivi này không có phím đó.")?.1;
        if tv.brand == Brand::Xiaomi {
            return xiaomi::key(&self.http, &tv, code).await;
        }
        self.run(id, true, Op::Key(code)).await.map(|_| ())
    }

    /// Chạy lệnh qua kết nối điều khiển (Samsung, LG), tự mở và mở lại khi cần.
    /// `ask`: cho phép tivi hiện câu hỏi ghép nối.
    async fn run(&self, id: &str, ask: bool, op: Op<'_>) -> Result<Value> {
        let slot = self.slot(id);
        let mut slot = slot.lock().await;
        for _ in 0..2 {
            let tv = self.get(id)?; // đọc lại: lệnh trước có thể vừa nhận token
            if !slot.as_ref().is_some_and(|c| c.main.alive()) {
                *slot = None;
                let new = match tv.brand {
                    Brand::Lg => lg::open(&tv, ask).await?,
                    _ => samsung::open(&self.http, &tv, ask).await?,
                };
                if (new.token.is_some() && new.token != tv.token) || (new.mac.is_some() && new.mac != tv.mac) {
                    self.learn(id, |t| {
                        t.token = new.token.or(t.token.take());
                        t.mac = new.mac.or(t.mac.take());
                    })?;
                }
                *slot = Some(new.conn);
            }
            let Some(conn) = slot.as_mut() else { break };
            let done = match (tv.brand, op) {
                (Brand::Lg, op) => lg::run(conn, &tv, op).await,
                (_, Op::Key(code)) => samsung::key(conn, code).await.map(|_| Value::Null),
                _ => Err(Fail::Refused("Tivi này không có lệnh đó.".into())),
            };
            match done {
                Ok(value) => return Ok(value),
                Err(Fail::Refused(why)) => return Err(why),
                Err(Fail::Lost) => *slot = None,
            }
        }
        Err(LOST.into())
    }

    /// Bật hoặc tắt. Trả về câu thông báo cho người dùng.
    pub async fn power(&self, id: &str) -> Result<&'static str> {
        const SENT: &str = "Đã gửi lệnh nguồn";
        let tv = self.get(id)?;
        match tv.brand {
            Brand::Samsung if samsung::device(&self.http, &tv).await.is_some() => {
                return self.run(id, true, Op::Key("KEY_POWER")).await.map(|_| SENT);
            }
            Brand::Xiaomi if xiaomi::is_ours(&self.http, &tv).await => {
                return xiaomi::key(&self.http, &tv, "power").await.map(|_| SENT);
            }
            // LG ở chế độ chờ vẫn có thể trả lời, nên phải hỏi trạng thái
            Brand::Lg => match self.run(id, true, Op::PowerState).await {
                Ok(state) if state != "standby" => return self.run(id, true, Op::Off).await.map(|_| SENT),
                Err(e) if e != NOT_FOUND => return Err(e),
                _ => {}
            },
            _ => {}
        }
        // Đọc lại: MAC của LG chỉ biết sau khi kết nối
        net::wake_on_lan(self.get(id)?.mac.as_deref(), tv.ip).await?;
        Ok("Đã gửi tín hiệu bật tivi")
    }

    /// Chỉ tắt tivi nếu đang bật (không bao giờ vô tình bật lại tivi đang tắt).
    pub async fn power_off(&self, id: &str) -> Result<()> {
        let tv = self.get(id)?;
        match tv.brand {
            Brand::Samsung => {
                if let Some(dev) = samsung::device(&self.http, &tv).await {
                    if dev.power.as_deref() == Some("on") {
                        let _ = self.run(id, false, Op::Key("KEY_POWER")).await;
                    }
                }
                Ok(())
            }
            Brand::Lg => {
                if tv.token.is_none() {
                    return Ok(());
                }
                if let Ok(state) = self.run(id, false, Op::PowerState).await {
                    if state != "standby" {
                        let _ = self.run(id, false, Op::Off).await;
                    }
                }
                Ok(())
            }
            // Phím nguồn vừa bật vừa tắt, mà Xiaomi không cho biết màn hình đang bật hay tắt
            Brand::Xiaomi => Err(NO_LOCK_XIAOMI.into()),
        }
    }

    /// Hiện thông báo trực tiếp lên màn hình TV (hỗ trợ LG webOS; hãng khác bỏ qua êm).
    pub async fn notify(&self, id: &str, message: &str) -> Result<()> {
        let tv = self.get(id)?;
        let msg: String = message.trim().chars().take(160).collect();
        if msg.is_empty() {
            return Ok(());
        }
        if tv.brand == Brand::Lg && tv.token.is_some() {
            let _ = self.run(id, false, Op::Toast(&msg)).await;
        }
        Ok(())
    }

    /// Mở một địa chỉ web trên trình duyệt của tivi. Chỉ LG làm được: Samsung đời mới mở trình duyệt nhưng bỏ qua địa chỉ.
    pub async fn open_url(&self, id: &str, url: &str) -> Result<()> {
        let tv = self.get(id)?;
        let url = url.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err("Địa chỉ URL không hợp lệ.".into());
        }
        match tv.brand {
            Brand::Lg if tv.token.is_some() => self.run(id, false, Op::OpenUrl(url)).await.map(|_| ()),
            Brand::Lg => Err(NO_LOCK_UNPAIRED.into()),
            _ => Err("Chỉ tivi LG mở được trang web từ xa.".into()),
        }
    }

    /// Đọc mã ứng dụng đang mở trên màn hình TV (hỗ trợ LG webOS).
    pub async fn foreground_app(&self, id: &str) -> Result<Option<String>> {
        let tv = self.get(id)?;
        if tv.brand != Brand::Lg || tv.token.is_none() {
            return Ok(None);
        }
        let val = self.run(id, false, Op::ForegroundApp).await?;
        Ok(val.as_str().map(str::to_owned))
    }

    /// Đặt mức âm lượng cụ thể (0–100, hỗ trợ LG webOS).
    pub async fn set_volume(&self, id: &str, volume: u8) -> Result<()> {
        let tv = self.get(id)?;
        match tv.brand {
            Brand::Lg => self.run(id, true, Op::SetVolume(volume.min(100))).await.map(|_| ()),
            _ => Err("Tivi này chưa hỗ trợ đặt mức âm lượng trực tiếp.".into()),
        }
    }

    /// Bật hoặc tắt tiếng trực tiếp (hỗ trợ LG webOS).
    pub async fn set_mute(&self, id: &str, muted: bool) -> Result<()> {
        let tv = self.get(id)?;
        match tv.brand {
            Brand::Lg => self.run(id, true, Op::SetMute(muted)).await.map(|_| ()),
            _ => self.key(id, "mute").await,
        }
    }

    /// Kiểm tra nhanh sức khỏe kết nối với TV (dò cổng, ghép nối, trạng thái, app đang mở).
    pub async fn diagnose(&self, id: &str) -> Result<DiagReport> {
        let tv = self.get(id)?;
        let p = tv.ports;
        let check_ports: Vec<u16> = match tv.brand {
            Brand::Samsung => vec![p.rest, p.ws],
            Brand::Lg => vec![p.lg_tls, p.lg],
            Brand::Xiaomi => vec![p.xiaomi],
        };
        let open_flags =
            futures_util::future::join_all(check_ports.iter().map(|port| net::is_open(tv.ip, *port))).await;
        let ports_open: Vec<u16> =
            check_ports.into_iter().zip(open_flags).filter_map(|(port, ok)| ok.then_some(port)).collect();
        let v = self.view(&tv).await;
        let hint = if ports_open.is_empty() {
            "Không mở được cổng TV: kiểm tra TV đang bật, cùng mạng Wi-Fi/LAN và đúng IP (nếu đổi IP hãy bấm Nhập IP)."
                .into()
        } else if !v.online {
            "Cổng mạng đang mở nhưng mã thiết bị không khớp — có thể router vừa cấp IP này cho máy khác.".into()
        } else if !v.paired {
            "TV đang online nhưng chưa ghép nối: bấm 1 phím bất kỳ rồi chọn Cho phép (Accept) trên màn hình TV.".into()
        } else if v.power.as_deref() == Some("standby") {
            "TV đang ở chế độ chờ (Standby) và kết nối hoàn toàn bình thường.".into()
        } else {
            "Kết nối TV hoàn toàn bình thường, sẵn sàng điều khiển & giám sát.".into()
        };
        Ok(DiagReport {
            id: tv.id,
            name: tv.name,
            brand: tv.brand,
            ip: tv.ip,
            ports_open,
            online: v.online,
            paired: v.paired,
            power: v.power,
            foreground_app: v.foreground_app,
            hint,
        })
    }

    pub async fn apps(&self, id: &str) -> Result<Vec<App>> {
        let tv = self.get(id)?;
        let mut list = match tv.brand {
            Brand::Samsung => samsung::apps(&self.http, &tv).await?,
            Brand::Lg if tv.token.is_none() => return Err("Bấm một phím bất kỳ để ghép nối trước.".into()),
            Brand::Lg => lg::read_apps(&self.run(id, false, Op::Apps).await?),
            Brand::Xiaomi => xiaomi::apps(&self.http, &tv).await?,
        };
        for extra in tv.extra_apps {
            if !list.iter().any(|a| a.id == extra.id) {
                list.push(extra);
            }
        }
        Ok(list)
    }

    pub async fn launch(&self, id: &str, app: &str) -> Result<()> {
        let tv = self.get(id)?;
        match tv.brand {
            Brand::Samsung => samsung::launch(&self.http, &tv, app).await,
            Brand::Lg => self.run(id, true, Op::Launch(app)).await.map(|_| ()),
            Brand::Xiaomi => xiaomi::launch(&self.http, &tv, app).await,
        }
    }

    pub async fn inputs(&self, id: &str) -> Result<Vec<App>> {
        let tv = self.get(id)?;
        match tv.brand {
            Brand::Lg if tv.token.is_none() => Err("Bấm một phím bất kỳ để ghép nối trước.".into()),
            Brand::Lg => Ok(lg::read_inputs(&self.run(id, false, Op::Inputs).await?)),
            _ => Err("Tivi này chưa hỗ trợ đọc danh sách nguồn vào.".into()),
        }
    }

    pub async fn switch_input(&self, id: &str, input: &str) -> Result<()> {
        let tv = self.get(id)?;
        let input = input.trim();
        if input.is_empty() || input.len() > 64 {
            return Err("Mã nguồn vào không hợp lệ.".into());
        }
        match tv.brand {
            Brand::Lg => self.run(id, true, Op::SwitchInput(input)).await.map(|_| ()),
            _ => Err("Tivi này chưa hỗ trợ chuyển nguồn trực tiếp.".into()),
        }
    }

    pub async fn send_text(&self, id: &str, text: &str) -> Result<()> {
        let tv = self.get(id)?;
        if text.is_empty() || text.chars().count() > 200 {
            return Err("Nội dung nhập phải từ 1 đến 200 ký tự.".into());
        }
        match tv.brand {
            Brand::Lg => self.run(id, true, Op::Text(text)).await.map(|_| ()),
            _ => Err("Tivi này chưa hỗ trợ nhập chữ từ xa.".into()),
        }
    }

    pub fn add_app(&self, id: &str, app_id: &str, name: &str) -> Result<()> {
        let app_id = app_id.trim();
        if !samsung::is_app_id(app_id) {
            return Err("Mã ứng dụng không hợp lệ.".into());
        }
        let name = clean_name(name).ok_or("Tên ứng dụng không được để trống.")?;
        self.edit(|tvs| {
            let tv = tvs.iter_mut().find(|t| t.id == id).ok_or("Không có tivi này.")?;
            if let Some(existing) = tv.extra_apps.iter_mut().find(|a| a.id == app_id) {
                existing.name = name;
            } else {
                tv.extra_apps.push(App { id: app_id.to_owned(), name });
            }
            Ok(())
        })
    }

    pub fn remove_app(&self, id: &str, app_id: &str) -> Result<()> {
        self.edit(|tvs| {
            let tv = tvs.iter_mut().find(|t| t.id == id).ok_or("Không có tivi này.")?;
            tv.extra_apps.retain(|a| a.id != app_id);
            Ok(())
        })
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<()> {
        let name = clean_name(name).ok_or("Tên không được để trống.")?;
        self.edit(|tvs| {
            tvs.iter_mut().find(|t| t.id == id).ok_or("Không có tivi này.")?.name = name;
            Ok(())
        })
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        self.edit(|tvs| {
            tvs.retain(|t| t.id != id);
            Ok(())
        })?;
        self.drop_conn(id);
        Ok(())
    }

    /// Dò SSDP và dải /24 mà máy này đang ở, thêm tivi mới và sửa IP của tivi đã chuyển địa chỉ.
    pub async fn scan(&self) -> Result<Found> {
        let _only_one = self.scanning.try_lock().map_err(|_| "Đang tìm tivi, đợi vài giây.")?;
        let (me, mut ips) = futures_util::future::join(net::local_ip(), net::ssdp_discover()).await;
        if let Some(me) = me {
            let [a, b, c, own] = me.octets();
            for d in 1..255 {
                if d != own {
                    let ip = Ipv4Addr::new(a, b, c, d);
                    if !ips.contains(&ip) {
                        ips.push(ip);
                    }
                }
            }
        }
        if ips.is_empty() {
            return Err("Máy này chưa nối mạng nội bộ.".into());
        }
        let found = self.probe_all(ips).await;
        self.merge(found)
    }

    /// Thêm tivi theo IP người dùng nhập, khi tivi ở dải mạng khác.
    pub async fn add_ip(&self, ip: &str) -> Result<Found> {
        let ip: Ipv4Addr = ip.trim().parse().map_err(|_| "Địa chỉ IP không đúng, ví dụ 192.168.1.20.")?;
        if !(ip.is_private() || ip.is_link_local() || ip.is_loopback()) {
            return Err("Chỉ dùng được địa chỉ trong mạng nội bộ.".into());
        }
        let found = self.probe_all(vec![ip]).await;
        if found.is_empty() {
            return Err("Không thấy tivi Samsung, LG hoặc Xiaomi ở địa chỉ này.".into());
        }
        self.merge(found)
    }

    async fn probe_all(&self, ips: Vec<Ipv4Addr>) -> Vec<Tv> {
        use futures_util::stream::{self, StreamExt};
        // iOS và macOS giới hạn khoảng 256 kết nối cùng lúc; mỗi máy dò 4 cổng
        stream::iter(ips).map(|ip| self.probe(ip)).buffer_unordered(48).filter_map(|tv| async { tv }).collect().await
    }

    async fn probe(&self, ip: Ipv4Addr) -> Option<Tv> {
        let p = self.ports;
        let open =
            futures_util::future::join_all([p.rest, p.xiaomi, p.lg_tls, p.lg].map(|port| net::is_open(ip, port)));
        let open = open.await;
        if open[0] {
            if let Some(tv) = samsung::probe(&self.http, ip, p).await {
                return Some(tv);
            }
        }
        if open[1] {
            if let Some(tv) = xiaomi::probe(&self.http, ip, p).await {
                return Some(tv);
            }
        }
        if open[2] || open[3] {
            return lg::probe(ip, p).await;
        }
        None
    }

    fn merge(&self, found: Vec<Tv>) -> Result<Found> {
        let mut moved = Vec::new();
        let out = self.edit(|tvs| {
            let mut n = Found { found: found.len(), ..Found::default() };
            for new in found {
                match tvs.iter_mut().find(|t| t.uid == new.uid) {
                    Some(old) if old.ip != new.ip => {
                        old.ip = new.ip;
                        moved.push(old.id.clone());
                        n.moved += 1;
                    }
                    Some(_) => {}
                    None => {
                        tvs.push(new);
                        n.added += 1;
                    }
                }
            }
            Ok(n)
        })?;
        moved.iter().for_each(|id| self.drop_conn(id));
        Ok(out)
    }
}

/// Ghi JSON vào file chỉ chủ máy đọc được. Ghi ra file tạm trước để mất điện không làm hỏng file cũ.
pub fn write_private(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let file = opts.open(&tmp)?;
    serde_json::to_writer_pretty(&file, value)?;
    file.sync_all()?;
    drop(file); // Windows không đổi tên được file đang mở
    std::fs::rename(&tmp, path)
}

pub(crate) fn new_id() -> String {
    format!("{:08x}", fastrand::u32(..))
}

/// Gộp khoảng trắng, cắt 40 ký tự; None nếu rỗng.
pub(crate) fn clean_name(raw: &str) -> Option<String> {
    let name: String =
        raw.replace("&quot;", "\"").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
    (!name.is_empty()).then_some(name)
}
