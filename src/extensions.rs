//! ============================================================================
//! 扩展开发指南 —— 为「批量下载器」预留的渠道
//! ============================================================================
//!
//! 这个程序的内核并不是只为「壁纸」写的，整个下载链路是媒体无关的：
//!
//! ```text
//!   SearchRequest（搜索条件）
//!        │  BatchSource::search()
//!        ▼
//!   Vec<DownloadTask>（待下载条目：url / thumb_url / title / resolution / extension ...）
//!        │  http::download_with_retry()
//!        ▼
//!   本地文件（原子落盘 .part → 改名，自动去重、重试、并发）
//! ```
//!
//! ## 一、以后要加「新的壁纸 / 图片站」怎么做？
//!
//! 1. 在 `src/` 新建一个模块（参考 `src/unsplash.rs`：实现 `search()`，把站点结果
//!    映射为 `Vec<DownloadTask>`，并写至少一个解析/映射的单元测试）。
//! 2. 在 `src/sources.rs` 的 `search_sync()` 里加一个 `match` 分支。
//! 3. 在 `src/gui.rs` 的 `SOURCES` 表里加一行（名称、徽标、品牌配色、提示语、
//!    热门标签、网络分类 `CnAccess`、是否需要 Key、连通性检测地址）。
//! 4. 在 `src/main.rs` 的 `Commands` 枚举里加一个子命令，命令行和 GUI 就都能用了。
//!
//! ## 二、以后要加「素材 / 音频 / 视频」等其它批量下载渠道怎么做？
//!
//! 1. 在下面的 `MediaKind` 里确认媒体类型（素材 Material / 音频 Audio / 视频 Video）。
//! 2. 新建模块实现 `BatchSource` trait（见本文件），返回 `Vec<DownloadTask>` 即可，
//!    下载、并发、重试、断点去重全部复用 `crate::http` 和 GUI 的下载线程池。
//! 3. 在 `BatchRegistry::with_builtin_sources()` 旁边用 `registry.register(...)` 注册。
//! 4. 如果新媒体的字段超过 `DownloadTask`（例如音频时长、视频清晰度档位），
//!    直接给 `DownloadTask` 增加 `#[serde(default)]` 的新字段即可，旧数据不受影响。
//!
//! 设计原则：任何新渠道都只需要「搜索/解析」这一件事，下载与界面无需重写。
//! ============================================================================

use std::collections::HashMap;

use anyhow::Result;

use crate::common::DownloadTask;
use crate::sources::{self, SearchRequest};

/// 站点在常见中国大陆网络下的可达性分类（仅作经验提示，GUI 里可一键实测）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CnAccess {
    /// 国内一般可直接访问
    Direct,
    /// 通常需要代理（梯子）
    Proxy,
}

impl CnAccess {
    pub fn label(self) -> &'static str {
        match self {
            CnAccess::Direct => "国内一般直连",
            CnAccess::Proxy => "通常需要代理（梯子）",
        }
    }
}

/// 媒体类型：以后扩展素材、音频、视频等批量下载时在此登记。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaKind {
    /// 壁纸 / 图片（当前版本）
    Image,
    /// 设计素材（图标、插画、模板、3D 模型等）
    Material,
    /// 音频（音乐、音效、配音）
    Audio,
    /// 视频（片段、素材视频）
    Video,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Image => "壁纸 / 图片",
            MediaKind::Material => "设计素材",
            MediaKind::Audio => "音频",
            MediaKind::Video => "视频",
        }
    }
}

/// 一个可批量下载的「渠道」的统一接口。
///
/// 实现它只需要做一件事：把 `req` 翻译成目标站点的请求，并解析成 `Vec<DownloadTask>`。
/// 下载、重试、跳过已存在、并发调度由调用方统一负责。
pub trait BatchSource: Send + Sync {
    /// 与 `SearchRequest.source` 对应的唯一标识，例如 `"wallhaven"`。
    fn id(&self) -> &'static str;
    /// 展示名称。
    fn name(&self) -> &'static str;
    /// 该渠道产出的媒体类型。
    fn media_kind(&self) -> MediaKind;
    /// 执行一次搜索/列表抓取，返回待下载条目。
    fn search(&self, req: &SearchRequest) -> Result<Vec<DownloadTask>>;
}

/// 内置壁纸源的通用适配器：把 `sources::search_sync` 包装成 `BatchSource`。
pub struct BuiltinWallpaperSource {
    id: &'static str,
    name: &'static str,
}

impl BuiltinWallpaperSource {
    pub fn new(id: &'static str, name: &'static str) -> Self {
        Self { id, name }
    }
}

impl BatchSource for BuiltinWallpaperSource {
    fn id(&self) -> &'static str {
        self.id
    }
    fn name(&self) -> &'static str {
        self.name
    }
    fn media_kind(&self) -> MediaKind {
        MediaKind::Image
    }
    fn search(&self, req: &SearchRequest) -> Result<Vec<DownloadTask>> {
        let client = crate::http::build_client()?;
        sources::search_sync(&client, req)
    }
}

