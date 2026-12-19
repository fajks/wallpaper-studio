use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use anyhow::{bail, Result};
use regex::Regex;
use reqwest::blocking::Client;

use crate::common::{ext_from_url, DownloadTask};
use crate::html;
use crate::http::{self, download_all};

const SITE: &str = "https://desktopography.net";

#[derive(Debug, Clone)]
pub struct DesktopographyOpts {
    /// 自定义起点 URL：可以是列表页（/portfolios/）也可以是单个作品详情页（/portfolios/<slug>/）
    pub url: Option<String>,
    pub pages: usize,
    pub limit: usize,
}

fn listing_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:https?://(?:www\.)?desktopography\.net)?/portfolios/([a-z0-9][a-z0-9\-]*)/?"#).unwrap()
    })
}

fn img_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)(?:https?:)?//[^"'\s<>()]+?\.(?:jpe?g|png)"#).unwrap())
}

const NOT_A_PORTFOLIO: &[&str] = &["page", "category", "tag", "feed", "type", "author", "home"];

/// 判断某个 URL 是否看起来像单个作品详情页。
pub fn is_portfolio_detail(url: &str) -> bool {
    if !url.contains("desktopography.net") {
        return false;
    }
    if let Some(c) = listing_regex().captures(url) {
        let slug = &c[1];
        let path = url.split(['?', '#']).next().unwrap_or(url);
        let trimmed = path.trim_end_matches('/');
        // 详情页形如 https://desktopography.net/portfolios/home-on-the-range
        return !NOT_A_PORTFOLIO.contains(&slug) && trimmed.ends_with(slug) && !path.contains("/page/");
    }
    false
}

/// 从列表页解析作品详情链接。
pub fn parse_listing(html: &str, base_url: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for cap in listing_regex().captures_iter(html) {
        let slug = cap[1].to_ascii_lowercase();
        if NOT_A_PORTFOLIO.contains(&slug.as_str()) {
            continue;
        }
        if seen.insert(slug.clone()) {
            let detail = match html::absolute_url(base_url, &format!("/portfolios/{slug}/")) {
                Some(u) => u,
                None => format!("{SITE}/portfolios/{slug}/"),
            };
            out.push((slug, detail));
        }
    }
    out
}

fn should_skip_image(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if lower.contains("logo")
        || lower.contains("icon")
        || lower.contains("favicon")
        || lower.contains("sprite")
        || lower.contains("avatar")
        || lower.contains("placeholder")
        || lower.contains("gravatar")
        || lower.contains("/themes/")
        || lower.contains("/plugins/")
    {
        return true;
    }
    if let Some((w, h)) = html::parse_dimensions(&lower) {
        // 过滤明显是缩略图的尺寸
        if w < 1000 && h < 1000 {
            return true;
        }
    }
    false
}

/// 详情页解析结果：原图、缩略图、分辨率。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedImage {
    pub image_url: String,
    pub thumb_url: Option<String>,
    pub resolution: Option<String>,
}

/// 从详情页 HTML 中挑选分辨率最高的图片。
pub fn parse_detail(html_text: &str, page_url: &str) -> Option<ResolvedImage> {
    let og = html::extract_og_image(html_text);
    let mut candidates: Vec<(String, Option<(u32, u32)>)> = Vec::new();
    let mut seen = HashSet::new();
    for m in img_regex().find_iter(html_text) {
        let raw = html::html_unescape(m.as_str());
        let abs = match html::absolute_url(page_url, &raw) {
            Some(u) => u,
            None => continue,
        };
        if !seen.insert(abs.clone()) {
            continue;
        }
        if should_skip_image(&abs) {
            continue;
        }
        let dims = html::parse_dimensions(&abs);
        candidates.push((abs, dims));
    }
    if candidates.is_empty() {
        if let Some(og) = og {
            let dims = html::parse_dimensions(&og);
            return Some(ResolvedImage {
                image_url: og.clone(),
                thumb_url: Some(og),
                resolution: dims.map(|(w, h)| format!("{w}x{h}")),
            });
        }
        return None;
    }

    // 有明确尺寸的候选里挑面积最大的
    let with_dims: Vec<&(String, Option<(u32, u32)>)> = candidates.iter().filter(|c| c.1.is_some()).collect();
    let (best, dims) = if !with_dims.is_empty() {
        let b = with_dims
            .iter()
            .max_by_key(|c| {
                let (w, h) = c.1.unwrap();
                w as u64 * h as u64
            })
            .unwrap();
        (b.0.clone(), b.1)
    } else {
        // 没写尺寸：优先选链接里带 download/2560/3840 等字样的，否则取第一个
        let preferred = candidates
            .iter()
            .find(|c| {
                let l = c.0.to_ascii_lowercase();
                l.contains("download") || l.contains("2560") || l.contains("3840") || l.contains("2880") || l.contains("original")
            })
            .unwrap_or(&candidates[0]);
        (preferred.0.clone(), None)
    };

    let mut thumb = og.filter(|g| g != &best);
    if thumb.is_none() {
        // 选面积最小且不等于原图的候选作为缩略图
        thumb = candidates
            .iter()
            .filter(|c| c.0 != best)
            .min_by_key(|c| {
                let (w, h) = c.1.unwrap_or((0, 0));
                w as u64 * h as u64
            })
            .map(|c| c.0.clone());
    }
    Some(ResolvedImage {
        image_url: best,
        thumb_url: thumb,
        resolution: dims.map(|(w, h)| format!("{w}x{h}")),
    })
}

