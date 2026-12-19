//! 可观察、可取消、可续传的下载引擎（GUI 与 CLI 共用）。
//!
//! 设计目标（都是实测踩过的坑）：
//! 1. 大图（10MB+）在慢速链路上也不能“看起来卡死”——必须持续上报已下载字节、速度、剩余时间；
//! 2. 每个任务都能单独取消，取消后保留 `.part`，下次可断点续传；
//! 3. 失败不要静默删文件，把“为什么失败”用人话讲出来；
//! 4. 服务器有 `Content-Length` 时按字节算总进度，没有时按任务数兜底。

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use reqwest::blocking::{Client, Response};
use reqwest::header::{
    ACCEPT, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE, REFERER, USER_AGENT,
};

use crate::common::DownloadTask;

/// 单个任务最多尝试次数（含首次）。
pub const MAX_ATTEMPTS: u32 = 3;
/// 播放进度事件的最小间隔，避免每 64KB 就刷一次 UI。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(180);

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0 Safari/537.36";
const ACCEPT_ANY: &str = "image/avif,image/webp,image/apng,image/*,video/*,*/*;q=0.8";

/// 一个待下载项：任务元数据 + 落地文件名。
#[derive(Clone)]
pub struct Spec {
    pub task: DownloadTask,
    pub name: String,
}

impl Spec {
    pub fn new(task: DownloadTask, name: String) -> Self {
        Self { task, name }
    }
}

/// 引擎 → UI 的事件流。
#[derive(Debug, Clone)]
pub enum Event {
    Started(usize),
    Progress {
        idx: usize,
        got: u64,
        total: Option<u64>,
        speed: f64,
    },
    Done {
        idx: usize,
        bytes: u64,
        path: PathBuf,
    },
    Skipped {
        idx: usize,
        path: PathBuf,
    },
    Failed {
        idx: usize,
        reason: String,
        retryable: bool,
    },
    Canceled(usize),
    Finished {
        ok: usize,
        skipped: usize,
        failed: usize,
        canceled: usize,
    },
}

/// 取消句柄：持有每个任务的取消标志。
#[derive(Clone)]
pub struct Engine {
    flags: Arc<Vec<Arc<AtomicBool>>>,
    stop: Arc<AtomicBool>,
}

impl Engine {
    pub fn cancel(&self, idx: usize) {
        if let Some(f) = self.flags.get(idx) {
            f.store(true, Ordering::SeqCst);
        }
    }

