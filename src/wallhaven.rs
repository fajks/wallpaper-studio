use std::collections::HashSet;
use std::path::Path;
use std::thread;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use reqwest::blocking::Client;
use reqwest::StatusCode;
use serde::Deserialize;

use crate::common::{ext_from_url, DownloadTask};
use crate::http::{self, download_all};

const API_BASE: &str = "https://wallhaven.cc/api/v1/search";
const REFERER: &str = "https://wallhaven.cc/";

#[derive(Debug, Clone)]
pub struct WallhavenOpts {
    pub query: Option<String>,
    pub sorting: Option<String>,
    pub order: String,
    pub purity: String,
    pub categories: Vec<String>,
    pub atleast: Option<String>,
    pub resolutions: Option<String>,
    pub ratios: Option<String>,
    pub colors: Option<String>,
    pub top_range: Option<String>,
    pub api_key: Option<String>,
    pub limit: usize,
    pub pages: usize,
}

#[derive(Debug, Deserialize)]
struct WhResponse {
    #[serde(default)]
    data: Vec<WhItem>,
    #[serde(default)]
    meta: Option<WhMeta>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WhItem {
    id: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    resolution: Option<String>,
    #[serde(default)]
    thumbs: Option<WhThumbs>,
    #[serde(default)]
    tags: Vec<WhTag>,
}

#[derive(Debug, Default, Deserialize)]
struct WhThumbs {
    #[serde(default)]
    large: Option<String>,
    #[serde(default)]
    original: Option<String>,
    #[serde(default)]
    small: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WhTag {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct WhMeta {
    #[serde(default)]
    last_page: u64,
}

/// general=100, anime=010, people=001，按位相加得到三位分类掩码。
pub fn categories_to_bits(categories: &[String]) -> Result<String> {
    if categories.is_empty() {
        return Ok("111".to_string());
    }
    let mut bits = [0u8; 3];
    for raw in categories {
        let c = raw.trim().to_ascii_lowercase();
        if c.len() == 3 && c.chars().all(|ch| ch == '0' || ch == '1') {
            for (i, ch) in c.chars().enumerate() {
                if ch == '1' {
                    bits[i] = 1;
                }
            }
            continue;
        }
        match c.as_str() {
            "general" => bits[0] = 1,
            "anime" => bits[1] = 1,
            "people" => bits[2] = 1,
            "" => {}
            other => bail!("未知分类 `{other}`，可选：general、anime、people"),
        }
    }
    let s: String = bits.iter().map(|b| if *b == 1 { '1' } else { '0' }).collect();
    if s == "000" {
        bail!("categories 不能全为 0");
    }
    Ok(s)
}

/// sfw -> 100，sketchy -> 110（含 SFW），nsfw/all -> 111。
pub fn purity_to_bits(purity: &str) -> Result<&'static str> {
    match purity.trim().to_ascii_lowercase().as_str() {
        "sfw" | "100" => Ok("100"),
        "sketchy" | "110" => Ok("110"),
        "nsfw" | "111" | "all" => Ok("111"),
        other => bail!("未知 purity `{other}`，可选：sfw、sketchy、nsfw"),
    }
}

fn validate_resolution_like(name: &str, v: &str) -> Result<()> {
    let ok = v.split('x').count() == 2
        && v.split('x').all(|p| {
            let p = p.trim();
            !p.is_empty() && p.len() <= 5 && p.chars().all(|c| c.is_ascii_digit())
        });
    if !ok {
        bail!("{name} 格式应为 宽x高，例如 3840x2160，当前值：{v}");
    }
    Ok(())
}

/// 组装 Wallhaven 搜索 API 的查询参数。
pub fn build_query(opts: &WallhavenOpts, page: u64) -> Result<Vec<(String, String)>> {
    let mut pairs: Vec<(String, String)> = Vec::new();

    let query = opts.query.as_deref().map(str::trim).unwrap_or("");
    if !query.is_empty() {
        pairs.push(("q".into(), query.to_string()));
    }

    let categories = categories_to_bits(&opts.categories)?;
    pairs.push(("categories".into(), categories));

    let purity = purity_to_bits(&opts.purity)?;
    if purity != "100" {
        match opts.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(_) => {}
            None => bail!("sketchy / nsfw 内容需要 Wallhaven API key，请用 --api-key 或环境变量 WALLHAVEN_API_KEY 提供"),
        }
    }
    pairs.push(("purity".into(), purity.to_string()));

