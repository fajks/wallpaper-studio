use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use indicatif::{ProgressBar, ProgressStyle};
use rayon::prelude::*;
use reqwest::blocking::{Client, Response};
use reqwest::header::{ACCEPT, CONTENT_TYPE, RANGE, REFERER, USER_AGENT};
use reqwest::StatusCode;

use crate::common::{plan_filename, DownloadTask, ExistingIndex};

/// 默认 User-Agent：部分站点（如 Backiee 的 Cloudflare）会拦截 curl 默认 UA。
pub const DEFAULT_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// 不带 Referer 时的通用请求头。
pub const HTML_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8";
pub const IMAGE_ACCEPT: &str = "image/avif,image/webp,image/apng,image/*,*/*;q=0.8";

/// 构造一个带浏览器 UA、超时和重定向限制的 HTTP 客户端。
pub fn build_client() -> Result<Client> {
    build_client_with_proxy(None)
}

/// 带代理的客户端。`proxy` 形如 `http://127.0.0.1:7890`，也支持 `socks5://127.0.0.1:7891`；
/// 传 `None` 或空字符串与 `build_client()` 完全等价（直连）。
///
/// 之所以放在这里而不是每个站点各建一个：所有搜索请求都复用同一个入口，
/// 以后新增来源（素材 / 音频 / 视频站）自动获得同一个代理设置，不需要再改一遍。
pub fn build_client_with_proxy(proxy: Option<&str>) -> Result<Client> {
    // 连接超时 8 秒：被墙的域名要么很快被拒，要么连不上，没必要让用户干等 20 秒
    build_client_ex(proxy, Duration::from_secs(8), Duration::from_secs(180))
}

/// 把用户填的代理地址规范化：`127.0.0.1:7890` → `http://127.0.0.1:7890`。
/// 没写协议时默认按 HTTP 代理处理；`socks5://...`、`socks5h://...` 原样保留。
/// 统一放在这里，搜索、下载、缩略图、预览、连通性检测都用同一套规则，避免有的地方认、有的地方不认。
pub fn normalize_proxy(proxy: &str) -> String {
    let p = proxy.trim();
    if p.contains("://") {
        p.to_string()
    } else {
        format!("http://{p}")
    }
}

/// 缩略图地址的回退链（按顺序尝试，第一个成功就返回）。
///
/// 目前只有 Picjumbo 的缩略图放在 WordPress Photon CDN（`i0~i3.wp.com` 四个分片，同一张图）。
/// 2026-12-19 在国内用户本机实测：`i0/i1/i2.wp.com` 被墙（连接超时），`i3.wp.com` 可以直连。
/// 所以遇到 `iN.wp.com` 的地址时，统一把 `i3.wp.com` 放第一位，再依次回退 i0/i1/i2 ——
/// 海外网络四个分片都通，第一个就会成功；国内用户不用开代理也能看到缩略图。
/// 其它域名的地址原样返回（只试一次）。
pub fn thumb_fallback_urls(url: &str) -> Vec<String> {
    let Some((scheme, rest)) = url.split_once("://") else {
        return vec![url.to_string()];
    };
    let Some((host, path)) = rest.split_once('/') else {
        return vec![url.to_string()];
    };
    let b = host.as_bytes();
    let is_photon = b.len() == 9 && b[0] == b'i' && b[1].is_ascii_digit() && &host[2..] == ".wp.com";
    if !is_photon {
        return vec![url.to_string()];
    }
    let mut out: Vec<String> = Vec::with_capacity(4);
    for h in ["i3.wp.com", "i0.wp.com", "i1.wp.com", "i2.wp.com"] {
        let cand = format!("{scheme}://{h}/{path}");
        if !out.contains(&cand) {
            out.push(cand);
        }
    }
    out
}

/// 可自定义超时的客户端（同一个入口，代理规则一致）。
/// 搜索时直连尝试用短超时快失败，走代理给宽一点；连通性检测用几秒超时。
pub fn build_client_ex(proxy: Option<&str>, connect: Duration, total: Duration) -> Result<Client> {
    let mut builder = Client::builder()
        .user_agent(DEFAULT_UA)
        .connect_timeout(connect)
        .timeout(total)
        .pool_max_idle_per_host(8);
    if let Some(p) = proxy.map(str::trim).filter(|p| !p.is_empty()) {
        let addr = normalize_proxy(p);
        builder = builder.proxy(
            reqwest::Proxy::all(&addr)
                .with_context(|| format!("代理地址无效：{addr}（示例 http://127.0.0.1:7890）"))?,
        );
    }
    builder.build().context("创建 HTTP 客户端失败")
}