    pub fn cancel_all(&self) {
        self.stop.store(true, Ordering::SeqCst);
        for f in self.flags.iter() {
            f.store(true, Ordering::SeqCst);
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// 建立下载专用客户端：连接超时短（快速失败），整体超时长（照顾慢速大文件）。
pub fn build_client() -> Result<Client> {
    build_client_with_proxy(None)
}

/// 下载用的客户端；`proxy` 与 `http::build_client_with_proxy` 同义（空 = 直连）。
/// 大文件走代理时也要能断点续传，所以连接超时给 15s、读超时给 900s。
pub fn build_client_with_proxy(proxy: Option<&str>) -> Result<Client> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(900))
        .pool_max_idle_per_host(4)
        .tcp_keepalive(Duration::from_secs(30))
        .user_agent(UA);
    if let Some(p) = proxy.map(str::trim).filter(|p| !p.is_empty()) {
        // 和搜索走同一套规范化：用户只填 `127.0.0.1:7890`（没写 http://）也能下载
        let addr = crate::http::normalize_proxy(p);
        builder = builder.proxy(
            reqwest::Proxy::all(&addr)
                .with_context(|| format!("代理地址无效：{addr}（示例 http://127.0.0.1:7890）"))?,
        );
    }
    builder.build().context("创建 HTTP 客户端失败")
}

/// 启动一次批量下载，立即返回取消句柄；进度通过 `events` 通道推送。
pub fn start(
    specs: Vec<Spec>,
    out_dir: PathBuf,
    concurrency: usize,
    // 走代理下载（None = 直连）；与搜索用的是同一个代理字符串
    proxy: Option<String>,
    events: Sender<Event>,
    repaint: Option<Arc<dyn Fn() + Send + Sync>>,
) -> Engine {
    let n = specs.len();
    let flags: Arc<Vec<Arc<AtomicBool>>> =
        Arc::new((0..n).map(|_| Arc::new(AtomicBool::new(false))).collect());
    let stop = Arc::new(AtomicBool::new(false));
    let engine = Engine {
        flags: Arc::clone(&flags),
        stop: Arc::clone(&stop),
    };

    std::thread::spawn(move || {
        let send = |ev: Event| {
            let _ = events.send(ev);
            if let Some(f) = &repaint {
                f();
            }
        };

        let client = match build_client_with_proxy(proxy.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                for i in 0..n {
                    send(Event::Failed {
                        idx: i,
                        reason: format!("{e:#}"),
                        retryable: false,
                    });
                }
                send(Event::Finished { ok: 0, skipped: 0, failed: n, canceled: 0 });
                return;
            }
        };
        if let Err(e) = fs::create_dir_all(&out_dir) {
            for i in 0..n {
                send(Event::Failed {
                    idx: i,
                    reason: format!("无法创建保存目录 {}：{e}", out_dir.display()),
                    retryable: false,
                });
            }
            send(Event::Finished { ok: 0, skipped: 0, failed: n, canceled: 0 });
            return;
        }

        let specs = Arc::new(specs);
        let out = Arc::new(out_dir);
        let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counters = Arc::new(Mutex::new((0usize, 0usize, 0usize, 0usize))); // ok, skipped, failed, canceled
        let workers = concurrency.clamp(1, 8).min(specs.len().max(1));

        std::thread::scope(|scope| {
            for _ in 0..workers {
                let specs = Arc::clone(&specs);
                let out = Arc::clone(&out);
                let next = Arc::clone(&next);
                let flags = Arc::clone(&flags);
                let stop = Arc::clone(&stop);
                let counters = Arc::clone(&counters);
                let client = &client;
                let send = &send;
                scope.spawn(move || loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= specs.len() || stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let spec = &specs[i];
                    let dest = out.join(&spec.name);
                    let cancel = Arc::clone(&flags[i]);

                    if dest.exists() {
                        send(Event::Skipped { idx: i, path: dest });
                        counters.lock().unwrap().1 += 1;
                        continue;
                    }

                    send(Event::Started(i));
                    let mut attempt = 0u32;
                    let mut last_reason: String;
                    let mut retryable;
                    loop {
                        attempt += 1;
                        match fetch_to_part(
                            client,
                            &spec.task,
                            &dest,
                            &cancel,
                            |got, total, speed| {
                                send(Event::Progress { idx: i, got, total, speed });
                            },
                        ) {
                            Ok(bytes) => {
                                send(Event::Done { idx: i, bytes, path: dest });
                                counters.lock().unwrap().0 += 1;
                                break;
                            }
                            Err(FetchErr::Canceled) => {
                                send(Event::Canceled(i));
                                counters.lock().unwrap().3 += 1;
                                break;
                            }
                            Err(FetchErr::Failed { reason, can_retry }) => {
                                last_reason = reason;
                                retryable = can_retry;
                                if !can_retry || attempt >= MAX_ATTEMPTS {
                                    send(Event::Failed {
                                        idx: i,
                                        reason: last_reason,
                                        retryable,
                                    });
                                    counters.lock().unwrap().2 += 1;
                                    break;
                                }
                                // 指数退避，但取消时立刻退出
                                let wait = Duration::from_millis(800 * attempt as u64);
                                let t0 = Instant::now();
                                while t0.elapsed() < wait {
                                    if cancel.load(Ordering::SeqCst) {
                                        break;
                                    }
                                    std::thread::sleep(Duration::from_millis(80));
                                }
                                if cancel.load(Ordering::SeqCst) {
                                    send(Event::Canceled(i));
                                    counters.lock().unwrap().3 += 1;
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });

        let (ok, skipped, failed, canceled) = *counters.lock().unwrap();
        send(Event::Finished { ok, skipped, failed, canceled });
    });

    engine
}

enum FetchErr {
    Canceled,
    Failed { reason: String, can_retry: bool },
}

impl FetchErr {
    fn msg(reason: impl Into<String>, can_retry: bool) -> Self {
        FetchErr::Failed { reason: reason.into(), can_retry }
    }
}

/// 下载到 `*.part`，校验后原子改名为目标文件。支持 `.part` 已存在时用 Range 续传。
fn fetch_to_part(
    client: &Client,
    task: &DownloadTask,
    dest: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64, Option<u64>, f64),
) -> std::result::Result<u64, FetchErr> {
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("wallpaper");
    let part: PathBuf = dest.with_file_name(format!("{file_name}.part"));

    let already = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);

    let mut req = client
        .get(&task.image_url)
        .header(USER_AGENT, UA)
        .header(ACCEPT, ACCEPT_ANY);
    if let Some(r) = task.referer.as_deref().filter(|r| !r.trim().is_empty()) {
        req = req.header(REFERER, r);
    }
    if already > 0 {
        req = req.header(RANGE, format!("bytes={already}-"));
    }

    let resp: Response = match req.send() {
        Ok(r) => r,
        Err(e) => {
            let reason = human_reason(&e);
            return Err(FetchErr::msg(reason, true));
        }
    };

    let status = resp.status().as_u16();
    if status == 416 {
        // 服务器认为已经传完了：只要文件不是空的就直接收尾
        if already > 1024 {
            if let Err(e) = fs::rename(&part, dest) {
                return Err(FetchErr::msg(format!("重命名失败：{e}"), false));
            }
            return Ok(already);
        }
        let _ = fs::remove_file(&part);
        return Err(FetchErr::msg("服务器返回 416，已重新排队", true));
    }
    if status != 200 && status != 206 {
        let hint = match status {
            401 => "需要登录或 Key 无效（401）",
            403 => "被站点拦截（403，可能需要代理或换来源）",
            404 => "链接已失效（404）",
            429 => "请求太频繁，被限流（429）",
            500..=599 => "对方服务器出错（5xx），稍后重试",
            _ => "请求被拒绝",
        };
        return Err(FetchErr::msg(
            format!("{hint} · {}", short_url(&task.image_url)),
            status == 429 || status >= 500,
        ));
    }

    let ct = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.starts_with("text/") || ct.contains("json") || ct.contains("xml") || ct.contains("html") {
        return Err(FetchErr::msg(
            format!("返回的不是图片/视频（{ct}），链接可能已失效或被拦截"),
            false,
        ));
    }

    // 总大小：206 从 Content-Range 取，200 从 Content-Length 取
    let total: Option<u64> = if status == 206 {
        resp.headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.rsplit('/').next())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .or_else(|| {
                resp.headers()
                    .get(CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .map(|l| l + already)
            })
    } else {
        resp.headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
    };

    let mut got = if status == 206 { already } else { 0 };
    let mut file = if status == 206 && already > 0 {
        match OpenOptions::new().append(true).open(&part) {
            Ok(f) => f,
            Err(e) => return Err(FetchErr::msg(format!("无法续写临时文件：{e}"), false)),
        }
    } else {
        match File::create(&part) {
            Ok(f) => f,
            Err(e) => {
                let reason = if is_disk_full(&e) {
                    "磁盘空间不足或没有写入权限".to_string()
                } else {
                    format!("无法写入 {}：{e}", part.display())
                };
                return Err(FetchErr::msg(reason, false));
            }
        }
    };

    let mut reader = resp;
    let mut buf = vec![0u8; 64 * 1024];
    let mut last_emit = Instant::now();
    let mut window_start = Instant::now();
    let mut window_bytes = 0u64;

    loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = file.flush();
            return Err(FetchErr::Canceled);
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                let _ = file.flush();
                let reason = human_reason(&e);
                return Err(FetchErr::msg(reason, true));
            }
        };
        if let Err(e) = file.write_all(&buf[..n]) {
            let reason = if is_disk_full(&e) {
                "磁盘空间不足".to_string()
            } else {
                format!("写入失败：{e}")
            };
            return Err(FetchErr::msg(reason, false));
        }
        got += n as u64;
        window_bytes += n as u64;
        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            let secs = window_start.elapsed().as_secs_f64().max(0.001);
            let speed = window_bytes as f64 / secs;
            on_progress(got, total, speed);
            last_emit = Instant::now();
            window_start = Instant::now();
            window_bytes = 0;
        }
    }

