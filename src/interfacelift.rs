use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use regex::Regex;
use reqwest::blocking::Client;

use crate::common::{ext_from_url, DownloadTask};
use crate::html;
use crate::http::{self, download_all};

const SITE: &str = "https://interfacelift.com";
const DEFAULT_RES: &str = "2560x1600";

#[derive(Debug, Clone)]
pub struct InterfaceLiftOpts {
    /// 目标分辨率，如 2560x1600 / 1920x1080 / 3840x2160
    pub resolution: String,
    /// 排序：date / downloads / rating
    pub sort: String,
    /// 自定义列表入口（默认 https://interfacelift.com/wallpaper/downloads/{sort}/widescreen/{res}/）
    pub url: Option<String>,
    pub pages: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingItem {
    pub id: u64,
    pub slug: String,
    pub title: String,
    pub detail_url: String,
}

fn detail_link_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)/wallpaper/details/(\d+)/([^"'\s<>]+?\.html)"#).unwrap())
}

fn image_url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)(?:https?:)?(?://|/)[^"'\s<>()]+?\.(?:jpe?g|png)"#).unwrap())
}

fn slug_to_title(slug: &str) -> String {
    let s = slug.trim_end_matches(".html").replace('_', " ").replace('+', " ");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 生成旧版直链用的 slug：小写字母数字与下划线。
pub fn clean_download_slug(slug: &str) -> String {
    let base = slug.trim_end_matches(".html");
    let mut out = String::new();
    let mut last_us = false;
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "wallpaper".to_string()
    } else {
        trimmed
    }
}

/// 旧版直链模板：`https://interfacelift.com/wallpaper/downloads/02105_blue_forest_2560x1600.jpg`
pub fn legacy_download_url(id: u64, slug: &str, resolution: &str) -> String {
    format!(
        "{SITE}/wallpaper/downloads/{:05}_{}_{}.jpg",
        id,
        clean_download_slug(slug),
        resolution
    )
}

/// 从列表页解析壁纸条目。
pub fn parse_listing(html_text: &str, base_url: &str) -> Vec<ListingItem> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for cap in detail_link_regex().captures_iter(html_text) {
        let id: u64 = match cap[1].parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        if !seen.insert(id) {
            continue;
        }
        let slug = cap[2].to_string();
        let href = format!("/wallpaper/details/{id}/{slug}");
        let detail_url = html::absolute_url(base_url, &href).unwrap_or_else(|| format!("{SITE}{href}"));
        out.push(ListingItem {
            id,
            title: slug_to_title(&slug),
            slug,
            detail_url,
        });
    }
    out
}

/// 列表分页猜测：第 2 页起为 `{base}/index_2.html`（InterfaceLIFT 历史分页形式）。
pub fn page_url(base: &str, page: u64) -> String {
    if page <= 1 {
        base.to_string()
    } else {
        format!("{}/index_{page}.html", base.trim_end_matches('/'))
    }
}

fn should_skip_image(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["thumb", "logo", "icon", "banner", "avatar", "sprite", "button", "advert", "/ads/", "loading"]
        .iter()
        .any(|k| lower.contains(k))
}

/// 详情页解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedImage {
    pub image_url: String,
    pub thumb_url: Option<String>,
    pub resolution: Option<String>,
}

/// 从详情页提取直链。返回 (选中的直链候选, 缩略图候选列表)。
pub fn parse_detail_candidates(html_text: &str, detail_url: &str) -> (Vec<String>, Vec<String>) {
    let mut images: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for m in image_url_regex().find_iter(html_text) {
        let raw = html::html_unescape(m.as_str());
        let abs = match html::absolute_url(detail_url, &raw) {
            Some(u) => u,
            None => continue,
        };
        if !seen.insert(abs.clone()) {
            continue;
        }
        images.push(abs);
    }
    let og = html::extract_og_image(html_text).into_iter().collect::<Vec<_>>();
    (images, og)
}

