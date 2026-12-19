use std::collections::HashSet;
use std::path::Path;
use std::thread;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use reqwest::StatusCode;
use serde::Deserialize;

use crate::common::{ext_from_url, normalize_ext, DownloadTask};
use crate::http::download_all;

const API_BASE: &str = "https://api.alphacoders.com/4.0";
/// 官方文档说明：不带 API key 时只有这个“完全一致”的 URL 可用。
const PUBLIC_URL: &str = "https://api.alphacoders.com/4.0/contents?content_type=wallpaper&sort=highest_rated";
const REFERER: &str = "https://wall.alphacoders.com/";
/// 个人 key 的翻页上限为 200 页，每页 30 条。
const MAX_PAGE: u64 = 200;
const PER_PAGE: usize = 30;

#[derive(Debug, Clone)]
pub struct AbyssOpts {
    pub query: Option<String>,
    pub tag_id: Option<u64>,
    pub sort: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub operator: String,
    pub api_key: Option<String>,
    pub limit: usize,
    pub pages: usize,
}

#[derive(Debug, Deserialize)]
struct AbyssResponse {
    #[serde(default)]
    contents: Vec<AbyssContent>,
    #[serde(default)]
    success: bool,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AbyssContent {
    #[serde(default)]
    content_id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    src: String,
    #[serde(default)]
    file_type: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    url_page: Option<String>,
    #[serde(default)]
    thumb: Option<String>,
    #[serde(default)]
    thumb_800: Option<String>,
    #[serde(default)]
    thumb_1920: Option<String>,
}

fn resolve_api_key(cli_key: Option<&str>) -> String {
    if let Some(k) = cli_key.map(str::trim).filter(|s| !s.is_empty()) {
        return k.to_string();
    }
    for var in ["ALPHACODERS_KEY", "ALPHA_CODERS_KEY"] {
        if let Ok(v) = std::env::var(var) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return v;
            }
        }
    }
    String::new()
}

fn friendly_error(code: &str) -> String {
    match code {
        "invalid_auth" | "invalid_api_key" => {
            "API key 无效。请到 https://alphacoders.com/users/login 登录后在 API 页面创建个人免费 key（个人额度：30 次/分钟、500 次/天、200 页）。".to_string()
        }
        "rate_limit" => {
            "触发 Alpha Coders 速率限制（个人 key：30 次/分钟、500 次/天）。请稍后重试或减少抓取页数。".to_string()
        }
        "invalid_page" => "页码超出范围（个人 key 最多 200 页）。".to_string(),
        other => format!("Alpha Coders API 返回错误：{other}"),
    }
}

/// 解析一页响应；返回 (任务列表, 是否还有下一页的“满页”信号)。
pub fn parse_response(body: &str) -> Result<(Vec<DownloadTask>, bool)> {
    let parsed: AbyssResponse = serde_json::from_str(body).with_context(|| {
        let head: String = body.chars().take(200).collect();
        format!("Alpha Coders API 返回了无法解析的内容：{head}")
    })?;
    if !parsed.success {
        let code = parsed.error.unwrap_or_else(|| "unknown_error".to_string());
        bail!("{}", friendly_error(&code));
    }
    let full_page = parsed.contents.len() >= PER_PAGE;
    let mut tasks = Vec::new();
    for c in parsed.contents {
        if c.content_id == 0 || c.src.trim().is_empty() {
            continue;
        }
        let ext = if c.file_type.trim().is_empty() {
            ext_from_url(&c.src)
        } else {
            normalize_ext(&c.file_type)
        };
        let resolution = if c.width > 0 && c.height > 0 {
            Some(format!("{}x{}", c.width, c.height))
        } else {
            None
        };
        let thumb_url = c.thumb_800.clone().or_else(|| c.thumb_1920.clone()).or_else(|| c.thumb.clone());
        tasks.push(DownloadTask {
            source: "alphacoders".into(),
            id: c.content_id.to_string(),
            title: if c.name.trim().is_empty() {
                c.url_page.clone()
            } else {
                Some(c.name.trim().to_string())
            },
            image_url: c.src,
            ext,
            resolution,
            referer: Some(REFERER.into()),
            thumb_url,
            page_url: c.url_page,
        });
    }
    Ok((tasks, full_page))
}