    let sorting = match opts.sorting.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_ascii_lowercase(),
        None => {
            if query.is_empty() {
                "date_added".to_string()
            } else {
                "relevance".to_string()
            }
        }
    };
    match sorting.as_str() {
        "relevance" | "date_added" | "views" | "favorites" | "toplist" | "random" => {}
        other => bail!("未知 sorting `{other}`，可选：relevance、date_added、views、favorites、toplist、random"),
    }
    pairs.push(("sorting".into(), sorting.clone()));

    let order = opts.order.trim().to_ascii_lowercase();
    match order.as_str() {
        "desc" | "asc" => pairs.push(("order".into(), order)),
        other => bail!("未知 order `{other}`，可选：desc、asc"),
    }

    if sorting == "toplist" {
        let range = opts
            .top_range
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("1mo")
            .to_string();
        match range.as_str() {
            "1d" | "3d" | "1w" | "1mo" | "3mo" | "6mo" | "1y" => pairs.push(("topRange".into(), range)),
            other => bail!("未知 topRange `{other}`，可选：1d、3d、1w、1mo、3mo、6mo、1y"),
        }
    }

    if let Some(v) = opts.atleast.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        validate_resolution_like("atleast", v)?;
        pairs.push(("atleast".into(), v.to_string()));
    }
    if let Some(v) = opts.resolutions.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        for part in v.split(',') {
            validate_resolution_like("resolutions", part.trim())?;
        }
        pairs.push(("resolutions".into(), v.replace(' ', "")));
    }
    if let Some(v) = opts.ratios.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        pairs.push(("ratios".into(), v.replace(' ', "")));
    }
    if let Some(v) = opts.colors.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let c = v.trim_start_matches('#').to_ascii_lowercase();
        if c.len() != 6 || !c.chars().all(|ch| ch.is_ascii_hexdigit()) {
            bail!("colors 应为 6 位十六进制颜色，例如 cc0d0d，当前值：{v}");
        }
        pairs.push(("colors".into(), c));
    }

    pairs.push(("page".into(), page.to_string()));

    if let Some(key) = opts.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        pairs.push(("apikey".into(), key.to_string()));
    }
    Ok(pairs)
}

/// 解析 Wallhaven 搜索响应为下载任务列表，返回 (任务, 最后一页页码)。
pub fn parse_response(body: &str) -> Result<(Vec<DownloadTask>, u64)> {
    let parsed: WhResponse = serde_json::from_str(body).with_context(|| {
        let head: String = body.chars().take(200).collect();
        format!("Wallhaven 返回了无法解析的内容（可能被拦截或 API 有变动）：{head}")
    })?;
    if let Some(err) = parsed.error {
        bail!("Wallhaven API 错误：{err}");
    }
    let last_page = parsed.meta.map(|m| m.last_page).unwrap_or(1);
    let mut tasks = Vec::new();
    for item in parsed.data {
        if item.path.trim().is_empty() {
            continue;
        }
        let title = item
            .tags
            .iter()
            .map(|t| t.name.trim())
            .find(|n| !n.is_empty())
            .map(|s| s.to_string());
        let thumb_url = item
            .thumbs
            .as_ref()
            .and_then(|t| t.large.clone().or_else(|| t.original.clone()).or_else(|| t.small.clone()));
        tasks.push(DownloadTask {
            source: "wallhaven".into(),
            id: item.id,
            title,
            ext: ext_from_url(&item.path),
            image_url: item.path,
            resolution: item.resolution,
            referer: Some(REFERER.into()),
            thumb_url,
            page_url: item.url,
        });
    }
    Ok((tasks, last_page))
}

