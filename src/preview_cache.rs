//! 视频预览缓存管理。
//!
//! 动态壁纸的「预览播放」会先把 mp4 下到本机再交给系统播放器（egui 不做视频解码）。
//! 如果只管下不管收，预览一次就留一个文件，越攒越多。这里统一收口：
//!
//! * 存放在下载文件夹下的 `.preview-cache/` 子目录 —— 跟着用户选的盘走，
//!   不会偷偷往系统盘（`%TEMP%`）里堆文件；本地库扫描只看文件、跳过子目录，不会把它当壁纸列出来。
//! * 启动时清掉超过 [`MAX_AGE`] 没再动过的文件；总量超过 [`MAX_BYTES`] 时按最久未用逐个淘汰。
//! * 同一个视频再次预览会直接复用已缓存的文件（不重复下载）。
//! * 想留着用：在预览弹层点「保留到下载文件夹」，文件会被挪进正式目录并改成规范文件名。
//! * v0.6.0 把预览文件放在系统临时目录的 `wallpaper-dl-preview/` 里，启动时用 [`clear_legacy`] 整体清掉。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// 下载文件夹下存放预览缓存的子目录名
pub const DIR_NAME: &str = ".preview-cache";
/// 超过这个时间没被动过的预览文件会被清掉
pub const MAX_AGE: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// 预览缓存总量上限；超过时把最久没用的先删掉
pub const MAX_BYTES: u64 = 600 * 1024 * 1024;
/// 旧版本（v0.6.0）留在系统临时目录里的预览目录名
pub const LEGACY_TEMP_DIR: &str = "wallpaper-dl-preview";
/// 下载中的半成品后缀（下完再改名成正式文件，避免把半截文件当缓存复用）
pub const PART_SUFFIX: &str = ".part";

/// 缓存目录概况
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stat {
    pub files: usize,
    pub bytes: u64,
}

/// 下载文件夹对应的缓存目录（只算路径，不创建）。
pub fn dir_for(out_dir: &Path) -> PathBuf {
    out_dir.join(DIR_NAME)
}

/// 真正要用的缓存目录：优先下载文件夹下的 `.preview-cache/`，
/// 建不出来（比如下载目录在拔掉的移动硬盘上）就退回系统临时目录，保证预览不会因此失败。
pub fn resolve_dir(out_dir: &Path) -> PathBuf {
    let d = dir_for(out_dir);
    if fs::create_dir_all(&d).is_ok() {
        return d;
    }
    let fallback = std::env::temp_dir().join(LEGACY_TEMP_DIR);
    let _ = fs::create_dir_all(&fallback);
    fallback
}

/// 给某个视频生成稳定的缓存文件名（同一个 key 每次算出来都一样，才能复用）
pub fn file_name_for(key: &str, ext: &str) -> String {
    let ext = if ext.trim().is_empty() { "mp4" } else { ext.trim() };
    format!("preview-{}.{}", crate::common::slugify(key, 48), ext)
}

/// 列出目录里的文件：(路径, 大小, 修改时间)。子目录、读不到的文件都忽略。
fn list_files(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        let Ok(md) = ent.metadata() else { continue };
        if !md.is_file() {
            continue;
        }
        let mtime = md.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        out.push((p, md.len(), mtime));
    }
    out
}

/// 统计目录里现有多少预览文件、占多少空间
pub fn stat(dir: &Path) -> Stat {
    let mut s = Stat::default();
    for (_, bytes, _) in list_files(dir) {
        s.files += 1;
        s.bytes += bytes;
    }
    s
}

/// 清空缓存目录里的全部文件，返回释放的字节数（删不掉的，比如播放器正占用，跳过并如实不计）
pub fn clear(dir: &Path) -> u64 {
    let mut freed = 0u64;
    for (p, bytes, _) in list_files(dir) {
        if fs::remove_file(&p).is_ok() {
            freed += bytes;
        }
    }
    freed
}

