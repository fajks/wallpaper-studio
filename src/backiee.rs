use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use anyhow::{bail, Result};
use regex::Regex;
use reqwest::blocking::Client;

use crate::common::{ext_from_url, normalize_ext, DownloadTask};
use crate::http::{self, download_all};

const SITE: &str = "https://backiee.com";
const REFERER: &str = "https://backiee.com/";

/// 站点常见分辨率，从高到低（用于在页面没有直接给出原图链接时探测）。
pub const COMMON_RES: &[(u32, u32)] = &[
    (7680, 4320),
    (5120, 2880),
    (3840, 2160),
    (3440, 1440),
    (2560, 1600),
    (2560, 1440),
    (2560, 1080),
    (1920, 1200),
    (1920, 1080),
];

/// 最多探测多少个候选 URL，防止网络差时无限试探。
const MAX_PROBES: usize = 40;

#[derive(Debug, Clone)]
pub struct BackieeOpts {
    pub query: Option<String>,
    pub category: Option<String>,
    pub url: Option<String>,
    pub cookie: Option<String>,
    pub limit: usize,
    pub pages: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackieeEntry {
    pub id: u64,
    pub slug: String,
    pub title: String,
    pub detail_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticCandidate {
    pub width: u32,
    pub height: u32,
    pub file_id: u64,
    pub ext: String,
}

fn listing_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:https?://(?:www\.)?backiee\.com)?/wallpaper/([a-z0-9]+(?:-[a-z0-9]+)*)/(\d+)").unwrap()
    })
}

fn static_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)/static/wallpapers/(\d{2,5})x(\d{2,5})/(\d+)\.(jpe?g|png|webp|avif)").unwrap()
    })
}

fn tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)<[^>]*>").unwrap())
}

fn resolution_text_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\bResolution\b[^0-9]{0,40}(\d{3,5})\s*[x×]\s*(\d{3,5})").unwrap())
}

fn jsonld_hw_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)"(?:width|w)"\s*:\s*(\d{3,5})\s*,\s*"(?:height|h)"\s*:\s*(\d{3,5})"#).unwrap())
}

fn og_width_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)og:image:width["'][^>]{0,80}?content=["'](\d{3,5})["']"#).unwrap())
}

fn og_height_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)og:image:height["'][^>]{0,80}?content=["'](\d{3,5})["']"#).unwrap())
}

/// 决定列表入口 URL：--url 优先，其次 --category，再其次 --query，默认最新壁纸页。
pub fn build_list_url(opts: &BackieeOpts) -> Result<String> {
    if let Some(u) = opts.url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !u.starts_with("http://") && !u.starts_with("https://") {
            bail!("--url 需要完整的 https:// 地址，例如 https://backiee.com/categories/city");
        }
        return Ok(u.to_string());
    }
    if let Some(c) = opts.category.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let slug = c.trim_matches('/').to_ascii_lowercase();
        if slug.is_empty() || !slug.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
            bail!("--category 只接受分类 slug，例如 city、nature、space、anime");
        }
        return Ok(format!("{SITE}/categories/{slug}"));
    }
    if let Some(q) = opts.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        // 空格由 form_urlencoded 编码为 '+'，与站点自身的搜索链接一致
        let encoded: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
        return Ok(format!("{SITE}/search/{encoded}"));
    }
    Ok(format!("{SITE}/search/new"))
}

/// 给列表 URL 拼上分页参数（第 1 页保持原样）。
pub fn page_url(base: &str, page: u64) -> String {
    if page <= 1 {
        base.to_string()
    } else if base.contains('?') {
        format!("{base}&page={page}")
    } else {
        format!("{base}?page={page}")
    }
}

/// 从列表页 HTML 中解析壁纸详情链接，按 ID 去重并保持出现顺序。
pub fn parse_listing(html: &str) -> Vec<BackieeEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for cap in listing_regex().captures_iter(html) {
        let slug = cap[1].to_ascii_lowercase();
        // /wallpaper/download/... 是下载接口而非壁纸详情页
        if slug == "download" {
            continue;
        }
        let id: u64 = match cap[2].parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        if !seen.insert(id) {
            continue;
        }
        let title = slug.replace('-', " ");
        out.push(BackieeEntry {
            id,
            detail_url: format!("{SITE}/wallpaper/{slug}/{id}"),
            slug,
            title,
        });
    }
    out
}