/// 在候选里按“包含目标分辨率优先 → 分辨率面积最大”挑选。
pub fn pick_image(images: &[String], target_res: &str) -> Option<(String, Option<(u32, u32)>)> {
    let target = target_res.trim().to_ascii_lowercase();
    let usable: Vec<&String> = images.iter().filter(|u| !should_skip_image(u)).collect();
    if usable.is_empty() {
        return None;
    }
    if !target.is_empty() {
        if let Some(hit) = usable
            .iter()
            .find(|u| u.to_ascii_lowercase().contains(&format!("_{target}.")) || u.to_ascii_lowercase().contains(&format!("{target}.")))
        {
            let dims = html::parse_dimensions(hit);
            return Some(((*hit).clone(), dims));
        }
    }
    let best = usable
        .iter()
        .filter_map(|u| html::parse_dimensions(u).map(|d| ((*u).clone(), d)))
        .max_by_key(|(_, (w, h))| *w as u64 * *h as u64);
    if let Some((u, d)) = best {
        return Some((u, Some(d)));
    }
    Some((usable[0].clone(), None))
}

fn pick_thumb(images: &[String], og: &[String], best: &str) -> Option<String> {
    if let Some(g) = og.first() {
        if g != best {
            return Some(g.clone());
        }
    }
    let usable: Vec<&String> = images.iter().filter(|u| u.as_str() != best && !u.to_ascii_lowercase().contains("logo")).collect();
    let with_dims = usable
        .iter()
        .filter_map(|u| html::parse_dimensions(u).map(|d| ((*u).clone(), d)))
        .filter(|(_, (w, h))| *w >= 300 && *h >= 200)
        .min_by_key(|(_, (w, h))| *w as u64 * *h as u64);
    with_dims.map(|(u, _)| u).or_else(|| usable.first().map(|s| (*s).clone()))
}

/// 只收集列表，不下载。
pub fn collect(client: &Client, opts: &InterfaceLiftOpts) -> Result<Vec<DownloadTask>> {
    if opts.limit == 0 && opts.pages == 0 {
        bail!("--limit 和 --pages 不能同时为 0（会无限抓取）");
    }
    let res = if opts.resolution.trim().is_empty() {
        DEFAULT_RES.to_string()
    } else {
        opts.resolution.trim().to_string()
    };
    if html::parse_dimensions(&res).is_none() {
        bail!("分辨率格式不正确：{res}（应类似 2560x1600）");
    }
    let sort = if opts.sort.trim().is_empty() { "date" } else { opts.sort.trim() };
    let base = opts
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{SITE}/wallpaper/downloads/{sort}/widescreen/{res}/"));
    let referer = format!("{SITE}/");

    let max_pages = if opts.pages > 0 { opts.pages as u64 } else { 100 };
    let mut entries: Vec<ListingItem> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut page: u64 = 1;
    loop {
        if page > max_pages {
            break;
        }
        if opts.limit > 0 && entries.len() >= opts.limit {
            break;
        }
        let url = page_url(&base, page);
        let page_html = match http::get_html(client, &url, Some(&referer), None) {
            Ok(h) => h,
            Err(err) => {
                if page == 1 {
                    return Err(err).with_context(|| format!("无法打开 InterfaceLIFT 列表页 {url}，可用 --url 指定一个可用的列表页"));
                }
                // 猜测的后续分页不存在时静默结束
                break;
            }
        };
        let found = parse_listing(&page_html, &url);
        if found.is_empty() {
            break;
        }
        let before = entries.len();
        for e in found {
            if seen.insert(e.id) {
                entries.push(e);
                if opts.limit > 0 && entries.len() >= opts.limit {
                    break;
                }
            }
        }
        if entries.len() == before {
            break;
        }
        page += 1;
        thread::sleep(Duration::from_millis(400));
    }

    let mut tasks = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let detail_html = match http::get_html(client, &e.detail_url, Some(&referer), None) {
            Ok(h) => h,
            Err(err) => {
                eprintln!("  ! InterfaceLIFT 详情页获取失败（{}）：{}", e.detail_url, err);
                continue;
            }
        };
        let (images, og) = parse_detail_candidates(&detail_html, &e.detail_url);
        let picked = pick_image(&images, &res);
        let legacy = legacy_download_url(e.id, &e.slug, &res);

        // 候选链接若不是目标分辨率，先用旧版直链模板探测一次
        let mut chosen: Option<ResolvedImage> = None;
        let picked_hits_target = picked
            .as_ref()
            .map(|(u, _)| u.to_ascii_lowercase().contains(&res.to_ascii_lowercase()))
            .unwrap_or(false);
        if !picked_hits_target && http::probe_image(client, &legacy, Some(&e.detail_url)) {
            let thumb = pick_thumb(&images, &og, &legacy);
            chosen = Some(ResolvedImage {
                image_url: legacy.clone(),
                thumb_url: thumb,
                resolution: Some(res.clone()),
            });
        }
        if chosen.is_none() {
            if let Some((u, dims)) = picked {
                let thumb = pick_thumb(&images, &og, &u);
                chosen = Some(ResolvedImage {
                    image_url: u,
                    thumb_url: thumb,
                    resolution: dims.map(|(w, h)| format!("{w}x{h}")),
                });
            }
        }
        if chosen.is_none() && http::probe_image(client, &legacy, Some(&e.detail_url)) {
            let thumb = pick_thumb(&images, &og, &legacy);
            chosen = Some(ResolvedImage {
                image_url: legacy.clone(),
                thumb_url: thumb,
                resolution: Some(res.clone()),
            });
        }
        match chosen {
            Some(img) => {
                let ext = ext_from_url(&img.image_url);
                tasks.push(DownloadTask {
                    source: "interfacelift".into(),
                    id: e.id.to_string(),
                    title: Some(e.title.clone()),
                    image_url: img.image_url,
                    ext,
                    resolution: img.resolution,
                    referer: Some(referer.clone()),
                    thumb_url: img.thumb_url,
                    page_url: Some(e.detail_url.clone()),
                });
            }
            None => eprintln!("  ! 未能解析 InterfaceLIFT 原图直链：{}", e.detail_url),
        }
        if i + 1 < entries.len() {
            thread::sleep(Duration::from_millis(300));
        }
    }
    Ok(tasks)
}

