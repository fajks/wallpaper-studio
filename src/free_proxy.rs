//! 内置免费代理（实验性、可选）：从公开的免费代理列表拉候选 → 并发测速 → 返回最快且真的能翻墙的几个。
//!
//! 为什么单独一个模块：
//! - 列表源、筛选规则、测速目标全部集中在这里，以后要换/加列表只改这一个文件；
//! - GUI 只负责「点按钮 → 调 find_fastest → 用 probe_via_proxy 复核 → 填进代理输入框」，
//!   不关心代理是怎么找出来的。
//!
//! 重要说明（也写在界面上）：
//! - 这些节点是网友公开分享的公共 HTTP 代理，**随时可能失效、速度不稳定**；
//! - 它们由陌生人运维，理论上能看到经过的流量（HTTPS 只能看到域名，看不到内容）；
//!   本程序只用它访问公开的壁纸/图库站点，**不要用它登录账号、付款或传敏感文件**；
//! - 列表走 `ghproxy.net` 镜像拉取（实测国内可直连；raw.githubusercontent.com 在国内经常被墙）。
//!   如果镜像也挂了，就回退到直连 GitHub raw（海外网络可用）。
//!
//! 以后扩展：想加 SOCKS5 列表，把链接加进 `LIST_URLS` 并在 `probe` 里按前缀选 `socks5://` 即可
//! （http.rs 的客户端已经开了 reqwest 的 socks 特性）。

use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 公开免费代理列表（每行一个 ip:port）。
/// 顺序即优先级：第一行拿不到就去试后面的。
pub const LIST_URLS: &[&str] = &[
    // TheSpeedX/PROXY-List 的 http 列表：更新勤、量大
    "https://ghproxy.net/https://raw.githubusercontent.com/TheSpeedX/PROXY-List/master/http.txt",
    // proxifly 列表：带 http:// 前缀，parse_list 会自动剥掉
    "https://ghproxy.net/https://raw.githubusercontent.com/proxifly/free-proxy-list/main/proxies/protocols/http/data.txt",
    // monosans 列表：带注释和空行，parse_list 会跳过
    "https://ghproxy.net/https://raw.githubusercontent.com/monosans/proxy-list/main/proxies/http.txt",
    // 镜像挂了的兜底：直连 raw（海外网络能通）
    "https://raw.githubusercontent.com/TheSpeedX/PROXY-List/master/http.txt",
];

/// 每次最多测多少个候选：太多会等很久，太少又筛不出能用的。实测 160 个足够筛出 1~3 个可用节点。
const MAX_CANDIDATES: usize = 160;
/// 并发测速的线程数
const WORKERS: usize = 48;
/// 单个候选的测速地址：HTTPS + 204，必须真的能走 CONNECT 隧道才算可用
const PROBE_URL: &str = "https://www.gstatic.com/generate_204";
/// 连接超时：公共代理很多是死节点，2.5 秒连不上就换下一个
const CONNECT_TIMEOUT: Duration = Duration::from_millis(2500);
const TOTAL_TIMEOUT: Duration = Duration::from_millis(5000);
/// 最多带回几个可用节点（按延迟从快到慢），GUI 再用真正的目标站点复核
pub const RETURN_LIMIT: usize = 5;

/// 一次筛选的结果：`proxy` 形如 `http://1.2.3.4:8080`，`latency_ms` 是访问 gstatic 204 的耗时
#[derive(Debug, Clone)]
pub struct Hit {
    pub proxy: String,
    pub latency_ms: u64,
}

/// 判断是不是一个「公网 ipv4:port」。内网/保留地址直接丢掉（公共列表里偶尔混进来，测了也是白测）。
fn is_public_ipv4_port(s: &str) -> bool {
    let Some((host, port)) = s.split_once(':') else {
        return false;
    };
    if host.contains(':') || host.is_empty() {
        return false;
    }
    let Ok(ip) = host.parse::<Ipv4Addr>() else {
        return false;
    };
    let Ok(port) = port.parse::<u16>() else {
        return false;
    };
    if port == 0 || host.starts_with('0') {
        return false;
    }
    let o = ip.octets();
    let private = o[0] == 10
        || o[0] == 127
        || o[0] == 0
        || (o[0] == 172 && (16..=31).contains(&o[1]))
        || (o[0] == 192 && o[1] == 168)
        || (o[0] == 169 && o[1] == 254)
        || (o[0] == 100 && (64..=127).contains(&o[1]))
        || o[0] >= 224;
    !private
}

