//! Picjumbo：免 Key、国内可直连的免费图库（WordPress 站点）。
//!
//! 页面结构（已实测）：列表里每张图都长这样
//! ```html
//! <a href="https://picjumbo.com/aerial-view-.../"><img srcset="//i0.wp.com/picjumbo.com/wp-content/uploads/aerial-view-....jpg?w=600&quality=80 600w"></a>
//! ```
//! - 缩略图走 `iN.wp.com`（WordPress Photon 图片 CDN）的代理，`?w=600` 是压缩参数；
//!   **2026-12-19 实测：国内用户本机 `i0/i1/i2.wp.com` 被墙，`i3.wp.com` 可以直连**，
//!   所以这里统一用 `i3.wp.com`；gui.rs 的 thumb_worker 里还会在 i3/i0/i1/i2 之间自动回退；
//! - 去掉 `i0.wp.com/` 前缀和 `?w=` 参数就是原图，实测 `206 Partial Content`，可以直接下载。
//!
//! 分类：`https://picjumbo.com/free-photos/<分类>/`（实测 200）；翻页：`/free-photos/<分类>/page/N/`。
//! 站内搜索 `/?s=` 会跳转到 `/search/<词>`，而那条路径被 Cloudflare 403，所以这里只走分类。

use std::collections::HashSet;

use anyhow::Result;
use regex::Regex;
use reqwest::blocking::Client;

use crate::common::DownloadTask;
use crate::http;

const BASE: &str = "https://picjumbo.com";

#[derive(Debug, Clone, Default)]
pub struct PicjumboOpts {
    pub query: Option<String>,
    pub limit: usize,
    pub pages: usize,
}

/// 列表页地址。
/// 实测：站内搜索 `/?s=xxx` 会 302 到 `/search/xxx`，而那条路径被 Cloudflare 直接 403，
/// 所以这里不走搜索，改用「分类页」：`/free-photos/<分类>/`（实测 200），翻页 `/page/N/`。
fn page_url(query: Option<&str>, page: usize) -> String {
    let cat = query
        .map(slug_of)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "wallpapers".to_string());
    if page <= 1 {
        format!("{BASE}/free-photos/{cat}/")
    } else {
        format!("{BASE}/free-photos/{cat}/page/{page}/")
    }
}