/// 给请求附加模仿浏览器的头信息。
pub fn with_browser_headers(mut req: reqwest::blocking::RequestBuilder, referer: Option<&str>) -> reqwest::blocking::RequestBuilder {
    req = req
        .header(USER_AGENT, DEFAULT_UA)
        .header(ACCEPT, HTML_ACCEPT)
        .header("Accept-Language", "en-US,en;q=0.9,zh-CN;q=0.8")
        .header("Upgrade-Insecure-Requests", "1");
    if let Some(r) = referer {
        req = req.header(REFERER, r);
    }
    req
}

/// 读取一段 HTML（带浏览器头、可选 Cookie），状态码异常时返回带上下文的错误。
pub fn get_html(client: &Client, url: &str, referer: Option<&str>, cookie: Option<&str>) -> Result<String> {
    let mut req = with_browser_headers(client.get(url), referer);
    if let Some(c) = cookie {
        if !c.trim().is_empty() {
            req = req.header("Cookie", c.trim());
        }
    }
    let resp = req.send().with_context(|| format!("请求页面失败: {url}"))?;
    let status = resp.status();
    let final_url = resp.url().to_string();
    let body = resp.text().unwrap_or_default();
    if status == StatusCode::FORBIDDEN || status == StatusCode::SERVICE_UNAVAILABLE {
        let lower = body.to_ascii_lowercase();
        if lower.contains("cloudflare") || lower.contains("attention required") || lower.contains("just a moment") {
            bail!(
                "HTTP {}：{final_url} 被 Cloudflare 防护拦截（该站点限制非浏览器访问；请换用其他来源，或开启代理后重试）",
                status.as_u16()
            );
        }
        bail!("HTTP {}：{final_url} 拒绝访问（可能需要登录或 Cookie）", status.as_u16());
    }
    if !status.is_success() {
        bail!("HTTP {}：{final_url}", status.as_u16());
    }
    Ok(body)
}

/// 用 Range 请求探测某个图片直链是否可用（返回 2xx 且 Content-Type 为 image/*）。
pub fn probe_image(client: &Client, url: &str, referer: Option<&str>) -> bool {
    let mut req = client
        .get(url)
        .header(USER_AGENT, DEFAULT_UA)
        .header(ACCEPT, IMAGE_ACCEPT)
        .header(RANGE, "bytes=0-2047");
    if let Some(r) = referer {
        req = req.header(REFERER, r);
    }
    match req.send() {
        Ok(resp) => {
            let status_ok = resp.status().is_success();
            let is_image = resp
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.to_ascii_lowercase().starts_with("image/"))
                .unwrap_or(false);
            status_ok && is_image
        }
        Err(_) => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Downloaded { bytes: u64 },
    Skipped,
    Failed(String),
}

