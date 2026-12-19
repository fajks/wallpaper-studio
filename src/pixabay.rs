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

const API_URL: &str = "https://pixabay.com/api/";
const REFERER: &str = "https://pixabay.com/";
const PER_PAGE: usize = 100;

#[derive(Debug, Clone)]
pub struct PixabayOpts {
    pub query: Option<String>,
    /// horizontal / vertical，留空表示不限
    pub orientation: String,
    /// photo / illustration / vector
    pub image_type: String,
    pub min_width: Option<u32>,
    pub min_height: Option<u32>,
    /// popular / latest
    pub order: String,
    pub pages: usize,
    pub limit: usize,
    pub api_key: String,
}

#[derive(Debug, Deserialize)]
struct PixabayResponse {
    #[serde(default)]
    hits: Vec<PixabayHit>,
}

#[derive(Debug, Deserialize)]
struct PixabayHit {
    id: u64,
    #[serde(default)]
    page_url: Option<String>,
    #[serde(default)]
    tags: Option<String>,
    #[serde(default)]
    preview_url: Option<String>,
    #[serde(default)]
    webformat_url: Option<String>,
    #[serde(default)]
    large_image_url: Option<String>,
    #[serde(default)]
    full_hd_url: Option<String>,
    #[serde(default)]
    image_url: Option<String>,
    #[serde(default)]
    image_width: u32,
    #[serde(default)]
    image_height: u32,
}

impl PixabayHit {
    fn full_url(&self) -> Option<String> {
        let pick = |o: &Option<String>| {
            o.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        };
        pick(&self.image_url)
            .or_else(|| pick(&self.full_hd_url))
            .or_else(|| pick(&self.large_image_url))
            .or_else(|| pick(&self.webformat_url))
    }
}

/// 解析 Pixabay 搜索响应。
pub fn parse_response(body: &str) -> Result<Vec<DownloadTask>> {
    let value: Value = serde_json::from_str(body).with_context(|| {
        format!("Pixabay 返回了无法解析的内容：{}", body.chars().take(200).collect::<String>())
    })?;
    if !value.is_object() {
        bail!("Pixabay API 返回了非对象响应：{}", body.chars().take(200).collect::<String>());
    }
    if value.get("hits").is_none() {
        let msg = value
            .get("message")
            .and_then(|m| m.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| body.chars().take(200).collect::<String>());
        bail!(
            "Pixabay API 返回错误：{msg}（常见原因：API key 无效/缺失，或 key 对应的账号未开启 API 访问）"
        );
    }
    let parsed: PixabayResponse = serde_json::from_value(value).context("解析 Pixabay hits 失败")?;
    let mut tasks = Vec::new();
    for h in parsed.hits {
        let Some(image_url) = h.full_url() else { continue };
        let ext = ext_from_url(&image_url);
        let title = h
            .tags
            .as_deref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let resolution = if h.image_width > 0 && h.image_height > 0 {
            Some(format!("{}x{}", h.image_width, h.image_height))
        } else {
            None
        };
        // 卡片缩略图优先 1280px 的 largeImageURL，其次 640px 的 webformatURL，最后才退回 150px 的 previewURL
        let thumb_url = h
            .large_image_url
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| h.webformat_url.clone().filter(|s| !s.trim().is_empty()))
            .or_else(|| h.preview_url.clone().filter(|s| !s.trim().is_empty()));
        tasks.push(DownloadTask {
            source: "pixabay".into(),
            id: h.id.to_string(),
            title,
            image_url,
            ext,
            resolution,
            referer: Some(REFERER.into()),
            thumb_url,
            page_url: h.page_url,
        });
    }
    Ok(tasks)
}

/// Pixabay 的 JSON 字段名是 camelCase，serde 用 rename_all 处理。
fn fetch_page(client: &Client, opts: &PixabayOpts, page: u64) -> Result<String> {
    let per_page = PER_PAGE;
    let mut pairs: Vec<(String, String)> = vec![
        ("key".into(), opts.api_key.trim().to_string()),
        ("image_type".into(), opts.image_type.trim().to_ascii_lowercase()),
        ("page".into(), page.to_string()),
        ("per_page".into(), per_page.to_string()),
    ];
    if let Some(q) = opts.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        pairs.push(("q".into(), q.to_string()));
    }
    let ori = opts.orientation.trim().to_ascii_lowercase();
    if matches!(ori.as_str(), "horizontal" | "vertical") {
        pairs.push(("orientation".into(), ori));
    }
    if let Some(w) = opts.min_width {
        pairs.push(("min_width".into(), w.to_string()));
    }
    if let Some(h) = opts.min_height {
        pairs.push(("min_height".into(), h.to_string()));
    }
    let order = opts.order.trim().to_ascii_lowercase();
    if matches!(order.as_str(), "popular" | "latest") {
        pairs.push(("order".into(), order));
    }

    let resp = client
        .get(API_URL)
        .query(&pairs)
        .header("Accept", "application/json")
        .header("User-Agent", crate::http::DEFAULT_UA)
        .send()
        .context("请求 Pixabay API 失败（检查网络/代理是否能访问 pixabay.com）")?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        bail!(
            "Pixabay API 返回 HTTP {}：{}",
            status.as_u16(),
            body.chars().take(240).collect::<String>()
        );
    }
    Ok(body)
}

