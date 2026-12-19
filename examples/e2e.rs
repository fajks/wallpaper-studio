//! 开发期端到端自检：真实联网跑通「搜索 → 下载」全链路（不参与 GUI 运行）。
//!
//! 用法：`cargo run --example e2e -- bing mixkit`
//! 会把结果下载到 `/tmp/wpdl_e2e`（Windows 下用系统临时目录），并打印每个事件的字节数。

use std::path::PathBuf;
use std::sync::mpsc;

use wallpaper_dl::downloader::{self, Event};
use wallpaper_dl::sources::SearchRequest;
use wallpaper_dl::{common::plan_filename, http, sources};

fn main() {
    let which: Vec<String> = std::env::args().skip(1).collect();
    let which = if which.is_empty() {
        vec!["bing".to_string()]
    } else {
        which
    };
    let out = std::env::temp_dir().join("wpdl_e2e");
    std::fs::create_dir_all(&out).unwrap();
    println!("输出目录：{}", out.display());

    let client = match http::build_client() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("客户端创建失败：{e:#}");
            return;
        }
    };

    for src in which {
        let req = SearchRequest {
            source: src.clone(),
            query: if src == "mixkit" { "".into() } else { "".into() },
            limit: 2,
            pages: 1,
            image_type: if src == "mixkit" { "nature".into() } else { "".into() },
            order: if src == "bing" { "zh-CN".into() } else { "".into() },
            ..Default::default()
        };
        println!("\n=== [{src}] 搜索 ===");
        let tasks = match sources::search_sync(&client, &req) {
            Ok(t) => t,
            Err(e) => {
                println!("  搜索失败：{e:#}");
                continue;
            }
        };
        println!("  拿到 {} 条", tasks.len());
        for t in tasks.iter().take(3) {
            println!(
                "  · {} | {} | {} | {}",
                t.id,
                t.resolution.clone().unwrap_or_default(),
                t.ext,
                t.image_url
            );
        }
        if tasks.is_empty() {
            continue;
        }

        let specs: Vec<downloader::Spec> = tasks
            .iter()
            .map(|t| downloader::Spec::new(t.clone(), plan_filename(t)))
            .collect();
        let (tx, rx) = mpsc::channel::<Event>();
        let engine = downloader::start(specs, PathBuf::from(&out), 2, None, tx, None);
        let mut done = 0;
        for ev in rx {
            match ev {
                Event::Progress { idx, got, total, speed } => {
                    if got > 0 && done < 6 {
                        println!(
                            "  [{}] {}/{}  {}/s  {}",
                            idx,
                            downloader::fmt_bytes(got),
                            total.map(downloader::fmt_bytes).unwrap_or_else(|| "?".into()),
                            downloader::fmt_bytes(speed as u64),
                            downloader::eta_text(got, total, speed)
                        );
                    }
                }
                Event::Done { idx, bytes, path } => {
                    done += 1;
                    println!("  ✔ [{}] {} → {}", idx, downloader::fmt_bytes(bytes), path.display());
                }
                Event::Skipped { idx, path } => println!("  ↷ [{}] 已存在 {}", idx, path.display()),
                Event::Failed { idx, reason, retryable } => {
                    println!("  ✘ [{}] {}（可重试={retryable}）", idx, reason)
                }
                Event::Canceled(i) => println!("  ⊘ [{}] 已取消", i),
                Event::Started(_) => {}
                Event::Finished { ok, skipped, failed, canceled } => {
                    println!(
                        "  —— 结束：成功 {ok} 跳过 {skipped} 失败 {failed} 取消 {canceled}"
                    );
                    break;
                }
            }
        }
        drop(engine);
    }
    println!("\n目录内容：");
    if let Ok(rd) = std::fs::read_dir(&out) {
        for e in rd.flatten() {
            let md = e.metadata().ok();
            println!(
                "  {}  {}",
                downloader::fmt_bytes(md.map(|m| m.len()).unwrap_or(0)),
                e.file_name().to_string_lossy()
            );
        }
    }
}