#[derive(Debug, Default)]
pub struct DownloadStats {
    pub downloaded: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// 主下载入口：去重、并发、重试、临时文件原子替换、进度显示。
pub fn download_all(
    client: &Client,
    tasks: Vec<DownloadTask>,
    out_dir: &Path,
    concurrency: usize,
    dry_run: bool,
) -> Result<DownloadStats> {
    if tasks.is_empty() {
        println!("没有可下载的条目。");
        return Ok(DownloadStats::default());
    }

    if dry_run {
        println!("[dry-run] 共 {} 条，将保存到 {}：", tasks.len(), out_dir.display());
        for t in &tasks {
            println!(
                "  {} {} {}{} -> {}",
                t.source,
                t.id,
                t.resolution.as_deref().unwrap_or("-"),
                if t.title.is_some() {
                    format!("  \"{}\"", t.title.as_deref().unwrap_or(""))
                } else {
                    String::new()
                },
                t.image_url
            );
        }
        return Ok(DownloadStats {
            downloaded: 0,
            skipped: 0,
            failed: 0,
        });
    }

    fs::create_dir_all(out_dir).with_context(|| format!("无法创建保存目录: {}", out_dir.display()))?;
    let index = ExistingIndex::scan(out_dir).with_context(|| format!("无法扫描保存目录: {}", out_dir.display()))?;

    let pb = if tasks.len() > 1 {
        let pb = ProgressBar::new(tasks.len() as u64);
        pb.set_style(
            ProgressStyle::with_template("{spinner:.cyan} [{elapsed_precise}] [{bar:36.cyan/blue}] {pos}/{len} {msg}")
                .unwrap()
                .progress_chars("=>-"),
        );
        Some(pb)
    } else {
        None
    };

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(concurrency.max(1))
        .build()
        .context("创建下载线程池失败")?;

    let outcomes: Vec<Outcome> = pool.install(|| {
        tasks
            .par_iter()
            .map(|task| {
                if index.contains(&task.source, &task.id) {
                    if let Some(pb) = &pb {
                        pb.inc(1);
                    }
                    return Outcome::Skipped;
                }
                let filename = plan_filename(task);
                let path = out_dir.join(&filename);
                if path.exists() {
                    if let Some(pb) = &pb {
                        pb.inc(1);
                    }
                    return Outcome::Skipped;
                }
                if let Some(pb) = &pb {
                    pb.set_message(format!("{} {} {}", task.source, task.id, task.resolution.clone().unwrap_or_default()));
                }
                let res = download_one(client, task, &path);
                if let Some(pb) = &pb {
                    match &res {
                        Outcome::Downloaded { bytes } => pb.println(format!(
                            "  ✔ {} ({} KB)",
                            filename,
                            bytes / 1024
                        )),
                        Outcome::Failed(err) => pb.println(format!("  ✘ {} 下载失败: {}", filename, err)),
                        Outcome::Skipped => {}
                    }
                    pb.inc(1);
                } else {
                    match &res {
                        Outcome::Downloaded { bytes } => println!("  ✔ {} ({} KB)", filename, bytes / 1024),
                        Outcome::Failed(err) => eprintln!("  ✘ {} 下载失败: {}", filename, err),
                        Outcome::Skipped => println!("  ↷ 已存在，跳过: {}", filename),
                    }
                }
                res
            })
            .collect()
    });

    if let Some(pb) = pb {
        pb.finish_and_clear();
    }

    let mut stats = DownloadStats::default();
    for o in outcomes {
        match o {
            Outcome::Downloaded { .. } => stats.downloaded += 1,
            Outcome::Skipped => stats.skipped += 1,
            Outcome::Failed(_) => stats.failed += 1,
        }
    }
    println!(
        "完成：新下载 {} 张，跳过已存在 {} 张，失败 {} 张。保存目录：{}",
        stats.downloaded,
        stats.skipped,
        stats.failed,
        out_dir.display()
    );
    Ok(stats)
}

pub fn download_one(client: &Client, task: &DownloadTask, path: &Path) -> Outcome {
    match download_with_retry(client, task, path) {
        Ok(bytes) => Outcome::Downloaded { bytes },
        Err(e) => Outcome::Failed(format!("{e:#}")),
    }
}

/// 下载单个文件（内部重试 3 次，指数退避），供 CLI 与 Web UI 共用。
pub fn download_with_retry(client: &Client, task: &DownloadTask, path: &Path) -> Result<u64> {
    const MAX_ATTEMPTS: u32 = 3;
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 1..=MAX_ATTEMPTS {
        match download_to_path(client, task, path) {
            Ok(bytes) => return Ok(bytes),
            Err(e) => {
                last_err = Some(e);
                if attempt < MAX_ATTEMPTS {
                    thread::sleep(Duration::from_secs(1u64 << attempt));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("未知错误")))
}

/// 实际执行一次下载：流式写入 `*.part`，校验大小后原子改名为目标文件。
pub fn download_to_path(client: &Client, task: &DownloadTask, path: &Path) -> Result<u64> {
    let mut req = client
        .get(&task.image_url)
        .header(USER_AGENT, DEFAULT_UA)
        .header(ACCEPT, IMAGE_ACCEPT);
    if let Some(r) = task.referer.as_deref() {
        req = req.header(REFERER, r);
    }
    let resp: Response = req
        .send()
        .with_context(|| format!("请求图片失败: {}", task.image_url))?;
    let status = resp.status();
    if !status.is_success() {
        bail!("HTTP {} ({})", status.as_u16(), task.image_url);
    }
    let ct = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.starts_with("text/") || ct.contains("json") || ct.contains("xml") {
        bail!("服务器返回的不是图片（Content-Type: {ct}），可能被站点拦截或链接已失效");
    }

    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("wallpaper");
    let tmp: PathBuf = path.with_file_name(format!("{file_name}.part"));
    let write_result = (|| -> Result<u64> {
        let mut file = File::create(&tmp).with_context(|| format!("无法写入临时文件: {}", tmp.display()))?;
        let mut reader = resp;
        let bytes = io::copy(&mut reader, &mut file).with_context(|| "下载数据流中断")?;
        file.sync_all().ok();
        if bytes < 1024 {
            bail!("文件过小（{bytes} 字节），不是有效图片");
        }
        Ok(bytes)
    })();

    match write_result {
        Ok(bytes) => {
            fs::rename(&tmp, path).with_context(|| format!("无法重命名临时文件: {}", tmp.display()))?;
            Ok(bytes)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 代理只是一个客户端构造参数：不联网也要能验证「填了能用 / 乱填会报错」
    #[test]
    fn proxy_client_accepts_http_and_socks() {
        assert!(build_client_with_proxy(None).is_ok());
        assert!(build_client_with_proxy(Some("   ")).is_ok());
        assert!(build_client_with_proxy(Some("http://127.0.0.1:7890")).is_ok());
        assert!(build_client_with_proxy(Some("socks5://127.0.0.1:1080")).is_ok());
        // 只填主机和端口也能用（自动补 http://）
        assert!(build_client_with_proxy(Some("127.0.0.1:7890")).is_ok());
    }

    #[test]
    fn normalize_proxy_adds_default_scheme() {
        assert_eq!(normalize_proxy("127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(normalize_proxy(" 127.0.0.1:10809 "), "http://127.0.0.1:10809");
        assert_eq!(normalize_proxy("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(normalize_proxy("socks5://127.0.0.1:1080"), "socks5://127.0.0.1:1080");
        assert_eq!(normalize_proxy("socks5h://127.0.0.1:1080"), "socks5h://127.0.0.1:1080");
        assert_eq!(normalize_proxy("https://proxy.example:443"), "https://proxy.example:443");
    }

    #[test]
    fn existing_index_detects_prefixed_files() {
        let dir = std::env::temp_dir().join(format!("wpdl-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("wallhaven_abc123_night-city.jpg"), b"x").unwrap();
        fs::write(dir.join("alphacoders_605592_naruto.png.part"), b"x").unwrap();
        let idx = ExistingIndex::scan(&dir).unwrap();
        assert!(idx.contains("wallhaven", "abc123"));
        assert!(!idx.contains("alphacoders", "605592"), ".part 不应算已下载");
        assert!(!idx.contains("backiee", "1"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn photon_urls_prefer_i3() {
        let v = thumb_fallback_urls("https://i0.wp.com/picjumbo.com/wp-content/uploads/a.jpg?w=600&quality=80");
        assert_eq!(v.len(), 4);
        assert!(v[0].starts_with("https://i3.wp.com/picjumbo.com/wp-content/uploads/a.jpg?w=600"));
        assert!(v.iter().any(|u| u.starts_with("https://i0.wp.com/")));
        let v3 = thumb_fallback_urls("https://i3.wp.com/picjumbo.com/x.jpg?w=600");
        assert_eq!(v3[0], "https://i3.wp.com/picjumbo.com/x.jpg?w=600");
        assert_eq!(v3.iter().filter(|u| u.starts_with("https://i3.wp.com/")).count(), 1);
    }

    #[test]
    fn other_hosts_unchanged() {
        let u = "https://images.unsplash.com/photo-1?w=600";
        assert_eq!(thumb_fallback_urls(u), vec![u.to_string()]);
        let u2 = "https://i3.example.com/a.jpg";
        assert_eq!(thumb_fallback_urls(u2), vec![u2.to_string()]);
    }
}