/// 把关键词变成分类 slug：`Green Forest` → `green-forest`，中文等非 ASCII 直接丢弃
fn slug_of(s: &str) -> String {
    let mut out = String::new();
    for ch in s.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() || ch == '_' || ch == '-' {
            if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// 从 HTML 里抽出 (原图直链, 缩略图, 详情页, 标题)
fn parse(html: &str) -> Vec<(String, String, Option<String>, Option<String>)> {
    let anchor = Regex::new(r#"(?s)<a[^>]+href="https://picjumbo\.com/([a-z0-9][a-z0-9-]*)/"[^>]*>(.{0,2000}?)</a>"#)
        .expect("anchor regex");
    let upload = Regex::new(r#"wp-content/uploads/([A-Za-z0-9._-]+\.(?:jpe?g|png))"#).expect("upload regex");
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cap in anchor.captures_iter(html) {
        let slug = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let inner = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        // 站点自己的介绍页（about / license 之类）不是图片
        if matches!(slug, "about" | "license" | "contact" | "faq" | "privacy" | "terms" | "blog") {
            continue;
        }
        let Some(file) = upload.captures(inner).and_then(|c| c.get(1)).map(|m| m.as_str().to_string())
        else {
            continue;
        };
        let original = format!("{BASE}/wp-content/uploads/{file}");
        if !seen.insert(original.clone()) {
            continue;
        }
        let thumb = format!("https://i3.wp.com/picjumbo.com/wp-content/uploads/{file}?w=600&quality=80");
        let title = slug
            .replace('-', " ")
            .replace(" free image", "")
            .replace(" free photo", "");
        out.push((
            original,
            thumb,
            Some(format!("{BASE}/{slug}/")),
            Some(title.trim().to_string()),
        ));
    }
    out
}

pub fn collect(client: &Client, opts: &PicjumboOpts) -> Result<Vec<DownloadTask>> {
    let limit = opts.limit.clamp(1, 200);
    let pages = opts.pages.clamp(1, 20);
    let mut out: Vec<DownloadTask> = Vec::new();
    let mut seen = HashSet::new();
    let mut last_err: Option<anyhow::Error> = None;

    for page in 1..=pages {
        if out.len() >= limit {
            break;
        }
        let url = page_url(opts.query.as_deref(), page);
        let html = match http::get_html(client, &url, Some(BASE), None) {
            Ok(h) => h,
            Err(e) => {
                // 第一页失败重试一次（站点偶发 5xx / 限速）
                if page == 1 {
                    std::thread::sleep(std::time::Duration::from_millis(700));
                    match http::get_html(client, &url, Some(BASE), None) {
                        Ok(h) => h,
                        Err(e2) => {
                            last_err = Some(e2);
                            let _ = e;
                            break;
                        }
                    }
                } else {
                    last_err = Some(e);
                    break;
                }
            }
        };
        for (original, thumb, page_url, title) in parse(&html) {
            if !seen.insert(original.clone()) {
                continue;
            }
            let ext = original
                .rsplit('.')
                .next()
                .unwrap_or("jpg")
                .to_ascii_lowercase();
            let id = original
                .rsplit('/')
                .next()
                .unwrap_or("")
                .trim_end_matches(&format!(".{ext}"))
                .to_string();
            out.push(DownloadTask {
                source: "picjumbo".into(),
                id,
                title,
                image_url: original,
                ext,
                // 站点不直接给分辨率（原图多为 4000px 以上长边）
                resolution: None,
                referer: Some(BASE.to_string()),
                thumb_url: Some(thumb),
                page_url,
            });
            if out.len() >= limit {
                break;
            }
        }
    }

    if out.is_empty() {
        if let Some(e) = last_err {
            return Err(e);
        }
        anyhow::bail!("Picjumbo 没有解析到图片，站点结构可能变了");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listing_block() {
        let html = r#"<a href="https://picjumbo.com/aerial-view-of-ocean/"><img srcset="//i0.wp.com/picjumbo.com/wp-content/uploads/aerial-view-of-ocean-free-image.jpg?w=600&quality=80 600w"></a>
            <a href="https://picjumbo.com/about/">about</a>"#;
        let items = parse(html);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].0,
            "https://picjumbo.com/wp-content/uploads/aerial-view-of-ocean-free-image.jpg"
        );
        assert_eq!(items[0].2.as_deref(), Some("https://picjumbo.com/aerial-view-of-ocean/"));
        assert_eq!(items[0].3.as_deref(), Some("aerial view of ocean"));
        // 缩略图优先用国内可直连的 i3.wp.com（i0/i1/i2 在国内被墙）
        assert!(
            items[0].1.starts_with("https://i3.wp.com/picjumbo.com/wp-content/uploads/"),
            "unexpected thumb: {}",
            items[0].1
        );
    }

    #[test]
    fn builds_category_page_urls() {
        assert_eq!(page_url(None, 1), "https://picjumbo.com/free-photos/wallpapers/");
        assert_eq!(page_url(Some("coffee"), 1), "https://picjumbo.com/free-photos/coffee/");
        assert_eq!(
            page_url(Some("coffee"), 3),
            "https://picjumbo.com/free-photos/coffee/page/3/"
        );
        assert_eq!(page_url(Some("Green Forest"), 1), "https://picjumbo.com/free-photos/green-forest/");
        // 纯中文关键词没有对应分类，回落到壁纸分类而不是拼出乱码 URL
        assert_eq!(page_url(Some("冰岛 极光"), 1), "https://picjumbo.com/free-photos/wallpapers/");
    }
}