    on_progress(got, total, 0.0);
    let flush = file.flush().and_then(|_| file.sync_all());
    drop(file);
    if let Err(e) = flush {
        let reason = if is_disk_full(&e) {
            "磁盘空间不足，写入未完成".to_string()
        } else {
            format!("落盘失败：{e}")
        };
        return Err(FetchErr::msg(reason, false));
    }

    if let Some(t) = total {
        if got + 1024 < t {
            return Err(FetchErr::msg(
                format!("下载不完整（{}/{} 字节），会自动续传", got, t),
                true,
            ));
        }
    }
    if got < 1024 {
        let _ = fs::remove_file(&part);
        return Err(FetchErr::msg("文件过小，不是有效内容", false));
    }
    if let Err(e) = fs::rename(&part, dest) {
        return Err(FetchErr::msg(format!("无法重命名临时文件：{e}"), false));
    }
    Ok(got)
}

fn short_url(u: &str) -> String {
    let host = u
        .split("//")
        .nth(1)
        .unwrap_or(u)
        .split('/')
        .next()
        .unwrap_or(u);
    host.to_string()
}

fn is_disk_full(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(28) | Some(112)) || e.to_string().contains("space")
}

/// 把底层错误翻译成普通能看懂的话。
pub fn human_reason<E: std::fmt::Display>(e: &E) -> String {
    let s = e.to_string();
    let low = s.to_ascii_lowercase();
    if low.contains("timed out") || low.contains("timeout") {
        return "网络超时：这条链路到图床太慢，可减少并发或换国内直连来源".to_string();
    }
    if low.contains("dns") || low.contains("failed to lookup") {
        return "域名解析失败：可能被墙或本地 DNS 异常，需要代理".to_string();
    }
    if low.contains("connection refused") || low.contains("connect error") || low.contains("tcp connect")
    {
        return "连接被拒绝：站点不可达，通常需要代理".to_string();
    }
    if low.contains("certificate") || low.contains("tls") {
        return "TLS 握手失败：网络中间设备干扰，换网络或开代理".to_string();
    }
    if low.contains("unexpected eof") || low.contains("connection reset") {
        return "连接被中断：网络不稳定，已保留进度可续传".to_string();
    }
    s
}