fn title_from_slug(slug: &str) -> String {
    slug.replace('-', " ")
}

/// 只收集列表，不下载。
pub fn collect(client: &Client, opts: &DesktopographyOpts) -> Result<Vec<DownloadTask>> {
    if opts.limit == 0 && opts.pages == 0 {
        bail!("--limit 和 --pages 不能同时为 0（会无限抓取）");
    }
    let start = opts
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{SITE}/portfolios/"));

    let mut entries: Vec<(String, String)> = Vec::new();
    let mut seen_slugs: HashSet<String> = HashSet::new();

    if is_portfolio_detail(&start) {
        let slug = listing_regex()
            .captures(&start)
            .map(|c| c[1].to_ascii_lowercase())
            .unwrap_or_else(|| "wallpaper".to_string());
        entries.push((slug.clone(), start.clone()));
        seen_slugs.insert(slug);
    } else {
        let max_pages = if opts.pages > 0 { opts.pages as u64 } else { 100 };
        let mut next_url = Some(start.clone());
        let mut page: u64 = 1;
        while let Some(url) = next_url.take() {
            if page > max_pages {
                break;
            }
            if opts.limit > 0 && entries.len() >= opts.limit {
                break;
            }
            let page_html = http::get_html(client, &url, Some(&format!("{SITE}/")), None)?;
            let found = parse_listing(&page_html, &url);
            if found.is_empty() {
                break;
            }
            let before = entries.len();
            for (slug, detail) in found {
                if seen_slugs.insert(slug.clone()) {
                    entries.push((slug, detail));
                    if opts.limit > 0 && entries.len() >= opts.limit {
                        break;
                    }
                }
            }
            if entries.len() == before {
                break;
            }
            next_url = html::find_next_href(&page_html, &url);
            page += 1;
            if next_url.is_some() {
                thread::sleep(Duration::from_millis(500));
            }
        }
    }

    let mut tasks = Vec::new();
    for (i, (slug, detail_url)) in entries.iter().enumerate() {
        let detail_html = match http::get_html(client, detail_url, Some(&format!("{SITE}/")), None) {
            Ok(h) => h,
            Err(err) => {
                eprintln!("  ! Desktopography 详情页获取失败（{}）：{}", detail_url, err);
                continue;
            }
        };
        match parse_detail(&detail_html, detail_url) {
            Some(img) => {
                let ext = ext_from_url(&img.image_url);
                tasks.push(DownloadTask {
                    source: "desktopography".into(),
                    id: slug.clone(),
                    title: Some(title_from_slug(slug)),
                    image_url: img.image_url,
                    ext,
                    resolution: img.resolution,
                    referer: Some(format!("{SITE}/")),
                    thumb_url: img.thumb_url,
                    page_url: Some(detail_url.clone()),
                });
            }
            None => eprintln!("  ! 未找到可用图片链接：{detail_url}"),
        }
        if i + 1 < entries.len() {
            thread::sleep(Duration::from_millis(350));
        }
    }
    Ok(tasks)
}

pub fn run(
    client: &Client,
    opts: &DesktopographyOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("Desktopography：收集到 {} 条结果。", tasks.len());
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_portfolio_listing() {
        let html = r#"
            <a href="https://desktopography.net/portfolios/home-on-the-range/">Home on the Range</a>
            <a href="/portfolios/blue-hour/">Blue Hour</a>
            <a href="/portfolios/page/2/">Next</a>
            <a href="/portfolios/category/nature/">Nature</a>
            <a href="/portfolios/home-on-the-range/">dup</a>
        "#;
        let items = parse_listing(html, "https://desktopography.net/portfolios/");
        let slugs: Vec<&str> = items.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(slugs, vec!["home-on-the-range", "blue-hour"]);
        assert_eq!(items[0].1, "https://desktopography.net/portfolios/home-on-the-range/");
    }

    #[test]
    fn picks_largest_image_from_detail() {
        let html = r#"
            <meta property="og:image" content="https://desktopography.net/wp-content/uploads/home-on-the-range-1200x675.jpg">
            <img src="https://desktopography.net/wp-content/uploads/logo.png">
            <img src="https://desktopography.net/wp-content/uploads/home-on-the-range-1200x675.jpg">
            <a href="https://desktopography.net/wp-content/uploads/home-on-the-range-3840x2160.jpg">Download 4K</a>
            <img src="https://desktopography.net/wp-content/uploads/home-on-the-range-2560x1440.jpg">
        "#;
        let r = parse_detail(html, "https://desktopography.net/portfolios/home-on-the-range/").unwrap();
        assert_eq!(r.image_url, "https://desktopography.net/wp-content/uploads/home-on-the-range-3840x2160.jpg");
        assert_eq!(r.resolution.as_deref(), Some("3840x2160"));
        assert_eq!(r.thumb_url.as_deref(), Some("https://desktopography.net/wp-content/uploads/home-on-the-range-1200x675.jpg"));
    }

    #[test]
    fn detects_detail_urls() {
        assert!(is_portfolio_detail("https://desktopography.net/portfolios/home-on-the-range/"));
        assert!(!is_portfolio_detail("https://desktopography.net/portfolios/"));
        assert!(!is_portfolio_detail("https://desktopography.net/portfolios/page/2/"));
        assert!(!is_portfolio_detail("https://example.com/portfolios/x/"));
    }
}