/// 构造带 key 的 API 请求：(URL, 查询参数)。
pub fn build_request(opts: &AbyssOpts, api_key: &str, page: u64) -> Result<(String, Vec<(String, String)>)> {
    let query = opts.query.as_deref().map(str::trim).unwrap_or("");
    if !query.is_empty() && opts.tag_id.is_some() {
        bail!("--query 和 --tag-id 不能同时使用");
    }
    if query.chars().count() > 128 {
        bail!("--query 过长（Alpha Coders 限制最多 128 个字符）");
    }

    let sort = opts.sort.trim().to_ascii_lowercase();
    match sort.as_str() {
        "newest" | "highest_rated" => {}
        other => bail!("未知 sort `{other}`，可选：highest_rated、newest"),
    }
    match (opts.width, opts.height) {
        (Some(_), None) | (None, Some(_)) => bail!("--width 和 --height 需要同时提供"),
        _ => {}
    }
    let operator = opts.operator.trim().to_ascii_lowercase();
    match operator.as_str() {
        "max" | "equal" | "min" => {}
        other => bail!("未知 operator `{other}`，可选：min（不小于）、equal（等于）、max（不大于）"),
    }

    let (path, mut pairs): (String, Vec<(String, String)>) = if let Some(tag_id) = opts.tag_id {
        (format!("/tags/{tag_id}"), vec![])
    } else if !query.is_empty() {
        ("/search".to_string(), vec![("term".into(), query.to_string())])
    } else {
        ("/contents".to_string(), vec![])
    };

    let mut all = vec![
        ("auth".to_string(), api_key.to_string()),
        ("content_type".to_string(), "wallpaper".to_string()),
        ("sort".to_string(), sort),
    ];
    if let (Some(w), Some(h)) = (opts.width, opts.height) {
        all.push(("width".into(), w.to_string()));
        all.push(("height".into(), h.to_string()));
        all.push(("operator".into(), operator));
    }
    all.push(("page".into(), page.to_string()));
    // term 放在 page 前面，便于阅读日志；顺序不影响 API。
    for p in pairs.drain(..) {
        all.insert(3, p);
    }
    Ok((format!("{API_BASE}{path}"), all))
}

fn fetch_body(client: &Client, url: &str, pairs: Option<&[(String, String)]>) -> Result<String> {
    let mut last_msg = String::new();
    for attempt in 1..=3u32 {
        let mut req = client
            .get(url)
            .header("User-Agent", crate::http::DEFAULT_UA)
            .header("Accept", "application/json");
        if let Some(p) = pairs {
            req = req.query(p);
        }
        let resp = req
            .send()
            .context("请求 Alpha Coders API 失败（检查网络/代理是否能访问 api.alphacoders.com）")?;
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let body = resp.text().unwrap_or_default();
        if status.is_success() {
            return Ok(body);
        }
        if status == StatusCode::TOO_MANY_REQUESTS && attempt < 3 {
            let wait = retry_after.unwrap_or(10 * attempt as u64).clamp(1, 65);
            println!("Alpha Coders API 限流（HTTP 429），{} 秒后重试（{}/3）…", wait, attempt);
            thread::sleep(Duration::from_secs(wait));
            last_msg = format!("HTTP 429：{}", body.chars().take(200).collect::<String>());
            continue;
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            bail!(
                "Alpha Coders API 返回 HTTP {}：{}。{}",
                status.as_u16(),
                body.chars().take(160).collect::<String>(),
                friendly_error("invalid_auth")
            );
        }
        bail!(
            "Alpha Coders API 返回 HTTP {}：{}",
            status.as_u16(),
            body.chars().take(300).collect::<String>()
        );
    }
    bail!("Alpha Coders API 多次限流失败：{last_msg}")
}