/// 动态壁纸（视频）渠道适配器：与图片渠道共用同一套下载引擎。
pub struct BuiltinVideoSource {
    id: &'static str,
    name: &'static str,
}

impl BuiltinVideoSource {
    pub fn new(id: &'static str, name: &'static str) -> Self {
        Self { id, name }
    }
}

impl BatchSource for BuiltinVideoSource {
    fn id(&self) -> &'static str {
        self.id
    }
    fn name(&self) -> &'static str {
        self.name
    }
    fn media_kind(&self) -> MediaKind {
        MediaKind::Video
    }
    fn search(&self, req: &SearchRequest) -> Result<Vec<DownloadTask>> {
        let client = crate::http::build_client()?;
        sources::search_sync(&client, req)
    }
}

/// 渠道注册表：GUI 与 CLI 之外的第三方扩展入口。
///
/// 以后要加素材站、音效站、视频站，只要实现 `BatchSource` 并 `register` 进来即可。
#[derive(Default)]
pub struct BatchRegistry {
    sources: HashMap<&'static str, Box<dyn BatchSource>>,
    order: Vec<&'static str>,
}

impl BatchRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册当前版本内置的 15 个来源（与 `gui::SOURCES` 一一对应）。
    pub fn with_builtin_sources() -> Self {
        let mut r = Self::new();
        let builtin: &[(&'static str, &'static str)] = &[
            ("wallhaven", "Wallhaven"),
            ("abyss", "Wallpaper Abyss"),
            ("backiee", "Backiee"),
            ("unsplash", "Unsplash"),
            ("pexels", "Pexels"),
            ("pixabay", "Pixabay"),
            ("simpledesktops", "Simple Desktops"),
            ("desktopography", "Desktopography"),
            ("interfacelift", "InterfaceLIFT"),
            ("konachan", "Konachan"),
            ("yande", "Yande.re"),
            ("bing", "必应每日一图"),
            ("picjumbo", "Picjumbo"),
            ("picsum", "Picsum 图库"),
        ];
        for (id, name) in builtin {
            r.register(Box::new(BuiltinWallpaperSource::new(id, name)));
        }
        // 动态壁纸（视频）渠道：下载链路完全相同，只是扩展名是 mp4
        r.register(Box::new(BuiltinVideoSource::new("mixkit", "Mixkit 动态壁纸")));
        r
    }

    /// 注册一个新的渠道（例如未来新增的素材/音频/视频源）。
    pub fn register(&mut self, src: Box<dyn BatchSource>) {
        let id = src.id();
        if !self.sources.contains_key(id) {
            self.order.push(id);
        }
        self.sources.insert(id, src);
    }

    pub fn get(&self, id: &str) -> Option<&dyn BatchSource> {
        self.sources.get(id).map(|b| b.as_ref())
    }

    pub fn list(&self) -> Vec<(&'static str, &'static str, MediaKind)> {
        self.order
            .iter()
            .filter_map(|id| self.sources.get(id))
            .map(|s| (s.id(), s.name(), s.media_kind()))
            .collect()
    }

    pub fn search(&self, req: &SearchRequest) -> Result<Vec<DownloadTask>> {
        match self.sources.get(req.source.as_str()) {
            Some(s) => s.search(req),
            None => anyhow::bail!("未注册的下载渠道：{}", req.source),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_registry_has_all_fifteen_sources() {
        let reg = BatchRegistry::with_builtin_sources();
        let list = reg.list();
        assert_eq!(list.len(), 15);
        for id in [
            "wallhaven",
            "abyss",
            "backiee",
            "unsplash",
            "pexels",
            "pixabay",
            "simpledesktops",
            "desktopography",
            "interfacelift",
            "konachan",
            "yande",
        ] {
            let s = reg.get(id).expect("source registered");
            assert_eq!(s.media_kind(), MediaKind::Image);
        }
        // 免 Key 直连的图片/素材源
        assert_eq!(reg.get("bing").unwrap().media_kind(), MediaKind::Image);
        assert_eq!(reg.get("picjumbo").unwrap().media_kind(), MediaKind::Image);
        assert_eq!(reg.get("picsum").unwrap().media_kind(), MediaKind::Image);
        // 动态壁纸
        assert_eq!(reg.get("mixkit").unwrap().media_kind(), MediaKind::Video);
    }

    #[test]
    fn unknown_source_is_reported() {
        let reg = BatchRegistry::with_builtin_sources();
        let req = SearchRequest {
            source: "nope".into(),
            ..Default::default()
        };
        assert!(reg.search(&req).is_err());
    }

    #[test]
    fn cn_access_labels() {
        assert_eq!(CnAccess::Direct.label(), "国内一般直连");
        assert_eq!(CnAccess::Proxy.label(), "通常需要代理（梯子）");
        assert_eq!(MediaKind::Audio.label(), "音频");
    }
}