/// 只收集列表（供 Web UI / 其他模块使用），不下载。
pub fn collect(client: &Client, opts: &PixabayOpts) -> Result<Vec<DownloadTask>> {
    if opts.api_key.trim().is_empty() {
        bail!(
            "Pixabay 官方 API 需要免费的 API Key。\n\
             · 注册/登录 https://pixabay.com/ ，在 https://pixabay.com/api/docs/ 查看并复制你的 API key\n\
             · 通过 --api-key <KEY> 或环境变量 PIXABAY_API_KEY 提供（Web UI 在「设置」里填写）"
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
        let body = fetch_page(client, opts, page)?;
        // JSON 字段是 camelCase，反序列化前转换成 snake_case 以便结构体读取
        let camel: Value = serde_json::from_str(&body).with_context(|| {
            format!("Pixabay 返回了无法解析的内容：{}", body.chars().take(200).collect::<String>())
        })?;
        let snake = camel_to_snake(&camel);
        let hits_len = snake.get("hits").and_then(|h| h.as_array()).map(|a| a.len()).unwrap_or(0);
        let items = parse_response(&snake.to_string())?;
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
        if tasks.len() == before || hits_len < PER_PAGE {
            break;
        }
        if opts.pages == 0 && opts.limit == 0 {
            break;
        }
        page += 1;
        thread::sleep(Duration::from_millis(1100));
    }
    Ok(tasks)
}

/// 把 JSON 对象所有 key 从 camelCase 转成 snake_case（递归）。
/// 正确处理连续大写缩写，例如 imageURL → image_url、fullHDURL → full_hd_url。
fn camel_to_snake(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, val) in map {
                let chars: Vec<char> = k.chars().collect();
                let mut snake = String::new();
                for (i, &ch) in chars.iter().enumerate() {
                    if ch.is_ascii_uppercase() {
                        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
                        let next = chars.get(i + 1).copied();
                        let prev_is_alnum = matches!(prev, Some(p) if p.is_ascii_lowercase() || p.is_ascii_digit());
                        let acronym_boundary = matches!(prev, Some(p) if p.is_ascii_uppercase())
                            && matches!(next, Some(n) if n.is_ascii_lowercase());
                        if (prev_is_alnum || acronym_boundary) && !snake.ends_with('_') {
                            snake.push('_');
                        }
                        snake.push(ch.to_ascii_lowercase());
                    } else {
                        snake.push(ch);
                    }
                }
                out.insert(snake, camel_to_snake(val));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(camel_to_snake).collect()),
        other => other.clone(),
    }
}

pub fn run(
    client: &Client,
    opts: &PixabayOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("Pixabay：收集到 {} 条结果。", tasks.len());
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hits_with_camel_fields() {
        let camel = r#"{
          "total": 1000, "totalHits": 500,
          "hits": [
            {
              "id": 195893,
              "pageURL": "https://pixabay.com/photos/blossom-195893/",
              "tags": "blossom, bloom, flower",
              "previewURL": "https://cdn.pixabay.com/photo/2017/preview.jpg",
              "webformatURL": "https://pixabay.com/get/webformat.jpg",
              "largeImageURL": "https://pixabay.com/get/large.jpg",
              "fullHDURL": "https://pixabay.com/get/fullhd.jpg",
              "imageURL": "https://pixabay.com/get/original.jpg",
              "imageWidth": 6000, "imageHeight": 4000
            },
            {
              "id": 2, "tags": "nature",
              "largeImageURL": "https://pixabay.com/get/large2.jpg",
              "imageWidth": 1920, "imageHeight": 1080
            }
          ]
        }"#;
        let v: Value = serde_json::from_str(camel).unwrap();
        let snake = camel_to_snake(&v);
        let tasks = parse_response(&snake.to_string()).unwrap();
        assert_eq!(tasks.len(), 2);
        let t = &tasks[0];
        assert_eq!(t.source, "pixabay");
        assert_eq!(t.id, "195893");
        assert_eq!(t.title.as_deref(), Some("blossom, bloom, flower"));
        assert_eq!(t.image_url, "https://pixabay.com/get/original.jpg");
        assert_eq!(t.resolution.as_deref(), Some("6000x4000"));
        assert_eq!(t.page_url.as_deref(), Some("https://pixabay.com/photos/blossom-195893/"));
        assert_eq!(tasks[1].image_url, "https://pixabay.com/get/large2.jpg");
        assert_eq!(t.thumb_url.as_deref(), Some("https://pixabay.com/get/large.jpg"));
    }

    #[test]
    fn reports_api_error_object() {
        let err = parse_response(r#"{"message":"Invalid API key"}"#).unwrap_err();
        assert!(err.to_string().contains("Invalid API key"));
    }
}