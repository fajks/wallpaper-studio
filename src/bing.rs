//! 必应每日一图（Bing Wallpaper）。
//!
//! 特点：**不需要 API Key、中国大陆可直连**，每天一张 4K 级风景摄影，适合当“每日换壁纸”。
//! 接口（2026-12 实测）：`https://cn.bing.com/HPImageArchive.aspx?format=js&idx=0&n=8&mkt=zh-CN`
//! 返回 `images[].urlbase = /th?id=OHR.XXX`：
//! - 原图：`https://cn.bing.com{urlbase}_UHD.jpg`（实测 3.6MB，3840×2160 级别）
//! - 缩略：`https://cn.bing.com{urlbase}_400x240.jpg`（实测 21KB）

use anyhow::{Context, Result};
use reqwest::blocking::Client;
use serde::Deserialize;

use crate::common::DownloadTask;
use std::path::Path;
use crate::http;

const HOST: &str = "https://cn.bing.com";

#[derive(Debug, Clone)]
pub struct BingOpts {
    /// 市场，默认 zh-CN（返回中文标题与国内热门图）
    pub mkt: String,
    /// 往回翻几批（每批 8 天）
    pub pages: usize,
    pub limit: usize,
    /// 是否下载 UHD 原图（false 则用 1920x1080）
    pub uhd: bool,
}

impl Default for BingOpts {
    fn default() -> Self {
        Self { mkt: "zh-CN".into(), pages: 0, limit: 16, uhd: true }
    }
}

#[derive(Debug, Deserialize)]
struct Archive {
    #[serde(default)]
    images: Vec<ArchiveImage>,
}

#[derive(Debug, Deserialize)]
struct ArchiveImage {
    #[serde(default)]
    url: String,
    #[serde(default)]
    urlbase: String,
    #[serde(default)]
    copyright: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    startdate: String,
}

/// 从 `urlbase`（形如 `/th?id=OHR.PortoVenere_ZH-CN2256584154`）里取出稳定的图片 ID。
pub fn base_id(urlbase: &str) -> Option<String> {
    let q = urlbase.split("id=").nth(1)?;
    let id = q.split('&').next()?.trim();
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

/// 解析一批接口 JSON（单独抽出来，便于离线单元测试）。
pub fn parse_archive(json: &str, uhd: bool, out: &mut Vec<DownloadTask>) {
    let Ok(parsed) = serde_json::from_str::<Archive>(json) else {
        return;
    };
    for img in parsed.images {
        let Some(id) = base_id(&img.urlbase) else { continue };
        let title = {
            let t = img.title.trim();
            if t.is_empty() {
                img.copyright.split('(').next().unwrap_or("").trim().to_string()
            } else {
                t.to_string()
            }
        };
        // 没有 urlbase 时退回 1920x1080 的 url
        let (image_url, w, h) = if !img.urlbase.is_empty() {
            if uhd {
                (format!("{HOST}{}_UHD.jpg", img.urlbase), 3840, 2160)
            } else {
                (format!("{HOST}{}_1920x1080.jpg", img.urlbase), 1920, 1080)
            }
        } else if img.url.starts_with('/') {
            (format!("{HOST}{}", img.url), 1920, 1080)
        } else {
            continue;
        };
        let thumb = if img.urlbase.is_empty() {
            None
        } else {
            Some(format!("{HOST}{}_400x240.jpg", img.urlbase))
        };
        out.push(DownloadTask {
            source: "bing".into(),
            id,
            title: Some(if img.startdate.is_empty() {
                title
            } else {
                format!("{} {}", img.startdate, title).trim().to_string()
            }),
            image_url,
            ext: "jpg".into(),
            resolution: Some(format!("{w}x{h}")),
            referer: Some(format!("{HOST}/")),
            thumb_url: thumb,
            page_url: Some(format!("{HOST}/?mkt={}", "zh-CN")),
        });
    }
}

pub fn collect(client: &Client, opts: &BingOpts) -> Result<Vec<DownloadTask>> {
    let limit = opts.limit.clamp(1, 200);
    let batches = opts.pages.max(1).min(8);
    let mut out: Vec<DownloadTask> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for b in 0..batches {
        if out.len() >= limit {
            break;
        }
        let idx = b * 8;
        let url = format!(
            "{HOST}/HPImageArchive.aspx?format=js&idx={idx}&n=8&mkt={}",
            if opts.mkt.trim().is_empty() { "zh-CN" } else { opts.mkt.trim() }
        );
        let body = http::get_html(client, &url, Some(&format!("{HOST}/")), None)
            .with_context(|| format!("必应每日接口请求失败（{url}）"))?;
        let before = out.len();
        let mut batch = Vec::new();
        parse_archive(&body, opts.uhd, &mut batch);
        for t in batch {
            if seen.insert(t.id.clone()) {
                out.push(t);
            }
        }
        if out.len() == before {
            break; // 没有新图了（已经翻到历史尽头）
        }
        if b + 1 < batches {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
    out.truncate(limit);
    Ok(out)
}

/// 命令行入口：收集必应每日一图并下载
pub fn run(
    client: &Client,
    opts: &BingOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("必应每日一图：收集到 {} 张（{}）", tasks.len(), if opts.uhd { "UHD 原图" } else { "1920x1080" });
    http::download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"images":[
        {"startdate":"20261217","url":"/th?id=OHR.PortoVenere_ZH-CN2256584154_1920x1080.jpg&rf=x.jpg&pid=hp",
         "urlbase":"/th?id=OHR.PortoVenere_ZH-CN2256584154","copyright":"韦内雷港 (© Sean Pavone/Getty Images)","title":"灵感闪耀的光芒"},
        {"startdate":"20261216","url":"/th?id=OHR.Foo_ZH-CN1_1920x1080.jpg","urlbase":"/th?id=OHR.Foo_ZH-CN1","copyright":"某地","title":""}
    ]}"#;

    #[test]
    fn parses_archive_and_builds_uhd_url() {
        let mut out = Vec::new();
        parse_archive(SAMPLE, true, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].source, "bing");
        assert_eq!(out[0].id, "OHR.PortoVenere_ZH-CN2256584154");
        assert_eq!(
            out[0].image_url,
            "https://cn.bing.com/th?id=OHR.PortoVenere_ZH-CN2256584154_UHD.jpg"
        );
        assert_eq!(
            out[0].thumb_url.as_deref(),
            Some("https://cn.bing.com/th?id=OHR.PortoVenere_ZH-CN2256584154_400x240.jpg")
        );
        assert!(out[0].title.as_deref().unwrap().contains("灵感"));
        assert_eq!(out[0].resolution.as_deref(), Some("3840x2160"));
        // 空标题时退回版权信息
        assert!(out[1].title.as_deref().unwrap().contains("某地"));
    }

    #[test]
    fn standard_resolution_when_not_uhd() {
        let mut out = Vec::new();
        parse_archive(SAMPLE, false, &mut out);
        assert!(out[0].image_url.ends_with("_1920x1080.jpg"));
        assert_eq!(out[0].resolution.as_deref(), Some("1920x1080"));
    }

    #[test]
    fn base_id_handles_garbage() {
        assert!(base_id("").is_none());
        assert!(base_id("/th?id=").is_none());
        assert_eq!(base_id("/th?id=ABC&x=1").as_deref(), Some("ABC"));
    }
}