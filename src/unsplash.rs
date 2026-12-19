use std::collections::HashSet;
use std::path::Path;
use std::thread;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::Value;

use crate::common::DownloadTask;
use crate::http::download_all;

const API_BASE: &str = "https://api.unsplash.com";
const REFERER: &str = "https://unsplash.com/";

#[derive(Debug, Clone)]
pub struct UnsplashOpts {
    pub query: Option<String>,
    /// landscape / portrait / squarish，留空表示不限
    pub orientation: String,
    /// relevant / latest（仅搜索时生效）
    pub order_by: String,
    /// 传给 raw 链接的最大宽度；不传则使用 full（原始尺寸 JPG）
    pub width: Option<u32>,
    pub per_page: usize,
    pub pages: usize,
    pub limit: usize,
    pub api_key: String,
}

#[derive(Debug, Deserialize)]
struct UnsplashSearchResponse {
    #[serde(default)]
    results: Vec<UnsplashPhoto>,
    #[serde(default)]
    total_pages: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct UnsplashPhoto {
    id: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    alt_description: Option<String>,
    #[serde(default)]
    urls: UnsplashUrls,
    #[serde(default)]
    links: UnsplashLinks,
}

#[derive(Debug, Default, Deserialize)]
struct UnsplashUrls {
    #[serde(default)]
    raw: String,
    #[serde(default)]
    full: String,
    #[serde(default)]
    regular: Option<String>,
    #[serde(default)]
    small: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct UnsplashLinks {
    #[serde(default)]
    html: Option<String>,
}

fn photo_to_task(p: UnsplashPhoto, max_width: Option<u32>) -> Option<DownloadTask> {
    let image_url = match (max_width, p.urls.raw.as_str()) {
        (Some(w), raw) if !raw.is_empty() => {
            let sep = if raw.contains('?') { '&' } else { '?' };
            format!("{raw}{sep}w={w}&q=90&fm=jpg&fit=max")
        }
        (_, raw) if !raw.is_empty() && p.urls.full.is_empty() => raw.to_string(),
        _ if !p.urls.full.is_empty() => p.urls.full.clone(),
        _ => return None,
    };
    let title = p
        .alt_description
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| p.description.clone().filter(|s| !s.trim().is_empty()));
    let resolution = if p.width > 0 && p.height > 0 {
        Some(format!("{}x{}", p.width, p.height))
    } else {
        None
    };
    Some(DownloadTask {
        source: "unsplash".into(),
        id: p.id,
        title,
        image_url,
        ext: "jpg".into(),
        resolution,
        referer: Some(REFERER.into()),
        // 卡片缩略图用 1080px 的 regular，避免在高分屏上发糊（下载的仍是 full 原图）
        thumb_url: p.urls.regular.or(p.urls.small),
        page_url: p.links.html,
    })
}

/// 解析搜索结果（`/search/photos`），返回 (任务列表, 总页数)。
pub fn parse_search_response(body: &str, max_width: Option<u32>) -> Result<(Vec<DownloadTask>, Option<u64>)> {
    let parsed: UnsplashSearchResponse = serde_json::from_str(body).with_context(|| {
        format!("Unsplash 返回了无法解析的内容：{}", body.chars().take(200).collect::<String>())
    })?;
    let tasks = parsed
        .results
        .into_iter()
        .filter_map(|p| photo_to_task(p, max_width))
        .collect();
    Ok((tasks, parsed.total_pages))
}

/// 解析 `/photos` 列表（JSON 数组）。
pub fn parse_photos_response(body: &str, max_width: Option<u32>) -> Result<Vec<DownloadTask>> {
    let photos: Vec<UnsplashPhoto> = serde_json::from_str(body).with_context(|| {
        format!("Unsplash 返回了无法解析的内容：{}", body.chars().take(200).collect::<String>())
    })?;
    Ok(photos
        .into_iter()
        .filter_map(|p| photo_to_task(p, max_width))
        .collect())
}

fn api_error(status: StatusCode, body: &str) -> anyhow::Error {
    let snippet: String = body.chars().take(240).collect();
    match status.as_u16() {
        401 => anyhow::anyhow!(
            "Unsplash Access Key 无效（HTTP 401）。请到 https://unsplash.com/developers 创建应用获取 Access Key，再通过 --api-key 或环境变量 UNSPLASH_ACCESS_KEY 提供。{snippet}"
        ),
        403 => anyhow::anyhow!(
            "Unsplash 拒绝请求（HTTP 403，可能是免费 Demo 额度 50 次/小时已用完或触发限流）。稍后重试或申请 Production 权限。{snippet}"
        ),
        404 => anyhow::anyhow!("Unsplash 接口不存在（HTTP 404）：{snippet}"),
        _ => anyhow::anyhow!("Unsplash API 返回 HTTP {}：{snippet}", status.as_u16()),
    }
}

fn fetch_page(client: &Client, opts: &UnsplashOpts, page: u64) -> Result<(String, bool)> {
    let query = opts.query.as_deref().map(str::trim).unwrap_or("");
    let is_search = !query.is_empty();
    let per_page = opts.per_page.clamp(1, 30);

    let mut url = if is_search {
        format!("{API_BASE}/search/photos")
    } else {
        format!("{API_BASE}/photos")
    };
    let mut pairs: Vec<(String, String)> = vec![
        ("per_page".into(), per_page.to_string()),
        ("page".into(), page.to_string()),
    ];
    if is_search {
        pairs.push(("query".into(), query.to_string()));
        let ob = opts.order_by.trim().to_ascii_lowercase();
        if ob == "latest" || ob == "relevant" {
            pairs.push(("order_by".into(), ob));
        }
        let ori = opts.orientation.trim().to_ascii_lowercase();
        if matches!(ori.as_str(), "landscape" | "portrait" | "squarish") {
            pairs.push(("orientation".into(), ori));
        }
    } else {
        // 非搜索模式只能按最新排序
        // 清掉没有用的参数
        url = format!("{API_BASE}/photos");
    }

    let resp = client
        .get(&url)
        .query(&pairs)
        .header("Authorization", format!("Client-ID {}", opts.api_key.trim()))
        .header("Accept", "application/json")
        .header("User-Agent", crate::http::DEFAULT_UA)
        .send()
        .context("请求 Unsplash API 失败（检查网络/代理是否能访问 api.unsplash.com）")?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    Ok((body, is_search))
}

/// 只收集列表（供 Web UI / 其他模块使用），不下载。
pub fn collect(client: &Client, opts: &UnsplashOpts) -> Result<Vec<DownloadTask>> {
    if opts.api_key.trim().is_empty() {
        bail!(
            "Unsplash 官方 API 需要免费的 Access Key。\n\
             · 打开 https://unsplash.com/developers 登录并新建应用（Demo 即可）\n\
             · 复制 Access Key\n\
             · 通过 --api-key <KEY> 或环境变量 UNSPLASH_ACCESS_KEY 提供（Web UI 在「设置」里填写）"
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
        let (body, is_search) = fetch_page(client, opts, page)?;
        let (items, total_pages) = if is_search {
            parse_search_response(&body, opts.width)?
        } else {
            (parse_photos_response(&body, opts.width)?, None)
        };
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
        if tasks.len() == before {
            break;
        }
        if let Some(tp) = total_pages {
            if page >= tp.max(1) {
                break;
            }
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
    opts: &UnsplashOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("Unsplash：收集到 {} 条结果。", tasks.len());
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

/// 辅助：从任意 JSON 错误体里取 message（保留给调试/扩展）。
#[allow(dead_code)]
pub fn json_error_message(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    v.get("errors")
        .and_then(|e| e.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.as_str())
        .map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_results() {
        let body = r#"{
          "total": 2, "total_pages": 5,
          "results": [
            {
              "id": "abc123",
              "width": 6000, "height": 4000,
              "description": "Mountain lake",
              "alt_description": "a lake with mountains",
              "urls": {
                "raw": "https://images.unsplash.com/photo-1?ixid=xx",
                "full": "https://images.unsplash.com/photo-1?fm=jpg&q=85",
                "regular": "https://images.unsplash.com/photo-1?w=1080",
                "small": "https://images.unsplash.com/photo-1?w=400"
              },
              "links": {"html": "https://unsplash.com/photos/abc123"}
            }
          ]
        }"#;
        let (tasks, tp) = parse_search_response(body, None).unwrap();
        assert_eq!(tp, Some(5));
        assert_eq!(tasks.len(), 1);
        let t = &tasks[0];
        assert_eq!(t.source, "unsplash");
        assert_eq!(t.id, "abc123");
        assert_eq!(t.title.as_deref(), Some("a lake with mountains"));
        assert_eq!(t.resolution.as_deref(), Some("6000x4000"));
        assert_eq!(t.image_url, "https://images.unsplash.com/photo-1?fm=jpg&q=85");
        assert_eq!(t.thumb_url.as_deref(), Some("https://images.unsplash.com/photo-1?w=1080"));

        let (tasks2, _) = parse_search_response(body, Some(3840)).unwrap();
        assert_eq!(
            tasks2[0].image_url,
            "https://images.unsplash.com/photo-1?ixid=xx&w=3840&q=90&fm=jpg&fit=max"
        );
    }

    #[test]
    fn parses_photos_array() {
        let body = r#"[{"id":"p1","width":1920,"height":1080,"urls":{"raw":"https://x/raw","full":"https://x/full.jpg"}}]"#;
        let tasks = parse_photos_response(body, None).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].image_url, "https://x/full.jpg");
        assert!(tasks[0].title.is_none());
    }
}