/// 从详情页 HTML 中找出所有 `/static/wallpapers/{W}x{H}/{fid}.{ext}` 引用。
pub fn extract_static_candidates(html: &str) -> Vec<StaticCandidate> {
    let mut out: Vec<StaticCandidate> = Vec::new();
    for cap in static_regex().captures_iter(html) {
        let width: u32 = cap[1].parse().unwrap_or(0);
        let height: u32 = cap[2].parse().unwrap_or(0);
        let file_id: u64 = cap[3].parse().unwrap_or(0);
        let ext = normalize_ext(&cap[4]);
        if width == 0 || height == 0 || file_id == 0 {
            continue;
        }
        if !out.iter().any(|c| c.file_id == file_id && c.width == width && c.height == height) {
            out.push(StaticCandidate { width, height, file_id, ext });
        }
    }
    out
}

fn clean_html_text(html: &str) -> String {
    let no_tags = tag_regex().replace_all(html, " ");
    no_tags
        .replace("&nbsp;", " ")
        .replace("&times;", "×")
        .replace("&#215;", "×")
        .replace("&#xD7;", "×")
}

/// 从详情页解析页面标注的原始分辨率，例如 “Resolution 3840 x 2160 (4K)”。
pub fn extract_page_resolution(html: &str) -> Option<(u32, u32)> {
    let text = clean_html_text(html);
    if let Some(cap) = resolution_text_regex().captures(&text) {
        if let (Ok(w), Ok(h)) = (cap[1].parse::<u32>(), cap[2].parse::<u32>()) {
            if w >= 320 && h >= 200 {
                return Some((w, h));
            }
        }
    }
    if let Some(cap) = jsonld_hw_regex().captures(html) {
        if let (Ok(w), Ok(h)) = (cap[1].parse::<u32>(), cap[2].parse::<u32>()) {
            if w >= 320 && h >= 200 {
                return Some((w, h));
            }
        }
    }
    let w = og_width_regex()
        .captures(html)
        .and_then(|c| c[1].parse::<u32>().ok());
    let h = og_height_regex()
        .captures(html)
        .and_then(|c| c[1].parse::<u32>().ok());
    if let (Some(w), Some(h)) = (w, h) {
        if w >= 320 && h >= 200 {
            return Some((w, h));
        }
    }
    None
}

fn static_url(width: u32, height: u32, file_id: u64, ext: &str) -> String {
    format!("{SITE}/static/wallpapers/{width}x{height}/{file_id}.{ext}")
}

/// 生成按优先级排序的候选直链：
/// 1. 页面标注分辨率（或从高到低的常见分辨率） × 候选文件 ID；
/// 2. 页面里直接出现过的静态图地址（按分辨率从高到低）。
pub fn candidate_urls(page_id: u64, html: &str) -> Vec<String> {
    let mut candidates = extract_static_candidates(html);
    candidates.sort_by(|a, b| (b.width * b.height).cmp(&(a.width * a.height)));

    // 文件 ID：优先用页面里出现过的（缩略图文件名通常就是原图文件 ID），
    // 其次尝试旧版页面的 ID 偏移（+100000 / +200000）。
    let mut fids: Vec<u64> = Vec::new();
    let mut ext_by_fid: Vec<(u64, String)> = Vec::new();
    for c in &candidates {
        if !ext_by_fid.iter().any(|(id, _)| *id == c.file_id) {
            ext_by_fid.push((c.file_id, c.ext.clone()));
        }
        if !fids.contains(&c.file_id) {
            fids.push(c.file_id);
        }
    }
    for id in [page_id, page_id + 100_000, page_id + 200_000] {
        if !fids.contains(&id) {
            fids.push(id);
        }
    }

    let mut res_list: Vec<(u32, u32)> = Vec::new();
    if let Some(r) = extract_page_resolution(html) {
        res_list.push(r);
    }
    for r in COMMON_RES {
        if !res_list.contains(r) {
            res_list.push(*r);
        }
    }

    let mut urls: Vec<String> = Vec::new();
    'outer: for (w, h) in res_list {
        for fid in &fids {
            let ext = ext_by_fid
                .iter()
                .find(|(id, _)| id == fid)
                .map(|(_, e)| e.as_str())
                .unwrap_or("jpg");
            let u = static_url(w, h, *fid, ext);
            if !urls.contains(&u) {
                urls.push(u);
            }
            if urls.len() >= MAX_PROBES {
                break 'outer;
            }
        }
    }
    // 最后才回退到页面里直接出现的地址（通常是 1000x563 预览图）。
    for c in &candidates {
        let u = static_url(c.width, c.height, c.file_id, &c.ext);
        if !urls.contains(&u) {
            urls.push(u);
        }
    }
    urls
}