/// 只收集列表（供 Web UI / 其他模块使用），不下载。
pub fn collect(client: &Client, opts: &AbyssOpts) -> Result<Vec<DownloadTask>> {
    if opts.limit == 0 && opts.pages == 0 {
        bail!("--limit 和 --pages 不能同时为 0（会无限抓取）");
    }
    let api_key = resolve_api_key(opts.api_key.as_deref());
    let query = opts.query.as_deref().map(str::trim).unwrap_or("");
    let sort = opts.sort.trim().to_ascii_lowercase();

    let mut tasks: Vec<DownloadTask> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if api_key.is_empty() {
        // 无 key：只能使用官方放行的唯一 URL（壁纸最高评分第一页 30 条）。
        if !query.is_empty() || opts.tag_id.is_some() || sort != "highest_rated" || opts.width.is_some() {
            bail!(
                "Wallpaper Abyss（Alpha Coders API 4.0）的搜索/筛选需要免费个人 API key。\n\
                 · 到 https://alphacoders.com/users/login 登录（没有账号先注册）\n\
                 · 在 API 页面创建一个个人 key\n\
                 · 运行时加 --api-key <KEY>，或设置环境变量 ALPHACODERS_KEY\n\
                 不加 key 也可以直接运行 `wallpaper-dl abyss` 下载当前评分最高的前 30 张壁纸。"
            );
        }
        println!("未提供 Alpha Coders API key：使用官方公开入口，仅能获取最高评分的前 30 张壁纸（第 1 页）。");
        let body = fetch_body(client, PUBLIC_URL, None)?;
        let (items, _) = parse_response(&body)?;
        for t in items {
            if seen.insert(t.id.clone()) {
                tasks.push(t);
                if opts.limit > 0 && tasks.len() >= opts.limit {
                    break;
                }
            }
        }
    } else {
        let mut page: u64 = 1;
        loop {
            if opts.pages > 0 && page > opts.pages as u64 {
                break;
            }
            if opts.limit > 0 && tasks.len() >= opts.limit {
                break;
            }
            if page > MAX_PAGE {
                println!("已到个人 key 的翻页上限（{MAX_PAGE} 页），停止翻页。");
                break;
            }
            let (url, pairs) = build_request(opts, &api_key, page)?;
            let body = fetch_body(client, &url, Some(&pairs))?;
            let (items, full_page) = parse_response(&body)?;
            let count = items.len();
            if count == 0 {
                break;
            }
            for t in items {
                if seen.insert(t.id.clone()) {
                    tasks.push(t);
                    if opts.limit > 0 && tasks.len() >= opts.limit {
                        break;
                    }
                }
            }
            if !full_page {
                break;
            }
            if opts.pages == 0 && opts.limit == 0 {
                break;
            }
            page += 1;
            // 个人 key 30 次/分钟：页与页之间留足间隔
            thread::sleep(Duration::from_millis(2200));
        }
    }

    Ok(tasks)
}

