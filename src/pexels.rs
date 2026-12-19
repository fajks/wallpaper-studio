use std::collections::HashSet;
use std::path::Path;
use std::thread;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use reqwest::StatusCode;
use serde::Deserialize;

use crate::common::{ext_from_url, DownloadTask};
use crate::http::download_all;

const API_BASE: &str = "https://api.pexels.com/v1";
const REFERER: &str = "https://www.pexels.com/";

#[derive(Debug, Clone)]
pub struct PexelsOpts {
    pub query: Option<String>,
    /// landscape / portrait / square，留空表示不限
    pub orientation: String,
    /// large / medium / small，留空表示不限
    pub size: String,
    pub per_page: usize,
    pub pages: usize,
    pub limit: usize,
    pub api_key: String,
}

#[derive(Debug, Deserialize)]
struct PexelsResponse {
    #[serde(default)]
    photos: Vec<PexelsPhoto>,
    #[serde(default)]
    next_page: Option<ValueOrString>,
}

/// next_page 可能是数字、字符串或省略，统一容错。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ValueOrString {
    Num(u64),
    Str(String),
    Other(serde_json::Value),
}

#[derive(Debug, Deserialize)]
struct PexelsPhoto {
    id: u64,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    photographer: Option<String>,
    #[serde(default)]
    alt: Option<String>,
    #[serde(default)]
    src: PexelsSrc,
}

#[derive(Debug, Default, Deserialize)]
struct PexelsSrc {
    #[serde(default)]
    original: String,
    #[serde(default)]
    large2x: Option<String>,
    #[serde(default)]
    large: Option<String>,
    #[serde(default)]
    medium: Option<String>,
    #[serde(default)]
    small: Option<String>,
}

fn photo_to_task(p: PexelsPhoto) -> Option<DownloadTask> {
    let image_url = if !p.src.original.trim().is_empty() {
        p.src.original.clone()
    } else if let Some(u) = p.src.large2x.as_ref().or(p.src.large.as_ref()) {
        u.clone()
    } else {
        return None;
    };
    let title = p
        .alt
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| p.photographer.clone().filter(|s| !s.trim().is_empty()));
    let resolution = if p.width > 0 && p.height > 0 {
        Some(format!("{}x{}", p.width, p.height))
    } else {
        None
    };
    let ext = ext_from_url(&image_url);
    Some(DownloadTask {
        source: "pexels".into(),
        id: p.id.to_string(),
        title,
        image_url,
        ext,
        resolution,
        referer: Some(REFERER.into()),
        // 卡片缩略图优先用 940px 级别的大图，高分屏下也清晰（真正下载的仍是 original 原图）
        thumb_url: p.src.large.or(p.src.large2x).or(p.src.medium).or(p.src.small),
        page_url: p.url,
    })
}

/// 解析搜索 / curated 响应，返回 (任务列表, 是否有下一页)。
pub fn parse_response(body: &str) -> Result<(Vec<DownloadTask>, bool)> {
    let parsed: PexelsResponse = serde_json::from_str(body).with_context(|| {
        format!("Pexels 返回了无法解析的内容：{}", body.chars().take(200).collect::<String>())
    })?;
    let has_next = match parsed.next_page {
        Some(ValueOrString::Num(n)) => n > 0,
        Some(ValueOrString::Str(s)) => !s.trim().is_empty(),
        Some(ValueOrString::Other(v)) => !v.is_null(),
        None => false,
    };
    let tasks = parsed.photos.into_iter().filter_map(photo_to_task).collect();
    Ok((tasks, has_next))
}

fn api_error(status: StatusCode, body: &str) -> anyhow::Error {
    let snippet: String = body.chars().take(240).collect();
    match status.as_u16() {
        401 | 403 => anyhow::anyhow!(
            "Pexels API Key 无效或无权限（HTTP {}）。请到 https://www.pexels.com/api/ 注册后复制 API Key，再通过 --api-key 或环境变量 PEXELS_API_KEY 提供。{}",
            status.as_u16(),
            snippet
        ),
        429 => anyhow::anyhow!(
            "Pexels API 触发限流（HTTP 429，免费额度 200 次/小时、20000 次/月）。请稍后重试。{}",
            snippet
        ),
        _ => anyhow::anyhow!("Pexels API 返回 HTTP {}：{}", status.as_u16(), snippet),
    }
}

