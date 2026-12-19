//! Lorem Picsum：免 Key、国内可直连的图库，图片来自 Unsplash 精选（作者与原图都标注了来源）。
//!
//! 用官方 JSON 接口，结构稳定、不解析 HTML：
//! `https://picsum.photos/v2/list?page=1&limit=30`
//! ```json
//! [{"id":"0","author":"Alejandro Escamilla","width":5000,"height":3333,
//!   "url":"https://unsplash.com/photos/...","download_url":"https://picsum.photos/id/0/5000/3333"}]
//! ```
//! `download_url` 会 302 跳到 CDN，下载器默认跟随跳转，实测可拿到原图。
//! 该接口不支持关键词，只能按页翻（页面顺序固定），所以界面上这个来源标为「直接浏览」。

use anyhow::{Context, Result};
use reqwest::blocking::Client;
use serde::Deserialize;

use crate::common::DownloadTask;
use crate::http;

const API: &str = "https://picsum.photos/v2/list";

#[derive(Debug, Deserialize)]
struct Item {
    id: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    download_url: String,
}

pub fn collect(client: &Client, limit: usize, pages: usize) -> Result<Vec<DownloadTask>> {
    let limit = limit.clamp(1, 200);
    let pages = pages.clamp(1, 20);
    let mut out: Vec<DownloadTask> = Vec::new();
    for page in 1..=pages {
        if out.len() >= limit {
            break;
        }
        let per_page = limit.min(100);
        let url = format!("{API}?page={page}&limit={per_page}");
        let text = http::get_html(client, &url, Some("https://picsum.photos/"), None)
            .with_context(|| format!("请求 Picsum 列表失败（第 {page} 页）"))?;
        let items: Vec<Item> = serde_json::from_str(&text).context("Picsum 返回的 JSON 解析失败")?;
        for it in items {
            if it.download_url.is_empty() {
                continue;
            }
            let ext = it
                .download_url
                .rsplit('.')
                .next()
                .filter(|e| e.len() <= 4)
                .unwrap_or("jpg")
                .to_ascii_lowercase();
            out.push(DownloadTask {
                source: "picsum".into(),
                id: it.id.clone(),
                title: if it.author.trim().is_empty() {
                    None
                } else {
                    Some(format!("photo by {}", it.author.trim()))
                },
                image_url: it.download_url.clone(),
                ext,
                resolution: if it.width > 0 && it.height > 0 {
                    Some(format!("{}x{}", it.width, it.height))
                } else {
                    None
                },
                referer: Some("https://picsum.photos/".into()),
                thumb_url: Some(format!("https://picsum.photos/id/{}/600/400", it.id)),
                page_url: Some(format!("https://picsum.photos/id/{}/info", it.id)),
            });
            if out.len() >= limit {
                break;
            }
        }
    }
    if out.is_empty() {
        anyhow::bail!("Picsum 没有返回图片");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_api_json() {
        let json = r#"[{"id":"10","author":"Paul Jarvis","width":2500,"height":1667,
            "url":"https://unsplash.com/photos/6J--NXulQCs","download_url":"https://picsum.photos/id/10/2500/1667"}]"#;
        let items: Vec<Item> = serde_json::from_str(json).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "10");
        assert_eq!(items[0].download_url, "https://picsum.photos/id/10/2500/1667");
    }
}