//! Mixkit 免费视频素材（用作动态壁纸），**不需要 API Key**。
//!
//! 2026-12 实测结构（`https://mixkit.co/free-stock-video/{分类}/`）：
//! ```html
//! <div data-item-grid--video-player-item-id-value="1173" ...>
//!   <img src="https://assets.mixkit.co/videos/1173/1173-thumb-360-0.jpg">
//!   <video src="https://assets.mixkit.co/videos/1173/1173-360.mp4">
//!   <span class="item-grid-video-player__overlay-video-title">Tree with yellow flowers.</span>
//! ```
//! 预览是 360p，高清直链同理：`https://assets.mixkit.co/videos/{id}/{id}-1080.mp4`
//! （实测 1080/720 返回 206 可下，2160 返回 403）。因此下载前会按 1080→720→360 探测一次可用档位。
//!
//! 注意：这是“动态壁纸素材”（mp4），本程序负责**下载**；播放/设为桌面需要配套播放器。

use std::collections::HashSet;
use std::sync::OnceLock;
use std::path::Path;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use regex::Regex;
use reqwest::blocking::Client;

use crate::common::DownloadTask;
use crate::http;

const SITE: &str = "https://mixkit.co";
const REFERER: &str = "https://mixkit.co/free-stock-video/";

/// 站点上真实存在的分类（挑常用的，避免拼出不存在的 URL）。
pub const CATEGORIES: &[(&str, &str)] = &[
    ("nature", "自然"),
    ("city", "城市"),
    ("abstract", "抽象"),
    ("sea", "海洋"),
    ("sky", "天空"),
    ("night", "夜晚"),
    ("sunset", "日落"),
    ("rain", "雨天"),
    ("space", "星空"),
    ("forest", "森林"),
    ("animal", "动物"),
    ("car", "汽车"),
];

#[derive(Debug, Clone)]
pub struct MixkitOpts {
    /// 关键词（走站内搜索）；为空则按分类浏览
    pub query: String,
    /// 分类 slug，默认 nature
    pub category: String,
    pub pages: usize,
    pub limit: usize,
    /// 期望清晰度：1080 / 720 / 360
    pub height: u32,
}

impl Default for MixkitOpts {
    fn default() -> Self {
        Self { query: String::new(), category: "nature".into(), pages: 0, limit: 8, height: 720 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MixkitItem {
    pub id: String,
    pub title: String,
    pub thumb: String,
}

fn item_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // 每个卡片块：id + 缩略图；标题单独抓（可能缺失）
        Regex::new(
            r#"(?s)data-item-grid--video-player-item-id-value="(\d+)".{0,4000}?<img[^>]+src="(https://assets\.mixkit\.co/videos/\d+/[^"]+?\.(?:jpg|jpeg|webp|png))".{0,3000}?overlay-video-title"[^>]*>\s*([^<]{0,200})"#,
        )
        .unwrap()
    })
}

/// 解析一页 HTML（纯函数，便于单元测试）。
pub fn parse_page(html: &str) -> Vec<MixkitItem> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for cap in item_regex().captures_iter(html) {
        let id = cap[1].to_string();
        if !seen.insert(id.clone()) {
            continue;
        }
        let title = cap[3].trim().trim_end_matches('.').to_string();
        out.push(MixkitItem { id, title, thumb: cap[2].to_string() });
    }
    out
}