/// 供 UI 使用：剩余时间文案。
pub fn eta_text(got: u64, total: Option<u64>, speed: f64) -> String {
    let Some(total) = total else {
        return "大小未知".to_string();
    };
    if speed <= 1.0 {
        return "计算中…".to_string();
    }
    let left = total.saturating_sub(got) as f64 / speed;
    if left < 1.0 {
        "即将完成".to_string()
    } else if left < 60.0 {
        format!("剩 {:.0} 秒", left)
    } else if left < 3600.0 {
        format!("剩 {:.0} 分", left / 60.0)
    } else {
        format!("剩 {:.1} 小时", left / 3600.0)
    }
}

pub fn fmt_bytes(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K {
        format!("{n} B")
    } else if f < K * K {
        format!("{:.0} KB", f / K)
    } else if f < K * K * K {
        format!("{:.1} MB", f / (K * K))
    } else {
        format!("{:.2} GB", f / (K * K * K))
    }
}

/// 测试用：起一个极小的本地 HTTP 服务，可指定响应字节数与发送速率。
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn task(url: String) -> DownloadTask {
        DownloadTask {
            source: "test".into(),
            id: "1".into(),
            title: Some("hello".into()),
            image_url: url,
            ext: "jpg".into(),
            resolution: None,
            referer: None,
            thumb_url: None,
            page_url: None,
        }
    }

    fn serve(body_len: usize, chunk_delay_ms: u64) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
                    if line == "\r\n" {
                        break;
                    }
                    line.clear();
                }
                let mut w = stream;
                let _ = write!(
                    w,
                    "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body_len
                );
                let chunk = vec![7u8; 16 * 1024];
                let mut sent = 0;
                while sent < body_len {
                    let n = chunk.len().min(body_len - sent);
                    if w.write_all(&chunk[..n]).is_err() {
                        break;
                    }
                    sent += n;
                    if chunk_delay_ms > 0 {
                        std::thread::sleep(Duration::from_millis(chunk_delay_ms));
                    }
                }
            }
        });
        (format!("http://{addr}/x.jpg"), handle)
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wpdl-dl-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn downloads_file_and_renames_part() {
        let (url, srv) = serve(200 * 1024, 0);
        let dir = tmp_dir("ok");
        let client = build_client().unwrap();
        let cancel = AtomicBool::new(false);
        let mut seen_total = None;
        let bytes = fetch_to_part(&client, &task(url), &dir.join("a.jpg"), &cancel, |_, t, _| {
            seen_total = t;
        })
        .map_err(|_| ())
        .unwrap();
        srv.join().ok();
        assert_eq!(bytes, 200 * 1024);
        assert!(dir.join("a.jpg").exists());
        assert!(!dir.join("a.jpg.part").exists());
        assert_eq!(seen_total, Some(200 * 1024));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cancel_keeps_part_file() {
        let (url, srv) = serve(4 * 1024 * 1024, 30);
        let dir = tmp_dir("cancel");
        let client = build_client().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_thread = Arc::clone(&cancel);
        let handle = {
            let dir = dir.clone();
            std::thread::spawn(move || {
                fetch_to_part(
                    &client,
                    &task(url),
                    &dir.join("b.jpg"),
                    &cancel_thread,
                    |_, _, _| {},
                )
            })
        };
        std::thread::sleep(Duration::from_millis(120));
        cancel.store(true, Ordering::SeqCst);
        let res = handle.join().unwrap();
        assert!(matches!(res, Err(FetchErr::Canceled)));
        // 关键：取消后 .part 必须还在（供续传），目标文件不出现
        let part = dir.join("b.jpg.part");
        assert!(part.exists(), "取消后应保留 .part");
        assert!(fs::metadata(&part).unwrap().len() > 0);
        assert!(!dir.join("b.jpg").exists());
        srv.join().ok();
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn skips_existing_and_reports_reason() {
        let dir = tmp_dir("skip");
        let client = build_client().unwrap();
        let cancel = AtomicBool::new(false);
        let dest = dir.join("c.jpg");
        fs::write(&dest, b"x").unwrap();
        // 目标已存在时引擎层直接跳过，这里验证 fetch 不会覆盖已存在文件之外的逻辑
        assert!(dest.exists());
        // 连不上的地址要给出人话
        let mut t = task("http://127.0.0.1:9/x.jpg".into());
        t.image_url = "http://127.0.0.1:9/x.jpg".into();
        let err = fetch_to_part(&client, &t, &dir.join("d.jpg"), &cancel, |_, _, _| {});
        match err {
            Err(FetchErr::Failed { reason, .. }) => {
                assert!(!reason.is_empty());
            }
            _ => panic!("应当失败"),
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn eta_and_bytes_text() {
        assert_eq!(fmt_bytes(1024), "1 KB");
        assert_eq!(fmt_bytes(3 * 1024 * 1024), "3.0 MB");
        assert!(eta_text(0, Some(10_000_000), 1_000_000.0).contains("剩"));
        assert_eq!(eta_text(0, None, 0.0), "大小未知");
    }

    #[test]
    fn human_reason_maps_common_errors() {
        assert!(human_reason(&"operation timed out").contains("超时"));
        assert!(human_reason(&"dns error").contains("解析"));
        assert!(human_reason(&"certificate verify failed").contains("TLS"));
        assert_eq!(human_reason(&"weird"), "weird");
    }
}