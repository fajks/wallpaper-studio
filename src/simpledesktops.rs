use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use anyhow::{bail, Result};
use regex::Regex;
use reqwest::blocking::Client;

use crate::common::DownloadTask;
use crate::html;
use crate::http::{self, download_all};

const SITE: &str = "https://simpledesktops.com";
const REFERER: &str = "https://simpledesktops.com/";

#[derive(Debug, Clone)]
pub struct SimpleDesktopsOpts {
    /// 自定义列表入口，默认 https://simpledesktops.com/browse/
    pub url: Option<String>,
    pub pages: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingItem {
    pub slug: String,
    pub title: String,
    pub detail_url: String,
}

fn listing_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:https?://(?:www\.)?simpledesktops\.com)?/browse/desktops/(\d{4}/[a-z]{3}/\d{1,2}/[a-z0-9\-]+)").unwrap()
    })
}

fn desktop_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)download/?\?desktop=(\d+)").unwrap())
}

fn base_list_url(opts: &SimpleDesktopsOpts) -> String {
    opts.url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{SITE}/browse/"))
}

fn page_url(base: &str, page: u64) -> String {
    if page <= 1 {
        base.to_string()
    } else if base.contains('?') {
        format!("{base}&page={page}")
    } else {
        format!("{base}?page={page}")
    }
}

/// 从列表页 HTML 解析壁纸详情链接。
pub fn parse_listing(html: &str) -> Vec<ListingItem> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for cap in listing_regex().captures_iter(html) {
        let slug = cap[1].trim_end_matches('/').to_string();
        if !seen.insert(slug.clone()) {
            continue;
        }
        let last = slug.rsplit('/').next().unwrap_or("").replace('-', " ");
        out.push(ListingItem {
            title: last,
            detail_url: format!("{SITE}/browse/desktops/{slug}/"),
            slug,
        });
    }
    out
}

/// 从详情页 HTML 解析下载 ID 与缩略图。
pub fn parse_detail(html: &str) -> (Option<u64>, Option<String>) {
    let id = desktop_id_regex()
        .captures(html)
        .and_then(|c| c[1].parse::<u64>().ok());
    (id, html::extract_og_image(html))
}

/// 只收集列表（含逐条详情页解析），不下载。
pub fn collect(client: &Client, opts: &SimpleDesktopsOpts) -> Result<Vec<DownloadTask>> {
    if opts.limit == 0 && opts.pages == 0 {
        bail!("--limit 和 --pages 不能同时为 0（会无限抓取）");
    }
    let base = base_list_url(opts);
    let max_pages = if opts.pages > 0 { opts.pages as u64 } else { 100 };

    let mut entries: Vec<ListingItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut page: u64 = 1;
    loop {
        if page > max_pages {
            break;
        }
        if opts.limit > 0 && entries.len() >= opts.limit {
            break;
        }
        let url = page_url(&base, page);
        let html = http::get_html(client, &url, Some(REFERER), None)?;
        let found = parse_listing(&html);
        if found.is_empty() {
            break;
        }
        let before = entries.len();
        for e in found {
            if seen.insert(e.slug.clone()) {
                entries.push(e);
                if opts.limit > 0 && entries.len() >= opts.limit {
                    break;
                }
            }
        }
        if entries.len() == before {
            break;
        }
        if opts.pages == 0 && opts.limit == 0 {
            break;
        }
        page += 1;
        thread::sleep(Duration::from_millis(400));
    }

    let mut tasks: Vec<DownloadTask> = Vec::new();
    let mut unresolved = 0usize;
    for (i, e) in entries.iter().enumerate() {
        let detail_html = match http::get_html(client, &e.detail_url, Some(REFERER), None) {
            Ok(h) => h,
            Err(err) => {
                eprintln!("  ! Simple Desktops 详情页获取失败（{}）：{}", e.detail_url, err);
                unresolved += 1;
                continue;
            }
        };
        let (desktop_id, og_image) = parse_detail(&detail_html);
        match desktop_id {
            Some(id) => {
                tasks.push(DownloadTask {
                    source: "simpledesktops".into(),
                    id: id.to_string(),
                    title: Some(e.title.clone()),
                    image_url: format!("{SITE}/download/?desktop={id}"),
                    ext: "jpg".into(),
                    resolution: None,
                    referer: Some(REFERER.into()),
                    thumb_url: og_image,
                    page_url: Some(e.detail_url.clone()),
                });
            }
            None => {
                unresolved += 1;
                eprintln!("  ! 未能解析下载 ID（第 {} 张）：{}", i + 1, e.detail_url);
            }
        }
        if i + 1 < entries.len() {
            thread::sleep(Duration::from_millis(220));
        }
    }
    if unresolved > 0 {
        eprintln!("Simple Desktops：{} 张解析失败。", unresolved);
    }
    Ok(tasks)
}

pub fn run(
    client: &Client,
    opts: &SimpleDesktopsOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("Simple Desktops：收集到 {} 条结果。", tasks.len());
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listing_links() {
        let html = r#"
            <a href="https://simpledesktops.com/browse/desktops/2023/feb/23/raspberry-pi/"><img></a>
            <a href="/browse/desktops/2022/sep/15/loading-wallpaper/">Loading</a>
            <a href="/browse/desktops/2023/feb/23/raspberry-pi/">dup</a>
            <a href="/about/">About</a>
        "#;
        let items = parse_listing(html);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "raspberry pi");
        assert_eq!(items[0].detail_url, "https://simpledesktops.com/browse/desktops/2023/feb/23/raspberry-pi/");
        assert_eq!(items[1].slug, "2022/sep/15/loading-wallpaper");
    }

    #[test]
    fn parses_detail() {
        let html = r#"
            <meta property="og:image" content="https://simpledesktops.com/static/raspberry-pi.png">
            <a href="https://simpledesktops.com/download/?desktop=6545">Download</a>
        "#;
        let (id, og) = parse_detail(html);
        assert_eq!(id, Some(6545));
        assert_eq!(og.as_deref(), Some("https://simpledesktops.com/static/raspberry-pi.png"));
    }

    #[test]
    fn builds_page_urls() {
        assert_eq!(page_url("https://simpledesktops.com/browse/", 1), "https://simpledesktops.com/browse/");
        assert_eq!(page_url("https://simpledesktops.com/browse/", 2), "https://simpledesktops.com/browse/?page=2");
    }
}