/// 解析公开列表文本：每行一个代理；自动剥掉 `http://` 前缀/行尾注释，去重并剔除内网地址。
pub fn parse_list(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        // 只取第一个空白前的部分（有些列表行尾带国家/匿名度等列）
        let mut tok = line.split_whitespace().next().unwrap_or("");
        // 剥协议前缀：只收 HTTP 代理；socks4/5 的条目直接跳过（这里统一按 http:// 测）
        if let Some((scheme, rest)) = tok.split_once("://") {
            if !scheme.eq_ignore_ascii_case("http") {
                continue;
            }
            tok = rest;
        }
        // 去掉可能出现的路径或斜杠
        tok = tok.split('/').next().unwrap_or("");
        if !is_public_ipv4_port(tok) {
            continue;
        }
        if seen.insert(tok.to_string()) {
            out.push(format!("http://{tok}"));
        }
    }
    out
}

/// 拉取单个列表并解析成候选；失败返回一句错误说明。
fn fetch_one(url: &str) -> Result<Vec<String>, String> {
    let client = crate::http::build_client_ex(None, Duration::from_secs(5), Duration::from_secs(10))
        .map_err(|e| format!("创建客户端失败：{e:#}"))?;
    match client.get(url).send() {
        Ok(r) if r.status().is_success() => match r.text() {
            Ok(text) => Ok(parse_list(&text)),
            Err(e) => Err(format!("{url} 读取失败：{e}")),
        },
        Ok(r) => Err(format!("{url} 返回 HTTP {}", r.status().as_u16())),
        Err(e) => Err(format!("{url} 请求失败：{e}")),
    }
}

/// 并行拉取所有镜像列表（一个一个下要 20 秒，并行只要最慢那一个的时间），合并去重。
/// 镜像全部拿不到时，再试最后一个直连地址（海外网络兜底）。
fn fetch_candidates() -> Result<Vec<String>, String> {
    let mirrors = &LIST_URLS[..LIST_URLS.len() - 1];
    let handles: Vec<_> = mirrors
        .iter()
        .map(|u| {
            let u = u.to_string();
            std::thread::spawn(move || fetch_one(&u))
        })
        .collect();
    let mut merged: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    let mut last_err = String::new();
    for h in handles {
        match h.join() {
            Ok(Ok(list)) => {
                for p in list {
                    if seen.insert(p.clone()) {
                        merged.push(p);
                    }
                }
            }
            Ok(Err(e)) => last_err = e,
            Err(_) => last_err = "拉取线程异常退出".to_string(),
        }
    }
    if merged.is_empty() {
        // 镜像都挂了：试直连兜底
        if let Ok(list) = fetch_one(LIST_URLS[LIST_URLS.len() - 1]) {
            merged = list;
        }
    }
    if merged.is_empty() {
        return Err(format!(
            "拉取公开代理列表失败（{last_err}）。可能是网络不通 ghproxy.net，请稍后重试或手动填代理"
        ));
    }
    Ok(merged)
}

/// 打乱顺序：列表里靠前的节点往往被很多人用/已失效，随机挑一批测，覆盖面更广。
/// 不用 rand crate，自己写个简单的 xorshift，种子取当前时间纳秒。
fn shuffle<T>(v: &mut [T]) {
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut x = seed | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let j = (x % (i as u64 + 1)) as usize;
        v.swap(i, j);
    }
}

/// 经指定代理访问 `PROBE_URL`：拿到 204/200 即认为可用，返回耗时（毫秒）。
pub fn probe(proxy: &str) -> Option<u64> {
    let client = crate::http::build_client_ex(Some(proxy), CONNECT_TIMEOUT, TOTAL_TIMEOUT).ok()?;
    let t0 = Instant::now();
    match client.get(PROBE_URL).send() {
        Ok(r) if r.status().as_u16() == 204 || r.status().is_success() => {
            Some(t0.elapsed().as_millis() as u64)
        }
        _ => None,
    }
}