/// 清理目录：
/// 1. 先删掉超过 `max_age` 没被改动的文件；
/// 2. 剩下的总量如果仍大于 `max_bytes`，按修改时间从旧到新删，直到不超；
/// `keep` 指定的那个文件无论如何都不删（正在预览的那个）。
///
/// 返回释放的字节数。目录不存在时直接返回 0。
pub fn sweep(dir: &Path, max_age: Duration, max_bytes: u64, keep: Option<&Path>) -> u64 {
    let now = SystemTime::now();
    let mut freed = 0u64;
    let mut remain: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    for (p, size, mtime) in list_files(dir) {
        let is_keep = keep.map(|k| k == p.as_path()).unwrap_or(false);
        let age = now.duration_since(mtime).unwrap_or(Duration::ZERO);
        if !is_keep && age > max_age {
            if fs::remove_file(&p).is_ok() {
                freed += size;
                continue;
            }
        }
        remain.push((p, size, mtime));
    }
    let mut total: u64 = remain.iter().map(|x| x.1).sum();
    if total > max_bytes {
        remain.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
        for (p, size, _) in remain {
            if total <= max_bytes {
                break;
            }
            let is_keep = keep.map(|k| k == p.as_path()).unwrap_or(false);
            if is_keep {
                continue;
            }
            if fs::remove_file(&p).is_ok() {
                freed += size;
                total -= size;
            }
        }
    }
    freed
}

/// 把 v0.6.0 留在系统临时目录里的预览文件整体清掉（返回释放字节数）。
/// 只动我们自己命名的 `wallpaper-dl-preview` 目录，其它临时文件一概不碰。
pub fn clear_legacy() -> u64 {
    let dir = std::env::temp_dir().join(LEGACY_TEMP_DIR);
    if !dir.is_dir() {
        return 0;
    }
    let freed = clear(&dir);
    let _ = fs::remove_dir(&dir); // 空了才能删掉；删不掉也无所谓
    freed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "wpdl-pv-test-{}-{}-{}",
            tag,
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_file(dir: &Path, name: &str, bytes: usize) -> PathBuf {
        let p = dir.join(name);
        let mut f = fs::File::create(&p).unwrap();
        f.write_all(&vec![b'x'; bytes]).unwrap();
        p
    }

    #[test]
    fn file_name_is_stable_and_safe() {
        let a = file_name_for("mixkit_12345", "mp4");
        let b = file_name_for("mixkit_12345", "mp4");
        assert_eq!(a, b);
        assert!(a.starts_with("preview-"));
        assert!(a.ends_with(".mp4"));
        assert!(!a.contains('/') && !a.contains('\\') && !a.contains(':'));
        assert_eq!(file_name_for("abc", ""), "preview-abc.mp4");
    }

    #[test]
    fn stat_and_clear() {
        let d = tmp_dir("stat");
        write_file(&d, "a.mp4", 1000);
        write_file(&d, "b.mp4", 2000);
        let s = stat(&d);
        assert_eq!(s.files, 2);
        assert_eq!(s.bytes, 3000);
        let freed = clear(&d);
        assert_eq!(freed, 3000);
        assert_eq!(stat(&d), Stat::default());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sweep_by_age_keeps_the_active_file() {
        let d = tmp_dir("age");
        write_file(&d, "a.mp4", 100);
        let keep = write_file(&d, "b.mp4", 200);
        // max_age = 0：所有「没被 keep 的文件」都算过期
        let freed = sweep(&d, Duration::ZERO, MAX_BYTES, Some(&keep));
        assert_eq!(freed, 100);
        assert!(!d.join("a.mp4").exists());
        assert!(keep.exists(), "正在预览的文件不能被清掉");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sweep_by_budget_evicts_oldest_first() {
        let d = tmp_dir("budget");
        let old = write_file(&d, "old.mp4", 400);
        std::thread::sleep(Duration::from_millis(30));
        let mid = write_file(&d, "mid.mp4", 400);
        std::thread::sleep(Duration::from_millis(30));
        let new = write_file(&d, "new.mp4", 400);
        // 总量 1200，上限 800 → 只该淘汰最旧的 old.mp4
        let freed = sweep(&d, Duration::from_secs(3600), 800, None);
        assert_eq!(freed, 400);
        assert!(!old.exists());
        assert!(mid.exists());
        assert!(new.exists());
        // 上限 500 且新文件正在用 → 只能删 mid，不能删 new
        let freed = sweep(&d, Duration::from_secs(3600), 500, Some(&new));
        assert_eq!(freed, 400);
        assert!(!mid.exists());
        assert!(new.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sweep_missing_dir_is_noop() {
        let d = std::env::temp_dir().join("wpdl-pv-test-not-exist-xyz");
        assert_eq!(sweep(&d, Duration::ZERO, 0, None), 0);
        assert_eq!(stat(&d), Stat::default());
        assert_eq!(clear(&d), 0);
    }
}