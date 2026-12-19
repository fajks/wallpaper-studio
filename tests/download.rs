use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use wallpaper_dl::common::DownloadTask;
use wallpaper_dl::http::{build_client, download_all};

/// 起一个只回应固定次数的极简 HTTP 服务，返回 (base_url, 线程句柄)。
fn spawn_server(body: Vec<u8>, content_type: &'static str, requests: usize) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for _ in 0..requests {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}"), handle)
}

fn temp_out(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("wpdl-it-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn downloads_saves_and_skips_existing() {
    // 构造一张假的 JPEG：以 FFD8 开头、超过 1KB 的最小内容
    let mut body = vec![0xFFu8, 0xD8, 0xFF, 0xE0];
    body.extend(std::iter::repeat(0xABu8).take(5000));
    body.extend_from_slice(&[0xFF, 0xD9]);

    let (base, handle) = spawn_server(body.clone(), "image/jpeg", 1);
    let client = build_client().unwrap();
    let out = temp_out("ok");

    let task = DownloadTask {
        source: "wallhaven".into(),
        id: "unit1".into(),
        title: Some("Test Wallpaper".into()),
        image_url: format!("{base}/wallhaven-unit1.jpg"),
        ext: "jpg".into(),
        resolution: Some("3840x2160".into()),
        referer: Some("https://wallhaven.cc/".into()),
        thumb_url: None,
        page_url: None,
    };

    let stats = download_all(&client, vec![task.clone()], &out, 2, false).unwrap();
    assert_eq!(stats.downloaded, 1);
    assert_eq!(stats.skipped, 0);
    assert_eq!(stats.failed, 0);

    let saved = out.join("wallhaven_unit1_test-wallpaper.jpg");
    assert!(saved.exists(), "应为 wallhaven_unit1_test-wallpaper.jpg");
    assert_eq!(fs::read(&saved).unwrap(), body);
    assert!(!out.join("wallhaven_unit1_test-wallpaper.jpg.part").exists());

    // 第二次运行：不发起任何请求（服务端只回应 1 次），直接跳过
    let stats2 = download_all(&client, vec![task], &out, 2, false).unwrap();
    assert_eq!(stats2.downloaded, 0);
    assert_eq!(stats2.skipped, 1);
    handle.join().unwrap();
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn html_error_page_is_not_saved_as_image() {
    let body = b"<html><body>Just a moment...</body></html>".to_vec();
    let (base, handle) = spawn_server(body, "text/html", 3); // 3 次尝试均失败
    let client = build_client().unwrap();
    let out = temp_out("html");

    let task = DownloadTask {
        source: "backiee".into(),
        id: "42".into(),
        title: None,
        image_url: format!("{base}/static/wallpapers/3840x2160/42.jpg"),
        ext: "jpg".into(),
        resolution: None,
        referer: None,
        thumb_url: None,
        page_url: None,
    };
    let stats = download_all(&client, vec![task], &out, 1, false).unwrap();
    assert_eq!(stats.downloaded, 0);
    assert_eq!(stats.failed, 1);
    assert!(!out.join("backiee_42_wallpaper.jpg").exists());
    assert!(!out.join("backiee_42_wallpaper.jpg.part").exists());
    handle.join().unwrap();
    let _ = fs::remove_dir_all(&out);
}