use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

fn default_ext() -> String {
    "jpg".to_string()
}

/// 媒体类型：静态壁纸 / 动态壁纸（视频）。由扩展名推导，来源模块无需额外字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    /// 设计素材 / 图库照片（界面上单独一类，方便「找素材」和「找壁纸」分开）
    Material,
    Video,
}

impl MediaKind {
    /// 根据文件扩展名判断；mp4/webm/mov/m4v 视为动态壁纸。
    pub fn from_ext(ext: &str) -> Self {
        match normalize_ext(ext).as_str() {
            "mp4" | "webm" | "mov" | "m4v" => MediaKind::Video,
            _ => MediaKind::Image,
        }
    }
    pub fn is_video(self) -> bool {
        matches!(self, MediaKind::Video)
    }
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Image => "静态壁纸",
            MediaKind::Material => "素材图片",
            MediaKind::Video => "动态壁纸",
        }
    }
}

/// 一条壁纸记录（列表元数据 + 原图直链），同时用于 CLI 下载与 Web UI 的 JSON 交互。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadTask {
    /// 来源标识，同时用于文件名：wallhaven / alphacoders / backiee / unsplash ...
    pub source: String,
    /// 站点内的唯一 ID，用于去重（已下载的文件不会重复下载）
    pub id: String,
    /// 可选标题，用于生成可读的文件名片段
    #[serde(default)]
    pub title: Option<String>,
    /// 原图直链
    pub image_url: String,
    /// 扩展名（不含点），如 jpg / png / webp
    #[serde(default = "default_ext")]
    pub ext: String,
    /// 分辨率描述，仅用于展示
    #[serde(default)]
    pub resolution: Option<String>,
    /// 下载图片时附带的 Referer（部分 CDN 会校验）
    #[serde(default)]
    pub referer: Option<String>,
    /// 缩略图地址（Web UI 卡片预览用）
    #[serde(default)]
    pub thumb_url: Option<String>,
    /// 详情页地址（Web UI 外链用）
    #[serde(default)]
    pub page_url: Option<String>,
}

impl DownloadTask {
    /// 本条记录是静态壁纸还是动态壁纸（按扩展名判断）。
    pub fn kind(&self) -> MediaKind {
        MediaKind::from_ext(&self.ext)
    }

    pub fn is_video(&self) -> bool {
        self.kind().is_video()
    }

    /// 去重键：`source_id`。
    pub fn key(&self) -> String {
        dedupe_key(&self.source, &self.id)
    }
}

/// 把任意标题转成只含小写字母、数字和连字符的文件名片段。
pub fn slugify(input: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// 规范化扩展名，未知或空值回退为 jpg。
pub fn normalize_ext(raw: &str) -> String {
    let e = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    let e = if e == "jpeg" { "jpg".to_string() } else { e };
    match e.as_str() {
        "jpg" | "png" | "webp" | "gif" | "bmp" | "avif" | "tif" | "tiff" | "jfif" => e,
        // 动态壁纸：保留视频扩展名，否则会被误命名成 jpg
        "mp4" | "webm" | "mov" | "m4v" => e,
        _ => "jpg".to_string(),
    }
}

/// 从 URL 的路径部分猜扩展名。
pub fn ext_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let path = path.split("//").nth(1).unwrap_or(path);
    let path = path.split('/').skip(1).collect::<Vec<_>>().join("/");
    let last = path.rsplit('/').next().unwrap_or("");
    match last.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.len() <= 5 => normalize_ext(ext),
        _ => "jpg".to_string(),
    }
}

/// 去重键：来源 + 站点 ID。
pub fn dedupe_key(source: &str, id: &str) -> String {
    format!("{source}_{id}")
}

