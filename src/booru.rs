//! Konachan / Yande.re 共用的 Boory（弹幕图站）JSON 接口模块。

use std::collections::HashSet;
use std::path::Path;
use std::thread;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{ext_from_url, DownloadTask};
use crate::http::download_all;

pub const KONACHAN_HOST: &str = "https://konachan.com";
pub const KONACHAN_SAFE_HOST: &str = "https://konachan.net";
pub const YANDE_HOST: &str = "https://yande.re";

#[derive(Debug, Clone)]
pub struct BooruOpts {
    /// 写入 DownloadTask.source 与文件名前缀：konachan / yande
    pub source: String,
    /// 站点根地址，如 https://konachan.com
    pub host: String,
    pub query: Option<String>,
    /// safe / questionable / explicit / all
    pub rating: String,
    pub pages: usize,
    pub limit: usize,
}

#[derive(Debug, Deserialize)]
struct BooruPost {
    id: u64,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    file_url: Option<String>,
    #[serde(default)]
    sample_url: Option<String>,
    #[serde(default)]
    preview_url: Option<String>,
    #[serde(default)]
    jpeg_url: Option<String>,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    #[allow(dead_code)]
    rating: Option<String>,
}

fn normalize_url(url: &str) -> Option<String> {
    let u = url.trim();
    if u.is_empty() {
        return None;
    }
    if let Some(rest) = u.strip_prefix("//") {
        Some(format!("https://{rest}"))
    } else if let Some(rest) = u.strip_prefix("http://") {
        Some(format!("https://{rest}"))
    } else if u.starts_with("https://") {
        Some(u.to_string())
    } else {
        None
    }
}

/// 生成最终 tags 查询串：用户关键词 + rating 过滤。
pub fn build_tags(query: Option<&str>, rating: &str) -> String {
    let mut parts: Vec<String> = query
        .map(str::trim)
        .unwrap_or("")
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    let r = rating.trim().to_ascii_lowercase();
    match r.as_str() {
        "all" | "" => {}
        "safe" | "questionable" | "explicit" | "sensitive" => parts.push(format!("rating:{r}")),
        _ => parts.push("rating:safe".to_string()),
    }
    parts.join(" ")
}

/// 从 tags 字符串中挑出可读的标题片段（剔除 rating:/score:/user: 这类元标签）。
pub fn title_from_tags(tags: &str) -> Option<String> {
    let picked: Vec<String> = tags
        .split_whitespace()
        .filter(|t| !t.contains(':') && !t.is_empty())
        .take(3)
        .map(|t| t.replace('_', " "))
        .collect();
    if picked.is_empty() {
        None
    } else {
        Some(picked.join(" "))
    }
}

fn post_to_task(p: BooruPost, source: &str, host: &str) -> Option<DownloadTask> {
    let candidate = [&p.file_url, &p.sample_url, &p.jpeg_url]
        .into_iter()
        .filter_map(|o| o.as_deref())
        .filter_map(normalize_url)
        .next()?;
    let thumb = [&p.preview_url, &p.sample_url, &p.jpeg_url]
        .into_iter()
        .filter_map(|o| o.as_deref())
        .filter_map(normalize_url)
        .next();
    let ext = ext_from_url(&candidate);
    let resolution = if p.width > 0 && p.height > 0 {
        Some(format!("{}x{}", p.width, p.height))
    } else {
        None
    };
    let base = host.trim_end_matches('/');
    Some(DownloadTask {
        source: source.to_string(),
        id: p.id.to_string(),
        title: title_from_tags(&p.tags),
        image_url: candidate,
        ext,
        resolution,
        referer: Some(format!("{base}/")),
        thumb_url: thumb,
        page_url: Some(format!("{base}/post/show/{}", p.id)),
    })
}

/// 解析 post.json 响应。
pub fn parse_posts(body: &str, source: &str, host: &str) -> Result<Vec<DownloadTask>> {
    let trimmed = body.trim_start();
    if trimmed.starts_with('<') {
        bail!(
            "站点返回了 HTML 而不是 JSON（很可能被 Cloudflare 拦截或触发了人机验证）。可尝试换网络/代理，或使用 --safe（Konachan 安全镜像 konachan.net）后重试。"
        );
    }
    let value: Value = serde_json::from_str(body).with_context(|| {
        format!("Booru 返回了无法解析的内容：{}", body.chars().take(200).collect::<String>())
    })?;
    if let Some(arr) = value.as_array() {
        let posts: Vec<BooruPost> = arr
            .iter()
            .cloned()
            .map(serde_json::from_value)
            .collect::<std::result::Result<Vec<_>, _>>()
            .context("解析 Booru 帖子字段失败")?;
        Ok(posts
            .into_iter()
            .filter_map(|p| post_to_task(p, source, host))
            .collect())
    } else if let Some(msg) = value.get("error").and_then(|e| e.as_str()) {
        bail!("Booru 接口返回错误：{msg}");
    } else {
        bail!("Booru 接口返回了意外的 JSON 结构：{}", body.chars().take(200).collect::<String>());
    }
}