fn fetch_page(client: &Client, pairs: &[(String, String)]) -> Result<String> {
    let mut last = String::new();
    for attempt in 1..=3u32 {
        let resp = client
            .get(API_BASE)
            .query(pairs)
            .header("User-Agent", http::DEFAULT_UA)
            .header("Accept", "application/json")
            .send()
            .context("请求 Wallhaven API 失败（检查网络/代理是否能访问 wallhaven.cc）")?;
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        if status.is_success() {
            return Ok(body);
        }
        if status == StatusCode::TOO_MANY_REQUESTS && attempt < 3 {
            // Wallhaven 限制约 45 次/分钟，触发后等待再试。
            thread::sleep(Duration::from_secs(6 * attempt as u64));
            last = format!("HTTP 429：{}", body.chars().take(200).collect::<String>());
            continue;
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            bail!(
                "Wallhaven API 返回 HTTP {}：{}。可能是 API key 无效，或请求了需要 key 的内容。",
                status.as_u16(),
                body.chars().take(200).collect::<String>()
            );
        }
        bail!(
            "Wallhaven API 返回 HTTP {}：{}",
            status.as_u16(),
            body.chars().take(300).collect::<String>()
        );
    }
    Err(anyhow!("Wallhaven API 多次限流失败：{last}"))
}

/// 只收集列表（供 Web UI / 其他模块使用），不下载。
pub fn collect(client: &Client, opts: &WallhavenOpts) -> Result<Vec<DownloadTask>> {
    if opts.limit == 0 && opts.pages == 0 {
        bail!("--limit 和 --pages 不能同时为 0（会无限抓取）");
    }

    let mut tasks: Vec<DownloadTask> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut page: u64 = 1;

    loop {
        if opts.pages > 0 && page > opts.pages as u64 {
            break;
        }
        if opts.limit > 0 && tasks.len() >= opts.limit {
            break;
        }
        let pairs = build_query(opts, page)?;
        let body = fetch_page(client, &pairs)?;
        let (items, last_page) = parse_response(&body)?;
        if items.is_empty() {
            break;
        }
        for t in items {
            if seen.insert(t.id.clone()) {
                tasks.push(t);
                if opts.limit > 0 && tasks.len() >= opts.limit {
                    break;
                }
            }
        }
        if page >= last_page.max(1) {
            break;
        }
        if opts.pages == 0 && opts.limit == 0 {
            break;
        }
        page += 1;
        // 尊重 API 速率限制（45 次/分钟）
        thread::sleep(Duration::from_millis(1100));
    }

    Ok(tasks)
}

