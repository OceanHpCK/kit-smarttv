//! KidTiVi — Kênh YouTube sạch do bố mẹ duyệt (100% Rust).
//! Đọc danh sách video qua YouTube Atom/RSS feed công khai (không cần API key), tự lọc bỏ YouTube Shorts,
//! và lưu lịch sử từng video bé đã xem trong `~/.remote-tivi/kidtv.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::guard::now_ms;

const MAX_HISTORY: usize = 120;
const CACHE_TTL: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KidChannel {
    pub id: String,
    pub name: String,
    pub channel_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KidVideo {
    pub video_id: String,
    pub title: String,
    pub channel_id: String,
    pub channel_name: String,
    pub thumbnail: String,
    pub published: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WatchEntry {
    pub video_id: String,
    pub title: String,
    pub channel_name: String,
    pub watched_at_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct KidData {
    #[serde(default)]
    channels: Vec<KidChannel>,
    #[serde(default)]
    history: Vec<WatchEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct KidState {
    pub channels: Vec<KidChannel>,
    pub history: Vec<WatchEntry>,
}

struct CachedFeed {
    fetched: Instant,
    videos: Vec<KidVideo>,
}

pub struct KidTvStore {
    path: PathBuf,
    data: Mutex<KidData>,
    cache: Mutex<HashMap<String, CachedFeed>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl KidTvStore {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let path = dir.join("kidtv.json");
        let data = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => KidData::default(),
            Err(e) => return Err(format!("Không đọc được {}: {e}", path.display())),
        };
        Ok(Self { path, data: Mutex::new(data), cache: Mutex::default() })
    }

    fn save(&self, data: &KidData) -> Result<(), String> {
        tivi_core::write_private(&self.path, data).map_err(|e| format!("Không lưu được KidTiVi: {e}"))
    }

    pub fn state(&self) -> KidState {
        let d = lock(&self.data);
        KidState { channels: d.channels.clone(), history: d.history.clone() }
    }

    pub async fn add_channel(
        &self,
        http: &reqwest::Client,
        input: &str,
        custom_name: &str,
    ) -> Result<KidState, String> {
        let (channel_id, resolved_name) = resolve_channel(http, input).await?;
        let name = clean_text(custom_name).or(resolved_name).unwrap_or_else(|| channel_id.clone());
        let mut d = lock(&self.data);
        if let Some(existing) = d.channels.iter_mut().find(|c| c.channel_id == channel_id) {
            existing.name = name;
        } else {
            d.channels.push(KidChannel { id: channel_id.clone(), name, channel_id: channel_id.clone() });
        }
        self.save(&d)?;
        lock(&self.cache).remove(&channel_id);
        Ok(KidState { channels: d.channels.clone(), history: d.history.clone() })
    }

    pub fn remove_channel(&self, channel_id: &str) -> Result<KidState, String> {
        let mut d = lock(&self.data);
        d.channels.retain(|c| c.channel_id != channel_id && c.id != channel_id);
        self.save(&d)?;
        lock(&self.cache).remove(channel_id);
        Ok(KidState { channels: d.channels.clone(), history: d.history.clone() })
    }

    pub fn record_watch(&self, video_id: &str, title: &str, channel_name: &str) -> Result<(), String> {
        let vid = video_id.trim();
        if vid.len() < 6 || vid.len() > 24 || !vid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("Mã video không hợp lệ.".into());
        }
        let mut d = lock(&self.data);
        d.history.insert(
            0,
            WatchEntry {
                video_id: vid.to_owned(),
                title: clean_text(title).unwrap_or_else(|| vid.to_owned()),
                channel_name: clean_text(channel_name).unwrap_or_default(),
                watched_at_ms: now_ms(),
            },
        );
        d.history.truncate(MAX_HISTORY);
        self.save(&d)
    }

    pub fn clear_history(&self) -> Result<KidState, String> {
        let mut d = lock(&self.data);
        d.history.clear();
        self.save(&d)?;
        Ok(KidState { channels: d.channels.clone(), history: d.history.clone() })
    }

    /// Lấy danh sách video mới từ tất cả kênh (hoặc 1 kênh), đã lọc bỏ YouTube Shorts.
    pub async fn videos(&self, http: &reqwest::Client, filter_channel: Option<&str>) -> Vec<KidVideo> {
        let channels: Vec<KidChannel> = {
            let d = lock(&self.data);
            d.channels
                .iter()
                .filter(|c| filter_channel.is_none_or(|f| f.is_empty() || c.channel_id == f))
                .cloned()
                .collect()
        };
        let mut all = Vec::new();
        for ch in channels {
            let cached = {
                let c = lock(&self.cache);
                c.get(&ch.channel_id).filter(|e| e.fetched.elapsed() < CACHE_TTL).map(|e| e.videos.clone())
            };
            let vids = match cached {
                Some(v) => v,
                None => {
                    let fetched = fetch_feed(http, &ch.channel_id, &ch.name).await.unwrap_or_default();
                    lock(&self.cache)
                        .insert(ch.channel_id.clone(), CachedFeed { fetched: Instant::now(), videos: fetched.clone() });
                    fetched
                }
            };
            all.extend(vids);
        }
        all.sort_by(|a, b| b.published.cmp(&a.published));
        all
    }
}

fn is_channel_id(s: &str) -> bool {
    s.starts_with("UC")
        && s.len() >= 18
        && s.len() <= 32
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

async fn resolve_channel(http: &reqwest::Client, raw: &str) -> Result<(String, Option<String>), String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Vui lòng nhập link kênh YouTube, @handle hoặc mã kênh (UC...).".into());
    }
    if is_channel_id(s) {
        let name = fetch_channel_title(http, s).await;
        return Ok((s.to_owned(), name));
    }
    if let Some(pos) = s.find("/channel/UC") {
        let tail = &s[pos + 9..];
        let id: String = tail.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        if is_channel_id(&id) {
            let name = fetch_channel_title(http, &id).await;
            return Ok((id, name));
        }
    }
    let url = if s.starts_with("http://") || s.starts_with("https://") {
        s.to_owned()
    } else if s.starts_with('@') {
        format!("https://www.youtube.com/{s}")
    } else {
        format!("https://www.youtube.com/@{}", s.replace(' ', ""))
    };
    let html = http
        .get(&url)
        .header("Accept-Language", "vi-VN,vi;q=0.9,en;q=0.8")
        .send()
        .await
        .map_err(|_| "Không truy cập được YouTube để tìm kênh. Hãy thử dán mã kênh bắt đầu bằng UC...".to_string())?
        .text()
        .await
        .map_err(|_| "Không đọc được trang kênh YouTube.".to_string())?;
    let cid = extract_channel_id(&html)
        .ok_or("Không tìm thấy mã kênh YouTube (UC...) từ link này. Hãy dán link trang kênh dạng youtube.com/@tenkenh hoặc youtube.com/channel/UC...")?;
    let name = extract_meta_title(&html);
    Ok((cid, name))
}

fn extract_channel_id(html: &str) -> Option<String> {
    for needle in ["\"externalId\":\"UC", "\"channelId\":\"UC", "channel_id=UC", "/channel/UC"] {
        if let Some(idx) = html.find(needle) {
            let start = idx + needle.len() - 2; // bắt đầu từ "UC"
            let id: String =
                html[start..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
            if is_channel_id(&id) {
                return Some(id);
            }
        }
    }
    None
}

fn extract_meta_title(html: &str) -> Option<String> {
    let needle = "property=\"og:title\" content=\"";
    let start = html.find(needle)? + needle.len();
    let end = html[start..].find('"')?;
    clean_text(&unescape_xml(&html[start..start + end]))
}

async fn fetch_channel_title(http: &reqwest::Client, channel_id: &str) -> Option<String> {
    let xml = http
        .get(format!("https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}"))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    let head = xml.split("<entry>").next()?;
    extract_tag(head, "title").and_then(|t| clean_text(&unescape_xml(&t)))
}

async fn fetch_feed(http: &reqwest::Client, channel_id: &str, channel_name: &str) -> Option<Vec<KidVideo>> {
    let xml = http
        .get(format!("https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}"))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    Some(parse_feed(&xml, channel_id, channel_name))
}

pub fn parse_feed(xml: &str, channel_id: &str, channel_name: &str) -> Vec<KidVideo> {
    let mut out = Vec::new();
    for entry in xml.split("<entry>").skip(1) {
        let Some(video_id) = extract_tag(entry, "yt:videoId") else { continue };
        let title = extract_tag(entry, "title").map(|t| unescape_xml(&t)).unwrap_or_default();
        let published = extract_tag(entry, "published").unwrap_or_default();
        // Lọc bỏ YouTube Shorts
        let lower = title.to_lowercase();
        if entry.contains("/shorts/") || lower.contains("#short") || lower.contains("shorts") && lower.len() < 45 {
            continue;
        }
        let thumbnail = format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg");
        out.push(KidVideo {
            video_id,
            title,
            channel_id: channel_id.to_owned(),
            channel_name: channel_name.to_owned(),
            thumbnail,
            published,
        });
    }
    out
}

fn extract_tag(src: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = src.find(&open)? + open.len();
    let end = src[start..].find(&close)?;
    Some(src[start..start + end].trim().to_owned())
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

fn clean_text(raw: &str) -> Option<String> {
    let s: String = raw.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
    (!s.is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_atom_and_filters_shorts() {
        let xml = r#"<feed><title>POPS Kids</title>
        <entry>
            <yt:videoId>abc12345678</yt:videoId>
            <title>Doraemon &amp; Nobita</title>
            <link rel="alternate" href="https://www.youtube.com/watch?v=abc12345678"/>
            <published>2026-12-25T10:00:00+00:00</published>
        </entry>
        <entry>
            <yt:videoId>short999999</yt:videoId>
            <title>Clip vui #shorts</title>
            <link rel="alternate" href="https://www.youtube.com/shorts/short999999"/>
            <published>2026-12-26T10:00:00+00:00</published>
        </entry></feed>"#;
        let vids = parse_feed(xml, "UC12345678901234567890", "POPS Kids");
        assert_eq!(vids.len(), 1);
        assert_eq!(vids[0].video_id, "abc12345678");
        assert_eq!(vids[0].title, "Doraemon & Nobita");
    }
}