fn fetch_page(client: &Client, opts: &BooruOpts, page: u64, per_page: usize) -> Result<String> {
    let base = opts.host.trim_end_matches('/');
    let tags = build_tags(opts.query.as_deref(), &opts.rating);
    let mut pairs: Vec<(String, String)> = vec![
        ("limit".into(), per_page.min(100).to_string()),
        ("page".into(), page.to_string()),
    ];
    if !tags.is_empty() {
        pairs.push(("tags".into(), tags));
    }
    let url = format!("{base}/post.json");
    let resp = client
        .get(&url)
        .query(&pairs)
        .header("Accept", "application/json")
        .header("User-Agent", crate::http::DEFAULT_UA)
        .header("Referer", format!("{base}/"))
        .send()
        .with_context(|| format!("请求 {url} 失败（检查网络/代理是否能访问该站）"))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if status.as_u16() == 403 || status.as_u16() == 503 {
        let lower = body.to_ascii_lowercase();
        if lower.contains("cloudflare") || lower.contains("just a moment") || body.trim_start().starts_with('<') {
            bail!(
                "HTTP {}：{url} 被 Cloudflare 拦截。请尝试切换网络/开启代理，Konachan 可加 --safe 走 konachan.net 镜像。",
                status.as_u16()
            );
        }
    }
    if !status.is_success() {
        bail!(
            "HTTP {}：{url}（{}）",
            status.as_u16(),
            body.chars().take(160).collect::<String>()
        );
    }
    Ok(body)
}

/// 只收集列表（供 Web UI / 其他模块使用），不下载。
pub fn collect(client: &Client, opts: &BooruOpts) -> Result<Vec<DownloadTask>> {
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
        let remaining = if opts.limit > 0 { opts.limit - tasks.len() } else { 100 };
        let per_page = remaining.clamp(1, 100);
        let body = fetch_page(client, opts, page, per_page)?;
        let items = parse_posts(&body, &opts.source, &opts.host)?;
        if items.is_empty() {
            break;
        }
        let got = items.len();
        let before = tasks.len();
        for t in items {
            if seen.insert(t.id.clone()) {
                tasks.push(t);
                if opts.limit > 0 && tasks.len() >= opts.limit {
                    break;
                }
            }
        }
        if tasks.len() == before || got < per_page {
            break;
        }
        page += 1;
        thread::sleep(Duration::from_millis(1100));
    }
    Ok(tasks)
}

pub fn run(
    client: &Client,
    opts: &BooruOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("{}：收集到 {} 条结果。", opts.source, tasks.len());
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_tags_with_rating() {
        assert_eq!(build_tags(Some("landscape  sky"), "safe"), "landscape sky rating:safe");
        assert_eq!(build_tags(None, "all"), "");
        assert_eq!(build_tags(Some("girl"), "questionable"), "girl rating:questionable");
        assert_eq!(build_tags(Some("x"), "weird"), "x rating:safe");
    }

    #[test]
    fn picks_title_without_meta_tags() {
        assert_eq!(
            title_from_tags("rating:safe score:12 landscape sky_blue cloud user:neo").as_deref(),
            Some("landscape sky blue cloud")
        );
        assert_eq!(title_from_tags("rating:safe score:1"), None);
    }

    #[test]
    fn parses_posts() {
        let body = r#"[
          {
            "id": 900001,
            "tags": "rating:safe score:42 landscape sky_blue cloud",
            "file_url": "http://konachan.com/image/abc.jpg",
            "sample_url": "https://konachan.com/sample/abc.jpg",
            "preview_url": "https://konachan.com/preview/abc.jpg",
            "width": 3840, "height": 2160, "file_size": 123456
          },
          {
            "id": 900002,
            "tags": "rating:safe",
            "file_url": "",
            "sample_url": "//konachan.com/sample/def.png",
            "preview_url": "//konachan.com/preview/def.png",
            "width": 1920, "height": 1080
          }
        ]"#;
        let tasks = parse_posts(body, "konachan", "https://konachan.com").unwrap();
        assert_eq!(tasks.len(), 2);
        let a = &tasks[0];
        assert_eq!(a.source, "konachan");
        assert_eq!(a.id, "900001");
        assert_eq!(a.image_url, "https://konachan.com/image/abc.jpg");
        assert_eq!(a.ext, "jpg");
        assert_eq!(a.resolution.as_deref(), Some("3840x2160"));
        assert_eq!(a.referer.as_deref(), Some("https://konachan.com/"));
        assert_eq!(a.page_url.as_deref(), Some("https://konachan.com/post/show/900001"));
        assert_eq!(a.title.as_deref(), Some("landscape sky blue cloud"));
        assert_eq!(a.thumb_url.as_deref(), Some("https://konachan.com/preview/abc.jpg"));
        let b = &tasks[1];
        assert_eq!(b.image_url, "https://konachan.com/sample/def.png");
        assert_eq!(b.ext, "png");
        assert_eq!(b.title, None);
    }

    #[test]
    fn rejects_html_body() {
        let err = parse_posts("<!DOCTYPE html><html>Just a moment...</html>", "yande", YANDE_HOST).unwrap_err();
        assert!(err.to_string().contains("HTML"));
    }
}