/// 严格复核：用「用户真正会访问的站点」再测一次 —— 直接请求 Wallhaven 的公开 API，
/// 必须拿到 200 且响应是 JSON（含 `"data"`）才算过关。
/// 为什么不用 probe_via_proxy 那套「拿到 403 也算通」：公共代理里有一部分只能连上 TLS，
/// 实际转发请求时隧道会被重置；不严格复核，用户点了「可用」却搜不出结果，体验更糟。
pub fn verify(proxy: &str) -> bool {
    let Ok(client) = crate::http::build_client_ex(Some(proxy), Duration::from_secs(4), Duration::from_secs(8)) else {
        return false;
    };
    let url = "https://wallhaven.cc/api/v1/search?categories=111&purity=100&sorting=date_added&order=desc&page=1";
    match client.get(url).header("User-Agent", crate::http::DEFAULT_UA).send() {
        Ok(r) if r.status().as_u16() == 200 => match r.text() {
            Ok(body) => body.contains("\"data\""),
            Err(_) => false,
        },
        _ => false,
    }
}

/// 完整流程：拉列表 → 随机抽一批 → 并发测速 → 返回最快的 `RETURN_LIMIT` 个（可能少于 5 个）。
/// 全部失败时返回带人话的错误。
pub fn find_fastest() -> Result<Vec<Hit>, String> {
    let mut cands = fetch_candidates()?;
    shuffle(&mut cands);
    cands.truncate(MAX_CANDIDATES);
    let total = cands.len();
    if total == 0 {
        return Err("公开列表里没有解析到任何代理".to_string());
    }
    let cands = Arc::new(cands);
    let next = Arc::new(AtomicUsize::new(0));
    // 已经筛到几个可用节点：够了就让其它线程收手，不必把剩下的候选全测完
    let found = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel::<(u64, String)>();
    let mut handles = Vec::new();
    for _ in 0..WORKERS.min(total) {
        let cands = Arc::clone(&cands);
        let next = Arc::clone(&next);
        let found = Arc::clone(&found);
        let tx = tx.clone();
        handles.push(std::thread::spawn(move || loop {
            if found.load(Ordering::Relaxed) >= RETURN_LIMIT {
                break;
            }
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= cands.len() {
                break;
            }
            if found.load(Ordering::Relaxed) >= RETURN_LIMIT {
                break;
            }
            if let Some(ms) = probe(&cands[i]) {
                found.fetch_add(1, Ordering::Relaxed);
                let _ = tx.send((ms, cands[i].clone()));
            }
        }));
    }
    drop(tx);
    let mut hits: Vec<(u64, String)> = rx.iter().collect();
    for h in handles {
        let _ = h.join();
    }
    if hits.is_empty() {
        return Err(format!(
            "测了 {total} 个公开代理，没有一个能用（公共免费代理本来就不稳定），过一会儿再点一次试试"
        ));
    }
    hits.sort_by_key(|(ms, _)| *ms);
    Ok(hits
        .into_iter()
        .take(RETURN_LIMIT)
        .map(|(ms, proxy)| Hit { proxy, latency_ms: ms })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_private_and_junk() {
        let text = "\
# comment
1.2.3.4:8080
http://5.6.7.8:3128
9.10.11.12:80 # 带注释
10.0.0.1:8080
127.0.0.1:7890
192.168.1.2:8080
172.20.1.1:1080
not-a-proxy
1.2.3.4:99999
1.2.3.4:8080
socks5://13.14.15.16:1080
";
        let got = parse_list(text);
        assert_eq!(
            got,
            vec![
                "http://1.2.3.4:8080".to_string(),
                "http://5.6.7.8:3128".to_string(),
                "http://9.10.11.12:80".to_string(),
            ]
        );
    }

    #[test]
    fn parses_proxifly_style_lines() {
        let got = parse_list("http://8.8.4.4:8888\nhttp://8.8.8.8:3128\n");
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|p| p.starts_with("http://")));
    }

    #[test]
    fn empty_text_yields_empty() {
        assert!(parse_list("").is_empty());
        assert!(parse_list("   \n\n# only comments\n").is_empty());
    }

    #[test]
    #[ignore = "需要外网：手动 cargo test --lib live_find_fastest -- --ignored --nocapture"]
    fn live_find_fastest() {
        let t0 = Instant::now();
        let hits = find_fastest().expect("应该能筛到至少一个可用代理");
        assert!(!hits.is_empty());
        for h in &hits {
            println!(
                "  {} latency={}ms verify_wallhaven={} reprobe={:?}",
                h.proxy,
                h.latency_ms,
                verify(&h.proxy),
                probe(&h.proxy)
            );
        }
        println!(
            "hits({:?}) = {:?}",
            t0.elapsed(),
            hits.iter().map(|h| (&h.proxy, h.latency_ms)).collect::<Vec<_>>()
        );
    }
}