pub fn run(
    client: &Client,
    opts: &InterfaceLiftOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("InterfaceLIFT：收集到 {} 条结果。", tasks.len());
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listing_links() {
        let html = r#"
            <a href="/wallpaper/details/3431/preikestolen,_norway.html"><img src="/thumbs/3431.jpg"></a>
            <a href="https://interfacelift.com/wallpaper/details/2105/blue_forest.html">Blue Forest</a>
            <a href="/wallpaper/details/3431/preikestolen,_norway.html">dup</a>
        "#;
        let items = parse_listing(html, "https://interfacelift.com/wallpaper/downloads/date/widescreen/2560x1600/");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, 3431);
        assert_eq!(items[0].title, "preikestolen, norway");
        assert_eq!(items[0].detail_url, "https://interfacelift.com/wallpaper/details/3431/preikestolen,_norway.html");
        assert_eq!(items[1].id, 2105);
    }

    #[test]
    fn picks_target_resolution_image() {
        let html = r#"
            <meta property="og:image" content="https://interfacelift.com/wallpaper/thumbs/3431.jpg">
            <img src="/wallpaper/thumbs/3431_160x120.jpg">
            <img src="/wallpaper/details/02105_blue_forest_1920x1080.jpg">
            <a href="/wallpaper/details/02105_blue_forest_2560x1600.jpg">Download 2560x1600</a>
        "#;
        let (images, og) = parse_detail_candidates(html, "https://interfacelift.com/wallpaper/details/2105/blue_forest.html");
        assert!(og.is_empty() == false);
        let (best, dims) = pick_image(&images, "2560x1600").unwrap();
        assert_eq!(best, "https://interfacelift.com/wallpaper/details/02105_blue_forest_2560x1600.jpg");
        assert_eq!(dims, Some((2560, 1600)));
        let thumb = pick_thumb(&images, &og, &best).unwrap();
        assert!(thumb.contains("thumbs/3431.jpg"));
    }

    #[test]
    fn legacy_url_format_and_paging() {
        assert_eq!(
            legacy_download_url(2105, "blue_forest.html", "1920x1080"),
            "https://interfacelift.com/wallpaper/downloads/02105_blue_forest_1920x1080.jpg"
        );
        assert_eq!(
            legacy_download_url(3431, "preikestolen,_norway.html", "2560x1600"),
            "https://interfacelift.com/wallpaper/downloads/03431_preikestolen_norway_2560x1600.jpg"
        );
        let base = "https://interfacelift.com/wallpaper/downloads/date/widescreen/2560x1600/";
        assert_eq!(page_url(base, 1), base);
        assert_eq!(page_url(base, 2), "https://interfacelift.com/wallpaper/downloads/date/widescreen/2560x1600/index_2.html");
    }
}