fn page_url(opts: &MixkitOpts, page: u64) -> String {
    let q = opts.query.trim();
    let base = if q.is_empty() {
        format!("{SITE}/free-stock-video/{}/", opts.category.trim().trim_matches('/'))
    } else {
        format!("{SITE}/free-stock-video/?q={}", urlencode(q))
    };
    if page <= 1 {
        base
    } else if base.contains('?') {
        format!("{base}&page={page}")
    } else {
        format!("{base}?page={page}")
    }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 视频直链：`{id}-{height}.mp4`。2160 在实测中返回 403，所以不参与探测。
pub fn video_url(id: &str, height: u32) -> String {
    format!("https://assets.mixkit.co/videos/{id}/{id}-{height}.mp4")
}

/// 在 1080 → 720 → 360 之间挑一个真实可下载的档位（各发一个 1 字节的 Range 请求）。
fn pick_height(client: &Client, id: &str, want: u32) -> u32 {
    let mut candidates = vec![want.clamp(360, 1080), 1080, 720, 360];
    candidates.dedup();
    for h in candidates {
        let h = h.min(1080);
        let url = video_url(id, h);
        let req = client
            .get(&url)
            .header("Range", "bytes=0-0")
            .header("Referer", REFERER)
            .header("User-Agent", http::DEFAULT_UA);
        match req.send() {
            Ok(r) if r.status().as_u16() == 206 || r.status().is_success() => return h,
            _ => continue,
        }
    }
    want.clamp(360, 1080)
}

pub fn collect(client: &Client, opts: &MixkitOpts) -> Result<Vec<DownloadTask>> {
    let limit = opts.limit.clamp(1, 60);
    let pages = opts.pages.max(1).min(6) as u64;
    let mut items: Vec<MixkitItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut page = 1u64;
    while page <= pages && items.len() < limit {
        let url = page_url(opts, page);
        // Cloudflare 偶发挑战（同一秒内多次请求会被拦一次），第一页失败等 800ms 再试一次
        let html = match http::get_html(client, &url, Some(REFERER), None) {
            Ok(h) => h,
            Err(first) => {
                if page == 1 {
                    thread::sleep(Duration::from_millis(800));
                    match http::get_html(client, &url, Some(REFERER), None) {
                        Ok(h) => h,
                        Err(_) => return Err(first),
                    }
                } else {
                    break;
                }
            }
        };
        let before = items.len();
        for it in parse_page(&html) {
            if seen.insert(it.id.clone()) {
                items.push(it);
                if items.len() >= limit {
                    break;
                }
            }
        }
        if items.len() == before {
            break;
        }
        page += 1;
        thread::sleep(Duration::from_millis(250));
    }

    let want = opts.height.clamp(360, 1080);
    let mut out = Vec::new();
    for it in items {
        // 720p 是 Mixkit 覆盖最全的档位，直接用，省掉每张一次探测请求
        // （以前 16 个视频要发 16 个探测请求，搜索要等 20 秒）。
        let h = if want >= 1080 { pick_height(client, &it.id, want) } else { want };
        out.push(DownloadTask {
            source: "mixkit".into(),
            id: it.id.clone(),
            title: Some(if it.title.is_empty() { format!("mixkit {}", it.id) } else { it.title }),
            image_url: video_url(&it.id, h),
            ext: "mp4".into(),
            resolution: Some(format!("{h}p")),
            referer: Some(REFERER.into()),
            thumb_url: Some(it.thumb),
            page_url: Some(format!("{SITE}/free-stock-video/{}/", opts.category)),
        });
    }
    Ok(out)
}

/// 命令行入口：收集 Mixkit 动态壁纸并下载 mp4
pub fn run(
    client: &Client,
    opts: &MixkitOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("Mixkit 动态壁纸：收集到 {} 个视频（{}p）", tasks.len(), opts.height.clamp(360, 1080));
    http::download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cards() {
        let html = r#"
        <div data-item-grid--video-player-item-id-value="1173" data-x="1">
           <picture><img src="https://assets.mixkit.co/videos/1173/1173-thumb-360-0.jpg" alt="x"></picture>
           <video src="https://assets.mixkit.co/videos/1173/1173-360.mp4"></video>
           <span class="item-grid-video-player__overlay-video-title">
             Tree with yellow flowers.
           </span>
        </div>
        <div data-item-grid--video-player-item-id-value="1186" data-x="1">
           <img src="https://assets.mixkit.co/videos/1186/1186-thumb-360-0.jpg">
           <span class="item-grid-video-player__overlay-video-title">Small pink flowers</span>
        </div>"#;
        let items = parse_page(html);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "1173");
        assert_eq!(items[0].title, "Tree with yellow flowers");
        assert!(items[0].thumb.ends_with("1173-thumb-360-0.jpg"));
        assert_eq!(items[1].id, "1186");
    }

    #[test]
    fn builds_urls() {
        assert_eq!(
            video_url("1173", 1080),
            "https://assets.mixkit.co/videos/1173/1173-1080.mp4"
        );
        let o = MixkitOpts { category: "nature".into(), ..Default::default() };
        assert_eq!(page_url(&o, 1), "https://mixkit.co/free-stock-video/nature/");
        assert_eq!(page_url(&o, 3), "https://mixkit.co/free-stock-video/nature/?page=3");
        let q = MixkitOpts { query: "city night".into(), ..Default::default() };
        assert_eq!(page_url(&q, 1), "https://mixkit.co/free-stock-video/?q=city+night");
        assert_eq!(
            page_url(&q, 2),
            "https://mixkit.co/free-stock-video/?q=city+night&page=2"
        );
    }
}