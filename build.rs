//! 构建脚本：仓库里不提交约 17 MB 的中文字体（GitHub 网页端提交大文件不方便），
//! 首次 `cargo build` 时如果 `assets/fonts/` 下没有字体，就自动从上游 noto-cjk 仓库下载并校验 SHA-256。
//!
//! * 正常联网：自动下载，一次即可，之后命中本地文件直接跳过；
//! * 离线 / 下载失败：按报错里的地址手动下载两个字体放进 `assets/fonts/` 即可；
//! * 已经手动放了字体：只要哈希对得上，完全不会联网。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// (文件名, SHA-256, noto-cjk 仓库里的相对路径)
const FONTS: &[(&str, &str, &str)] = &[
    (
        "NotoSansSC-Regular.otf",
        "faa6c9df652116dde789d351359f3d7e5d2285a2b2a1f04a2d7244df706d5ea9",
        "Sans/SubsetOTF/SC/NotoSansSC-Regular.otf",
    ),
    (
        "NotoSansSC-Bold.otf",
        "c6cb5a93abaa9edc8ee7463b7ebb7f42d618d40e6ed2f7a5371c97b0b64767c0",
        "Sans/SubsetOTF/SC/NotoSansSC-Bold.otf",
    ),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/fonts");
    let dir = PathBuf::from("assets/fonts");
    let _ = fs::create_dir_all(&dir);
    for (name, sha, upstream) in FONTS {
        let dest = dir.join(name);
        if valid(&dest, sha) {
            continue;
        }
        if let Err(e) = fetch_with_fallback(sha, upstream, &dest) {
            panic!(
                "缺少中文字体 {name}，自动下载失败：{e}\n\
                 请手动下载 https://raw.githubusercontent.com/notofonts/noto-cjk/main/{upstream}\n\
                 保存为 {} 后重新编译。",
                dest.display()
            );
        }
    }
}

/// 文件存在且 SHA-256 与预期一致
fn valid(p: &Path, sha: &str) -> bool {
    match fs::read(p) {
        Ok(d) => sha256_hex(&d) == sha,
        Err(_) => false,
    }
}

/// 依次尝试多个镜像；下载到临时文件、校验通过后才改名成正式文件（避免半截文件冒充字体）
fn fetch_with_fallback(sha: &str, upstream: &str, dest: &Path) -> Result<(), String> {
    let urls = [
        format!("https://raw.githubusercontent.com/notofonts/noto-cjk/main/{upstream}"),
        format!("https://github.com/notofonts/noto-cjk/raw/main/{upstream}"),
    ];
    let tmp = dest.with_file_name(format!(
        "{}.part",
        dest.file_name().and_then(|n| n.to_str()).unwrap_or("font.otf")
    ));
    let mut errs: Vec<String> = Vec::new();
    for url in urls {
        let _ = fs::remove_file(&tmp);
        match download(&url, &tmp) {
            Ok(()) => {
                if valid(&tmp, sha) {
                    fs::rename(&tmp, dest).map_err(|e| format!("改名失败：{e}"))?;
                    return Ok(());
                }
                errs.push(format!("{url} 下载到的文件校验不匹配"));
            }
            Err(e) => errs.push(format!("{url}：{e}")),
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(errs.join("；"))
}

fn download(url: &str, dest: &Path) -> Result<(), String> {
    // 1) curl：Windows 10 1803+ / macOS / Linux 都自带
    let ok = Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "20", "--max-time", "300", "-o"])
        .arg(dest)
        .arg(url)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok && dest.is_file() {
        return Ok(());
    }
    // 2) Windows 上万一没有 curl，退回 PowerShell
    #[cfg(windows)]
    {
        let ps = format!(
            "$ProgressPreference='SilentlyContinue'; Invoke-WebRequest -Uri '{url}' -OutFile '{}'",
            dest.display()
        );
        let ok = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok && dest.is_file() {
            return Ok(());
        }
    }
    #[cfg(not(windows))]
    let _ = url;
    Err("curl 下载失败".to_string())
}

/// 纯 Rust 的 SHA-256（只给构建脚本校验字体用，不引入额外依赖）
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    // 填充：0x80 + 若干 0 + 64 位大端长度
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(64);
    for v in h {
        out.push_str(&format!("{v:08x}"));
    }
    out
}