fn fetch_page(client: &Client, opts: &PexelsOpts, page: u64) -> Result<String> {
    let query = opts.query.as_deref().map(str::trim).unwrap_or("");
    let per_page = opts.per_page.clamp(1, 80);
    let mut url = if query.is_empty() {
        format!("{API_BASE}/curated")
    } else {
        format!("{API_BASE}/search")
    };
    let mut pairs: Vec<(String, String)> = vec![
        ("per_page".into(), per_page.to_string()),
        ("page".into(), page.to_string()),
    ];
    if !query.is_empty() {
        pairs.push(("query".into(), query.to_string()));
        let ori = opts.orientation.trim().to_ascii_lowercase();
        if matches!(ori.as_str(), "landscape" | "portrait" | "square") {
            pairs.push(("orientation".into(), ori));
        }
        let size = opts.size.trim().to_ascii_lowercase();
        if matches!(size.as_str(), "large" | "medium" | "small") {
            pairs.push(("size".into(), size));
        }
    } else {
        // curated 接口只接受 page / per_page
        let _ = &mut url;
    }

    let resp = client
        .get(&url)
        .query(&pairs)
        .header("Authorization", opts.api_key.trim())
        .header("Accept", "application/json")
        .header("User-Agent", crate::http::DEFAULT_UA)
        .send()
        .context("请求 Pexels API 失败（检查网络/代理是否能访问 api.pexels.com）")?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    Ok(body)
}

/// 只收集列表（供 Web UI / 其他模块使用），不下载。
pub fn collect(client: &Client, opts: &PexelsOpts) -> Result<Vec<DownloadTask>> {
    if opts.api_key.trim().is_empty() {
        bail!(
            "Pexels 官方 API 需要免费的 API Key。\n\
             · 打开 https://www.pexels.com/api/ 登录后获取 API Key\n\
             · 通过 --api-key <KEY> 或环境变量 PEXELS_API_KEY 提供（Web UI 在「设置」里填写）"
        );
    }
    if opts.limit == 0 && opts.pages == 0 {
        bail!("--limit 和 --pages 不能同时为 0（会无限抓取）");
    }
    let max_pages = if opts.pages > 0 { opts.pages as u64 } else { 100 };

    let mut tasks: Vec<DownloadTask> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut page: u64 = 1;
    loop {
        if page > max_pages {
            break;
        }
        if opts.limit > 0 && tasks.len() >= opts.limit {
            break;
        }
        let body = fetch_page(client, opts, page)?;
        let (items, has_next) = parse_response(&body)?;
        if items.is_empty() {
            break;
        }
        let before = tasks.len();
        for t in items {
            if seen.insert(t.id.clone()) {
                tasks.push(t);
                if opts.limit > 0 && tasks.len() >= opts.limit {
                    break;
                }
            }
        }
        if tasks.len() == before || !has_next {
            break;
        }
        if opts.pages == 0 && opts.limit == 0 {
            break;
        }
        page += 1;
        thread::sleep(Duration::from_millis(600));
    }
    Ok(tasks)
}

pub fn run(
    client: &Client,
    opts: &PexelsOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("Pexels：收集到 {} 条结果。", tasks.len());
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_photos() {
        let body = r#"{
          "page": 1, "per_page": 24, "total_results": 100, "next_page": "https://api.pexels.com/v1/search?page=2",
          "photos": [
            {
              "id": 123456,
              "width": 6000, "height": 4000,
              "url": "https://www.pexels.com/photo/mountain-123456/",
              "photographer": "Jane Doe",
              "alt": "Snowy mountain at sunset",
              "src": {
                "original": "https://images.pexels.com/photos/123456/pexels-photo-123456.jpeg",
                "large2x": "https://images.pexels.com/photos/123456/pexels-photo-123456.jpeg?auto=compress&w=1880",
                "medium": "https://images.pexels.com/photos/123456/pexels-photo-123456.jpeg?auto=compress&w=350",
                "small": "https://images.pexels.com/photos/123456/pexels-photo-123456.jpeg?auto=compress&w=200"
              }
            }
          ]
        }"#;
        let (tasks, has_next) = parse_response(body).unwrap();
        assert!(has_next);
        assert_eq!(tasks.len(), 1);
        let t = &tasks[0];
        assert_eq!(t.source, "pexels");
        assert_eq!(t.id, "123456");
        assert_eq!(t.title.as_deref(), Some("Snowy mountain at sunset"));
        assert_eq!(t.image_url, "https://images.pexels.com/photos/123456/pexels-photo-123456.jpeg");
        assert_eq!(t.ext, "jpg");
        assert_eq!(t.resolution.as_deref(), Some("6000x4000"));
        assert!(t.thumb_url.as_deref().unwrap().contains("w=1880"));
        assert_eq!(t.page_url.as_deref(), Some("https://www.pexels.com/photo/mountain-123456/"));
    }

    #[test]
    fn next_page_null_ends() {
        let body = r#"{"page":2,"per_page":24,"photos":[],"next_page":null}"#;
        let (tasks, has_next) = parse_response(body).unwrap();
        assert!(tasks.is_empty());
        assert!(!has_next);
    }
}