/// CLI 入口：抓取列表页并下载。
pub fn run(
    client: &Client,
    opts: &WallhavenOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("Wallhaven：收集到 {} 条结果。", tasks.len());
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_json() -> &'static str {
        r#"{
          "data": [
            {
              "id": "1p2k3w",
              "url": "https://wallhaven.cc/w/1p2k3w",
              "short_url": "https://whvn.cc/1p2k3w",
              "views": 100, "favorites": 5,
              "purity": "sfw", "category": "general",
              "dimension_x": 3840, "dimension_y": 2160,
              "resolution": "3840x2160", "ratio": "1.78", "size": 2000000,
              "thumbs": {"large": "https://th.wallhaven.cc/lg/1p/1p2k3w.jpg"},
              "path": "https://w.wallhaven.cc/full/1p/wallhaven-1p2k3w.jpg",
              "tags": [{"id": 1, "name": "nature"}, {"id": 2, "name": "landscape"}]
            },
            {
              "id": "abc999",
              "path": "https://w.wallhaven.cc/full/ab/wallhaven-abc999.png",
              "resolution": "1920x1080",
              "tags": []
            }
          ],
          "meta": {"current_page": 1, "last_page": 7, "per_page": 24, "total": 150}
        }"#
    }

    #[test]
    fn parses_response() {
        let (tasks, last_page) = parse_response(sample_json()).unwrap();
        assert_eq!(last_page, 7);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].source, "wallhaven");
        assert_eq!(tasks[0].id, "1p2k3w");
        assert_eq!(tasks[0].image_url, "https://w.wallhaven.cc/full/1p/wallhaven-1p2k3w.jpg");
        assert_eq!(tasks[0].ext, "jpg");
        assert_eq!(tasks[0].title.as_deref(), Some("nature"));
        assert_eq!(tasks[0].resolution.as_deref(), Some("3840x2160"));
        assert_eq!(tasks[1].ext, "png");
        assert!(tasks[1].title.is_none());
    }

    #[test]
    fn error_field_is_reported() {
        let err = parse_response(r#"{"error":"Invalid API key"}"#).unwrap_err();
        assert!(err.to_string().contains("Invalid API key"));
    }

    #[test]
    fn categories_bits() {
        assert_eq!(categories_to_bits(&[]).unwrap(), "111");
        assert_eq!(categories_to_bits(&["general".into()]).unwrap(), "100");
        assert_eq!(categories_to_bits(&["anime".into(), "people".into()]).unwrap(), "011");
        assert_eq!(categories_to_bits(&["general".into(), "anime".into(), "people".into()]).unwrap(), "111");
        assert!(categories_to_bits(&["scifi".into()]).is_err());
    }

    #[test]
    fn purity_bits() {
        assert_eq!(purity_to_bits("sfw").unwrap(), "100");
        assert_eq!(purity_to_bits("sketchy").unwrap(), "110");
        assert_eq!(purity_to_bits("nsfw").unwrap(), "111");
        assert!(purity_to_bits("xxx").is_err());
    }

    fn base_opts() -> WallhavenOpts {
        WallhavenOpts {
            query: Some("cyberpunk city".into()),
            sorting: None,
            order: "desc".into(),
            purity: "sfw".into(),
            categories: vec!["general".into(), "anime".into()],
            atleast: Some("3840x2160".into()),
            resolutions: None,
            ratios: Some("16x9".into()),
            colors: Some("#CC0D0D".into()),
            top_range: None,
            api_key: None,
            limit: 10,
            pages: 0,
        }
    }

    #[test]
    fn builds_query_pairs() {
        let pairs = build_query(&base_opts(), 2).unwrap();
        let get = |k: &str| pairs.iter().find(|(a, _)| a == k).map(|(_, b)| b.clone());
        assert_eq!(get("q").as_deref(), Some("cyberpunk city"));
        assert_eq!(get("categories").as_deref(), Some("110"));
        assert_eq!(get("purity").as_deref(), Some("100"));
        assert_eq!(get("sorting").as_deref(), Some("relevance"));
        assert_eq!(get("order").as_deref(), Some("desc"));
        assert_eq!(get("atleast").as_deref(), Some("3840x2160"));
        assert_eq!(get("ratios").as_deref(), Some("16x9"));
        assert_eq!(get("colors").as_deref(), Some("cc0d0d"));
        assert_eq!(get("page").as_deref(), Some("2"));
        assert!(get("apikey").is_none());
    }

    #[test]
    fn nsfw_requires_key() {
        let mut o = base_opts();
        o.purity = "nsfw".into();
        assert!(build_query(&o, 1).is_err());
        o.api_key = Some("secret".into());
        let pairs = build_query(&o, 1).unwrap();
        assert!(pairs.iter().any(|(k, v)| k == "apikey" && v == "secret"));
    }

    #[test]
    fn default_sorting_without_query_is_date_added() {
        let mut o = base_opts();
        o.query = None;
        let pairs = build_query(&o, 1).unwrap();
        assert!(pairs.iter().any(|(k, v)| k == "sorting" && v == "date_added"));
        assert!(!pairs.iter().any(|(k, _)| k == "q"));
    }
}