/// 由任务生成稳定、可读的文件名：`{source}_{id}_{slug}.{ext}`。
///
/// 中文/日文标题会被 `slugify` 全部过滤掉，这时用标题的短哈希兜底，
/// 避免一堆文件都叫 `xxx_wallpaper.jpg`、在资源管理器里完全分不清。
pub fn plan_filename(task: &DownloadTask) -> String {
    let slug = task
        .title
        .as_deref()
        .map(|t| slugify(t, 48))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| match task.title.as_deref().map(str::trim) {
            Some(t) if !t.is_empty() => format!("t-{:06x}", fnv1a(t) & 0xff_ffff),
            _ => "wallpaper".to_string(),
        });
    format!(
        "{}_{}_{}.{}",
        task.source,
        task.id,
        slug,
        normalize_ext(&task.ext)
    )
}

/// 稳定短哈希（FNV-1a），只用于给无 ASCII 字符的标题生成可读性尚可的后缀。
pub fn fnv1a(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// 输出目录里已有文件的索引：只要 `{source}_{id}_...` 存在就视为已下载，
/// 这样即使标题或分辨率描述变化也不会重复下载。
#[derive(Debug, Default)]
pub struct ExistingIndex {
    keys: HashSet<String>,
}

impl ExistingIndex {
    pub fn scan(dir: &Path) -> io::Result<Self> {
        let mut keys = HashSet::new();
        match fs::read_dir(dir) {
            Ok(rd) => {
                for entry in rd.flatten() {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    if name.ends_with(".part") {
                        continue;
                    }
                    let mut parts = name.split('_');
                    if let (Some(source), Some(id)) = (parts.next(), parts.next()) {
                        if !source.is_empty() && !id.is_empty() {
                            keys.insert(format!("{source}_{id}"));
                        }
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(Self { keys })
    }

    pub fn contains(&self, source: &str, id: &str) -> bool {
        self.keys.contains(&dedupe_key(source, id))
    }
}

/// 供测试或调用方使用：新任务对应的完整路径。
pub fn task_path(dir: &Path, task: &DownloadTask) -> PathBuf {
    dir.join(plan_filename(task))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_works() {
        assert_eq!(slugify("Cyberpunk City 2077!", 48), "cyberpunk-city-2077");
        assert_eq!(slugify("  ！！！  ", 48), "");
        assert_eq!(slugify("a--b__c", 48), "a-b-c");
        assert_eq!(slugify("中文标题", 48), "");
        assert!(slugify("abcdefghij", 5).len() <= 5);
    }

    #[test]
    fn ext_helpers() {
        assert_eq!(normalize_ext(".JPEG"), "jpg");
        assert_eq!(normalize_ext("unknown"), "jpg");
        assert_eq!(normalize_ext("webp"), "webp");
        assert_eq!(ext_from_url("https://w.wallhaven.cc/full/xx/wallhaven-abc.png?x=1"), "png");
        assert_eq!(ext_from_url("https://images.alphacoders.com/605/605592.png"), "png");
        assert_eq!(ext_from_url("https://example.com/download/123"), "jpg");
    }

    #[test]
    fn plan_filename_is_stable() {
        let t = DownloadTask {
            source: "wallhaven".into(),
            id: "abc123".into(),
            title: Some("Night City Lights".into()),
            image_url: "https://x/y.jpg".into(),
            ext: "jpg".into(),
            resolution: Some("3840x2160".into()),
            referer: None,
            thumb_url: None,
            page_url: None,
        };
        assert_eq!(plan_filename(&t), "wallhaven_abc123_night-city-lights.jpg");
        let t2 = DownloadTask { title: None, ..t.clone() };
        assert_eq!(plan_filename(&t2), "wallhaven_abc123_wallpaper.jpg");
        // 中文标题：用短哈希兜底，且同名稳定
        let t3 = DownloadTask { title: Some("赛博朋克城市夜景".into()), ..t.clone() };
        let a = plan_filename(&t3);
        let b = plan_filename(&t3);
        assert_eq!(a, b);
        assert!(a.starts_with("wallhaven_abc123_t-"), "{a}");
        // 视频任务保留 mp4 扩展名
        let t4 = DownloadTask {
            ext: "mp4".into(),
            ..t.clone()
        };
        assert!(plan_filename(&t4).ends_with(".mp4"));
        assert!(t4.is_video());
        assert!(!t.is_video());
    }
}