pub fn run(
    client: &Client,
    opts: &AbyssOpts,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<()> {
    let tasks = collect(client, opts)?;
    println!("Wallpaper Abyss：收集到 {} 条结果。", tasks.len());
    download_all(client, tasks, out_dir, concurrency, dry_run)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_json() -> &'static str {
        r#"{
          "page": 1,
          "success": true,
          "contents": [
            {
              "content_id": 605592,
              "content_type": "wallpaper",
              "name": "Sasuke and Naruto",
              "src": "https://images.alphacoders.com/605/605592.png",
              "file_type": "png",
              "width": 3620,
              "height": 2594,
              "file_size": 13547511,
              "url_page": "https://wall.alphacoders.com/big.php?i=605592",
              "thumb": "https://images.alphacoders.com/605/thumb-350-605592.webp"
            },
            {
              "content_id": 1234567,
              "name": "",
              "src": "https://images8.alphacoders.com/123/1234567.jpg",
              "file_type": "",
              "width": 3840,
              "height": 2160,
              "url_page": "https://wall.alphacoders.com/big.php?i=1234567"
            }
          ]
        }"#
    }

    fn base_opts() -> AbyssOpts {
        AbyssOpts {
            query: None,
            tag_id: None,
            sort: "highest_rated".into(),
            width: None,
            height: None,
            operator: "min".into(),
            api_key: None,
            limit: 10,
            pages: 0,
        }
    }

    #[test]
    fn parses_contents() {
        let (tasks, full) = parse_response(sample_json()).unwrap();
        assert!(!full);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].source, "alphacoders");
        assert_eq!(tasks[0].id, "605592");
        assert_eq!(tasks[0].title.as_deref(), Some("Sasuke and Naruto"));
        assert_eq!(tasks[0].image_url, "https://images.alphacoders.com/605/605592.png");
        assert_eq!(tasks[0].ext, "png");
        assert_eq!(tasks[0].resolution.as_deref(), Some("3620x2594"));
        assert_eq!(tasks[1].ext, "jpg");
        assert_eq!(tasks[1].title.as_deref(), Some("https://wall.alphacoders.com/big.php?i=1234567"));
    }

    #[test]
    fn api_error_is_friendly() {
        let err = parse_response(r#"{"success":false,"error":"invalid_auth"}"#).unwrap_err();
        assert!(err.to_string().contains("API key"));
        let err2 = parse_response(r#"{"success":false,"error":"rate_limit"}"#).unwrap_err();
        assert!(err2.to_string().contains("速率限制"));
    }

    #[test]
    fn builds_search_request() {
        let mut o = base_opts();
        o.query = Some("star wars".into());
        o.sort = "newest".into();
        o.width = Some(3840);
        o.height = Some(2160);
        o.operator = "min".into();
        let (url, pairs) = build_request(&o, "KEY123", 2).unwrap();
        assert_eq!(url, "https://api.alphacoders.com/4.0/search");
        let get = |k: &str| pairs.iter().find(|(a, _)| a == k).map(|(_, b)| b.clone());
        assert_eq!(get("auth").as_deref(), Some("KEY123"));
        assert_eq!(get("content_type").as_deref(), Some("wallpaper"));
        assert_eq!(get("term").as_deref(), Some("star wars"));
        assert_eq!(get("sort").as_deref(), Some("newest"));
        assert_eq!(get("width").as_deref(), Some("3840"));
        assert_eq!(get("height").as_deref(), Some("2160"));
        assert_eq!(get("operator").as_deref(), Some("min"));
        assert_eq!(get("page").as_deref(), Some("2"));
    }

    #[test]
    fn builds_tag_and_contents_requests() {
        let mut o = base_opts();
        o.tag_id = Some(246230);
        let (url, pairs) = build_request(&o, "K", 1).unwrap();
        assert_eq!(url, "https://api.alphacoders.com/4.0/tags/246230");
        assert!(!pairs.iter().any(|(k, _)| k == "term"));

        let o2 = base_opts();
        let (url2, pairs2) = build_request(&o2, "K", 3).unwrap();
        assert_eq!(url2, "https://api.alphacoders.com/4.0/contents");
        assert!(pairs2.iter().any(|(k, v)| k == "page" && v == "3"));
    }

    #[test]
    fn rejects_bad_combinations() {
        let mut o = base_opts();
        o.width = Some(1920);
        assert!(build_request(&o, "K", 1).is_err());

        let mut o2 = base_opts();
        o2.query = Some("a".into());
        o2.tag_id = Some(1);
        assert!(build_request(&o2, "K", 1).is_err());

        let mut o3 = base_opts();
        o3.sort = "best".into();
        assert!(build_request(&o3, "K", 1).is_err());
    }
}