/// 依次探测候选直链，返回第一个可用的 (url, ext)。探测函数可注入，方便测试。
pub fn resolve_with_probe<F: FnMut(&str) -> bool>(page_id: u64, html: &str, mut probe: F) -> Option<(String, String)> {
    for url in candidate_urls(page_id, html) {
        if probe(&url) {
            let ext = ext_from_url(&url);
            return Some((url, ext));
        }
    }
    None
}

fn resolution_from_url(url: &str) -> Option<String> {
    url.split("/static/wallpapers/")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// 只收集列表并解析原图直链（供 Web UI / 其他模块使用），不下载。
pub fn collect(client: &Client, opts: &BackieeOpts) -> Result<Vec<DownloadTask>> {
    if opts.limit == 0 && opts.pages == 0 {
        bail!("--limit 和 --pages 不能同时为 0（会无限抓取）");
    }
    let set = [&opts.query, &opts.category, &opts.url]
        .iter()
        .filter(|v| v.as_deref().map(str::trim).is_some_and(|s| !s.is_empty()))
        .count();
    if set > 1 {
        bail!("--query、--category、--url 只能同时指定一个");
    }

    let base = build_list_url(opts)?;
    println!("Backiee 列表入口：{base}");

    // 1) 抓取列表页，收集详情链接
    let mut entries: Vec<BackieeEntry> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut page: u64 = 1;
    loop {
        if opts.pages > 0 && page > opts.pages as u64 {
            break;
        }
        if opts.limit > 0 && entries.len() >= opts.limit {
            break;
        }
        let url = page_url(&base, page);
        let html = http::get_html(client, &url, Some(REFERER), opts.cookie.as_deref())?;
        let found = parse_listing(&html);
        if found.is_empty() {
            if page == 1 {
                eprintln!("提示：列表页没有解析到壁纸链接（页面结构可能变化，或返回的是验证页）。");
            }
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
            // 本页没有新条目：大概率已到最后一页
            break;
        }
        if opts.pages == 0 && opts.limit == 0 {
            break;
        }
        page += 1;
        thread::sleep(Duration::from_millis(450));
    }
    println!("Backiee：列表页收集到 {} 条详情链接，开始解析原图地址…", entries.len());

    // 2) 逐条抓详情页并解析/探测原图直链
    let mut tasks: Vec<DownloadTask> = Vec::new();
    let mut unresolved = 0usize;
    for (i, e) in entries.iter().enumerate() {
        let detail_html = match http::get_html(client, &e.detail_url, Some(REFERER), opts.cookie.as_deref()) {
            Ok(h) => h,
            Err(err) => {
                eprintln!("  ! 详情页获取失败（id={}）：{}", e.id, err);
                eprintln!("    将尝试按 ID 直接探测常见分辨率的原图地址…");
                String::new()
            }
        };
        let found = resolve_with_probe(e.id, &detail_html, |u| {
            http::probe_image(client, u, Some(&e.detail_url))
        });
        match found {
            Some((url, ext)) => {
                let resolution = resolution_from_url(&url);
                tasks.push(DownloadTask {
                    source: "backiee".into(),
                    id: e.id.to_string(),
                    title: Some(e.title.clone()),
                    image_url: url,
                    ext,
                    resolution,
                    referer: Some(REFERER.into()),
                    thumb_url: None,
                    page_url: Some(e.detail_url.clone()),
                });
            }
            None => {
                unresolved += 1;
                eprintln!("  ! 未能解析原图地址（第 {} 张，id={}）：{}", i + 1, e.id, e.detail_url);
            }
        }
        if i + 1 < entries.len() {
            thread::sleep(Duration::from_millis(250));
        }
    }
    if unresolved > 0 {
        println!("Backiee：{} 张解析失败，{} 张解析成功。", unresolved, tasks.len());
    } else {
        println!("Backiee：{} 张原图地址解析成功。", tasks.len());
    }

    // 3) 返回解析结果
    Ok(tasks)
}

pub fn run(
    client: &Client,
    opts: &BackieeOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> BackieeOpts {
        BackieeOpts {
            query: None,
            category: None,
            url: None,
            cookie: None,
            limit: 10,
            pages: 0,
        }
    }

    #[test]
    fn list_url_variants() {
        let mut o = opts();
        assert_eq!(build_list_url(&o).unwrap(), "https://backiee.com/search/new");
        o.query = Some("metropolitan area".into());
        assert_eq!(build_list_url(&o).unwrap(), "https://backiee.com/search/metropolitan+area");
        o.query = None;
        o.category = Some("city".into());
        assert_eq!(build_list_url(&o).unwrap(), "https://backiee.com/categories/city");
        o.category = None;
        o.url = Some("https://backiee.com/search/space".into());
        assert_eq!(build_list_url(&o).unwrap(), "https://backiee.com/search/space");
        o.url = Some("backiee.com/foo".into());
        assert!(build_list_url(&o).is_err());
    }

    #[test]
    fn pagination_url() {
        assert_eq!(page_url("https://backiee.com/search/space", 1), "https://backiee.com/search/space");
        assert_eq!(page_url("https://backiee.com/search/space", 3), "https://backiee.com/search/space?page=3");
        assert_eq!(page_url("https://backiee.com/search/space?sort=x", 2), "https://backiee.com/search/space?sort=x&page=2");
    }

    #[test]
    fn parses_listing_links() {
        let html = r#"
            <a href="/wallpaper/rio-de-janeiro/131013">Rio</a>
            <a href="https://backiee.com/wallpaper/binary-star-system-pair/363032">Binary</a>
            <a href="/wallpaper/rio-de-janeiro/131013?ref=list">dup</a>
            <a href="/categories/city">cat</a>
            <a href="/wallpaper/download/999">not a detail link</a>
            <img src="https://backiee.com/static/wallpapers/1000x563/363032.jpg">
        "#;
        let list = parse_listing(html);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, 131013);
        assert_eq!(list[0].slug, "rio-de-janeiro");
        assert_eq!(list[0].title, "rio de janeiro");
        assert_eq!(list[0].detail_url, "https://backiee.com/wallpaper/rio-de-janeiro/131013");
        assert_eq!(list[1].id, 363032);
        assert_eq!(list[1].detail_url, "https://backiee.com/wallpaper/binary-star-system-pair/363032");
    }

    #[test]
    fn extracts_resolution_and_candidates() {
        let html = r#"
            <html><head>
            <meta property="og:image" content="https://backiee.com/static/wallpapers/1000x563/231013.jpg">
            </head><body>
            <img src="https://backiee.com/static/wallpapers/1000x563/231013.jpg" alt="preview">
            <div class="meta"><span>Resolution</span><span>1920 x 1080 (HD)</span></div>
            <img src="https://backiee.com/static/wallpapers/560x315/231013.jpg">
            </body></html>
        "#;
        assert_eq!(extract_page_resolution(html), Some((1920, 1080)));
        let cands = extract_static_candidates(html);
        assert_eq!(cands.len(), 2);
        assert!(cands.iter().any(|c| c.width == 1000 && c.height == 563 && c.file_id == 231013));

        let urls = candidate_urls(131013, html);
        assert_eq!(urls[0], "https://backiee.com/static/wallpapers/1920x1080/231013.jpg");
        // 旧版 ID 偏移应出现在末尾的兜底地址里
        assert!(urls.iter().any(|u| u == "https://backiee.com/static/wallpapers/1920x1080/131013.jpg"));
        assert!(urls.iter().any(|u| u == "https://backiee.com/static/wallpapers/1000x563/231013.jpg"));
    }

    #[test]
    fn resolves_with_fake_probe() {
        let html = r#"
            <img src="https://backiee.com/static/wallpapers/1000x563/231013.jpg">
            Resolution: 1920 x 1080
        "#;
        let mut probed: Vec<String> = Vec::new();
        let hit = "https://backiee.com/static/wallpapers/1920x1080/231013.jpg";
        let res = resolve_with_probe(131013, html, |u| {
            probed.push(u.to_string());
            u == hit
        });
        let (url, ext) = res.unwrap();
        assert_eq!(url, hit);
        assert_eq!(ext, "jpg");
        assert_eq!(probed[0], hit);
        assert_eq!(probed.len(), 1);
    }

    #[test]
    fn resolves_when_no_static_candidates_in_html() {
        // 完全拿不到 HTML（被拦截）时，按 ID 和常见分辨率探测
        let mut probed: Vec<String> = Vec::new();
        let hit = "https://backiee.com/static/wallpapers/1920x1080/100500.jpg";
        let res = resolve_with_probe(500, "", |u| {
            probed.push(u.to_string());
            u == hit
        });
        assert!(res.is_some());
        assert_eq!(res.unwrap().0, hit);
        assert!(probed.contains(&"https://backiee.com/static/wallpapers/1920x1080/500.jpg".to_string()));
        assert!(probed.contains(&"https://backiee.com/static/wallpapers/1920x1080/100500.jpg".to_string()));
        assert!(probed.len() <= MAX_PROBES + 1);
    }

    #[test]
    fn jsonld_resolution_fallback() {
        let html = r#"<script type="application/ld+json">{"width": 5120, "height": 2880}</script>"#;
        assert_eq!(extract_page_resolution(html), Some((5120, 2880)));
    }
}