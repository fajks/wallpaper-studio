use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontFamily, FontId, Layout, Margin, Pos2,
    Rect, Response, RichText, Rounding, Sense, Shadow, Stroke, TextureHandle, TextureOptions, Ui, Vec2,
};
use serde::{Deserialize, Serialize};

use crate::common::{dedupe_key, plan_filename, DownloadTask, MediaKind};
use crate::downloader::{self, Engine};
use crate::free_proxy;
use crate::http;
use crate::preview_cache;
use crate::sources::{self, ApiKeys, SearchRequest};

// ============================== 颜色与字体 ==============================

const BG: Color32 = Color32::from_rgb(22, 22, 23);
const PANEL: Color32 = Color32::from_rgb(28, 28, 30);
const CARD: Color32 = Color32::from_rgb(44, 44, 46);
const TEXT: Color32 = Color32::from_rgb(245, 245, 247);
const TEXT_SOFT: Color32 = Color32::from_rgb(229, 229, 234);
const MUTED: Color32 = Color32::from_rgb(152, 152, 157);
const FAINT: Color32 = Color32::from_rgb(110, 110, 115);
const ACCENT: Color32 = Color32::from_rgb(10, 132, 255);
const ACCENT_SOFT: Color32 = Color32::from_rgb(100, 195, 255);
#[allow(dead_code)]
const ACCENT2: Color32 = Color32::from_rgb(191, 90, 242);
const CYAN: Color32 = Color32::from_rgb(100, 210, 255);
const OK: Color32 = Color32::from_rgb(48, 209, 88);
const WARN: Color32 = Color32::from_rgb(255, 214, 10);
const ERR: Color32 = Color32::from_rgb(255, 69, 58);
const INDIGO: Color32 = Color32::from_rgb(94, 92, 230);
const SEP: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 16);

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn white_a(a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, a)
}

fn with_alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

const FONT_BYTES_REGULAR: &[u8] = include_bytes!("../assets/fonts/NotoSansSC-Regular.otf");
const FONT_BYTES_BOLD: &[u8] = include_bytes!("../assets/fonts/NotoSansSC-Bold.otf");

fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("noto_sc".to_owned(), egui::FontData::from_static(FONT_BYTES_REGULAR));
    fonts
        .font_data
        .insert("noto_sc_bold".to_owned(), egui::FontData::from_static(FONT_BYTES_BOLD));
    if let Some(f) = fonts.families.get_mut(&FontFamily::Proportional) {
        f.insert(0, "noto_sc".to_owned());
    }
    if let Some(f) = fonts.families.get_mut(&FontFamily::Monospace) {
        f.push("noto_sc".to_owned());
    }
    let mut bold_family = vec!["noto_sc_bold".to_owned(), "noto_sc".to_owned()];
    if let Some(prop) = fonts.families.get(&FontFamily::Proportional) {
        bold_family.extend(prop.iter().cloned());
    }
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), bold_family);
    ctx.set_fonts(fonts);
}

fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(28, 28, 30);
    v.faint_bg_color = Color32::from_rgb(44, 44, 46);
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = with_alpha(ACCENT, 150);
    v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.hyperlink_color = ACCENT_SOFT;
    v.widgets.noninteractive.bg_fill = CARD;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, white_a(16));
    v.widgets.noninteractive.rounding = Rounding::same(9.0);
    v.widgets.inactive.bg_fill = white_a(22);
    v.widgets.inactive.weak_bg_fill = white_a(22);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, white_a(24));
    v.widgets.inactive.rounding = Rounding::same(9.0);
    v.widgets.hovered.bg_fill = white_a(32);
    v.widgets.hovered.weak_bg_fill = white_a(32);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, rgba(100, 195, 255, 130));
    v.widgets.hovered.rounding = Rounding::same(9.0);
    v.widgets.active.bg_fill = white_a(48);
    v.widgets.active.weak_bg_fill = white_a(48);
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, rgba(100, 195, 255, 180));
    v.widgets.active.rounding = Rounding::same(9.0);
    v.widgets.open.bg_fill = white_a(28);
    v.widgets.open.weak_bg_fill = white_a(28);
    v.widgets.open.rounding = Rounding::same(9.0);
    v.window_rounding = Rounding::same(14.0);
    v.window_stroke = Stroke::new(1.0_f32, white_a(30));
    v.window_shadow = Shadow {
        offset: vec2(0.0, 18.0),
        blur: 44.0,
        spread: 0.0,
        color: Color32::from_black_alpha(150),
    };
    v.popup_shadow = v.window_shadow;
    v.indent_has_left_vline = false;
    style.visuals = v;
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.floating = true;
    style.spacing.combo_width = 110.0;
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::new(13.5, FontFamily::Proportional));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::new(11.5, FontFamily::Proportional));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, bold(22.0));
    ctx.set_style(style);
}

// ============================== 站点元数据 ==============================

#[derive(Clone, Copy)]
struct SourceInfo {
    id: &'static str,
    name: &'static str,
    badge: &'static str,
    c1: Color32,
    c2: Color32,
    ph: &'static str,
    no_query: bool,
    tags: &'static [&'static str],
    /// 常见中国大陆网络下的可达性分类（仅作提示，界面里可一键实测）
    access: crate::extensions::CnAccess,
    /// 是否必须填写 API Key
    needs_key: bool,
    /// 是否可选填写 API Key
    #[allow(dead_code)]
    key_optional: bool,
    /// 连通性检测用的站点地址
    host: &'static str,
    /// 产出的是静态图还是动态壁纸（视频）
    media: MediaKind,
}

use crate::extensions::CnAccess;

const SOURCES: &[SourceInfo] = &[
    // 国内可直连、且不需要 Key 的优先排在最上面
    SourceInfo { id: "bing", name: "必应每日一图", badge: "BG", c1: Color32::from_rgb(0, 120, 212), c2: Color32::from_rgb(80, 190, 255), ph: "免 Key · 国内直连：每天一张 4K 风景，直接浏览即可", no_query: true,
        tags: &[],
        access: CnAccess::Direct, needs_key: false, key_optional: false, host: "https://cn.bing.com/", media: MediaKind::Image },
    SourceInfo { id: "wallhaven", name: "Wallhaven", badge: "WH", c1: Color32::from_rgb(245, 158, 11), c2: Color32::from_rgb(239, 68, 68), ph: "搜索标签，如 cyberpunk、anime、landscape…", no_query: false,
        tags: &["cyberpunk", "anime", "landscape", "nature", "city", "space", "minimal", "abstract", "fantasy", "car", "game", "pixel art"],
        access: CnAccess::Proxy, needs_key: false, key_optional: true, host: "https://wallhaven.cc/", media: MediaKind::Image },
    SourceInfo { id: "abyss", name: "Wallpaper Abyss", badge: "AB", c1: Color32::from_rgb(139, 92, 246), c2: Color32::from_rgb(236, 72, 153), ph: "搜索关键词，如 naruto、mountain（搜索需 Key）", no_query: false,
        tags: &["naruto", "anime", "mountain", "space", "nature", "fantasy", "car", "game", "minimal", "abstract", "city", "sunset"],
        access: CnAccess::Direct, needs_key: false, key_optional: true, host: "https://api.alphacoders.com/", media: MediaKind::Image },
    SourceInfo { id: "backiee", name: "Backiee", badge: "BK", c1: Color32::from_rgb(20, 184, 166), c2: Color32::from_rgb(14, 165, 233), ph: "搜索标签，如 space、car、nature…", no_query: false,
        tags: &["space", "city", "nature", "car", "anime", "minimal", "abstract", "summer", "night", "mountain", "ocean", "abstract"],
        access: CnAccess::Proxy, needs_key: false, key_optional: false, host: "https://backiee.com/search/new", media: MediaKind::Image },
    SourceInfo { id: "unsplash", name: "Unsplash", badge: "UN", c1: Color32::from_rgb(71, 85, 105), c2: Color32::from_rgb(148, 163, 184), ph: "搜索关键词，如 misty forest、minimal desk…", no_query: false,
        tags: &["mountain", "ocean", "forest", "minimal", "city", "night", "desert", "sky", "abstract", "coffee", "snow", "road"],
        access: CnAccess::Proxy, needs_key: true, key_optional: false, host: "https://unsplash.com/", media: MediaKind::Image },
    SourceInfo { id: "pexels", name: "Pexels", badge: "PX", c1: Color32::from_rgb(34, 197, 94), c2: Color32::from_rgb(13, 148, 136), ph: "搜索关键词，如 city night、coffee…", no_query: false,
        tags: &["nature", "city", "night", "ocean", "forest", "minimal", "desert", "mountain", "sky", "street", "beach", "flower"],
        access: CnAccess::Direct, needs_key: true, key_optional: false, host: "https://api.pexels.com/", media: MediaKind::Image },
    SourceInfo { id: "pixabay", name: "Pixabay", badge: "PB", c1: Color32::from_rgb(16, 185, 129), c2: Color32::from_rgb(132, 204, 22), ph: "搜索关键词，如 sunset、flowers…", no_query: false,
        tags: &["sunset", "flowers", "nature", "mountain", "space", "city", "ocean", "forest", "car", "abstract", "winter", "sky"],
        access: CnAccess::Direct, needs_key: true, key_optional: false, host: "https://pixabay.com/api/", media: MediaKind::Image },
    SourceInfo { id: "mixkit", name: "Mixkit 动态壁纸", badge: "MX", c1: Color32::from_rgb(124, 58, 237), c2: Color32::from_rgb(236, 72, 153), ph: "免 Key · 动态壁纸（mp4）：可输入关键词，也可直接在筛选里选分类", no_query: false,
        tags: &["nature", "city", "abstract", "sea", "sky", "night", "sunset", "rain", "space", "forest", "animal", "car"],
        access: CnAccess::Direct, needs_key: false, key_optional: false, host: "https://mixkit.co/free-stock-video/", media: MediaKind::Video },
    SourceInfo { id: "picjumbo", name: "Picjumbo", badge: "PJ", c1: Color32::from_rgb(236, 108, 68), c2: Color32::from_rgb(245, 158, 11), ph: "免 Key · 国内直连：点下面的中文标签逛分类（森林 / 山景 / 城市 / 咖啡 / 美食…）", no_query: true,
        tags: &["forest", "mountains", "nature", "city", "coffee", "food", "desk", "architecture", "autumn", "abstract", "office", "free-4k-wallpapers"],
        access: CnAccess::Direct, needs_key: false, key_optional: false, host: "https://picjumbo.com/", media: MediaKind::Material },
    SourceInfo { id: "picsum", name: "Picsum 图库", badge: "PS", c1: Color32::from_rgb(14, 165, 233), c2: Color32::from_rgb(99, 102, 241), ph: "免 Key · 国内直连：Unsplash 精选照片，直接翻页浏览（该接口不支持关键词）", no_query: true, tags: &[],
        access: CnAccess::Direct, needs_key: false, key_optional: false, host: "https://picsum.photos/", media: MediaKind::Image },
    SourceInfo { id: "simpledesktops", name: "Simple Desktops", badge: "SD", c1: Color32::from_rgb(244, 63, 94), c2: Color32::from_rgb(249, 115, 22), ph: "该来源直接浏览精选列表，无需关键词", no_query: true, tags: &[],
        access: CnAccess::Proxy, needs_key: false, key_optional: false, host: "https://simpledesktops.com/", media: MediaKind::Image },
    SourceInfo { id: "desktopography", name: "Desktopography", badge: "DG", c1: Color32::from_rgb(6, 182, 212), c2: Color32::from_rgb(99, 102, 241), ph: "该来源直接浏览精选列表，无需关键词", no_query: true, tags: &[],
        access: CnAccess::Proxy, needs_key: false, key_optional: false, host: "https://desktopography.net/", media: MediaKind::Image },
    SourceInfo { id: "interfacelift", name: "InterfaceLIFT", badge: "IF", c1: Color32::from_rgb(59, 130, 246), c2: Color32::from_rgb(139, 92, 246), ph: "该来源直接浏览列表，可在筛选里选分辨率", no_query: true, tags: &[],
        access: CnAccess::Proxy, needs_key: false, key_optional: false, host: "https://interfacelift.com/", media: MediaKind::Image },
    SourceInfo { id: "konachan", name: "Konachan", badge: "KC", c1: Color32::from_rgb(236, 72, 153), c2: Color32::from_rgb(168, 85, 247), ph: "搜索标签，如 landscape、sky、original…", no_query: false,
        tags: &["landscape", "sky", "original", "scenery", "cloud", "night", "star", "city", "water", "forest", "sunset", "moon"],
        access: CnAccess::Proxy, needs_key: false, key_optional: false, host: "https://konachan.com/", media: MediaKind::Image },
    SourceInfo { id: "yande", name: "Yande.re", badge: "YD", c1: Color32::from_rgb(249, 115, 22), c2: Color32::from_rgb(220, 38, 38), ph: "搜索标签，如 scenery、original…", no_query: false,
        tags: &["scenery", "original", "landscape", "sky", "cloud", "night", "star", "water", "forest", "city", "sunset", "moon"],
        access: CnAccess::Proxy, needs_key: false, key_optional: false, host: "https://yande.re/", media: MediaKind::Image },
];

fn source_by_id(id: &str) -> &'static SourceInfo {
    let norm = match id {
        "alphacoders" | "wallpaperabyss" => "abyss",
        "yandere" | "yande.re" => "yande",
        "simple" => "simpledesktops",
        other => other,
    };
    SOURCES.iter().find(|s| s.id == norm).unwrap_or(&SOURCES[0])
}

// ============================== 配置持久化 ==============================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SavedKeys {
    #[serde(default)]
    unsplash: String,
    #[serde(default)]
    pexels: String,
    #[serde(default)]
    pixabay: String,
    #[serde(default)]
    alphacoders: String,
    #[serde(default)]
    wallhaven: String,
}

impl SavedKeys {
    fn to_api(&self) -> ApiKeys {
        ApiKeys {
            unsplash: self.unsplash.clone(),
            pexels: self.pexels.clone(),
            pixabay: self.pixabay.clone(),
            alphacoders: self.alphacoders.clone(),
            wallhaven: self.wallhaven.clone(),
        }
    }
    fn get(&self, key: &str) -> &str {
        match key {
            "unsplash" => &self.unsplash,
            "pexels" => &self.pexels,
            "pixabay" => &self.pixabay,
            "alphacoders" => &self.alphacoders,
            "wallhaven" => &self.wallhaven,
            _ => "",
        }
    }
    #[allow(dead_code)]
    fn get_mut(&mut self, key: &str) -> &mut String {
        match key {
            "unsplash" => &mut self.unsplash,
            "pexels" => &mut self.pexels,
            "pixabay" => &mut self.pixabay,
            "alphacoders" => &mut self.alphacoders,
            "wallhaven" => &mut self.wallhaven,
            _ => &mut self.wallhaven,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SavedConfig {
    #[serde(default)]
    source: String,
    #[serde(default)]
    limit: usize,
    #[serde(default)]
    out_dir: String,
    #[serde(default)]
    conc: usize,
    #[serde(default)]
    keys: SavedKeys,
    /// 代理地址（空 = 直连），例如 http://127.0.0.1:7890
    #[serde(default)]
    proxy: String,
    /// 直连失败时自动改用代理（懒人模式，默认开）
    #[serde(default = "default_true")]
    auto_proxy: bool,
}

fn config_path() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    Path::new(&home).join(".wallpaper-dl.json")
}

fn load_config() -> SavedConfig {
    match fs::read_to_string(config_path()) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => SavedConfig::default(),
    }
}

fn store_config(cfg: &SavedConfig) {
    if let Ok(text) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(config_path(), text);
    }
}

// ============================== 后台线程消息 ==============================

struct ThumbJob {
    key: String,
    url: String,
    referer: Option<String>,
    /// 本次下载使用的代理（与搜索保持一致；None = 直连）
    proxy: Option<String>,
    /// 非空表示解码本地文件（本地库缩略图），不再走网络
    local: Option<PathBuf>,
}

struct ThumbOut {
    key: String,
    result: Result<egui::ColorImage, ()>,
}

/// 大图预览任务：直接下载原图（与最终保存的是同一张图），解码后缩放到预览尺寸
struct PreviewJob {
    key: String,
    url: String,
    referer: Option<String>,
    /// 本次下载使用的代理（与搜索保持一致；None = 直连）
    proxy: Option<String>,
}

struct PreviewOut {
    key: String,
    result: Result<egui::ColorImage, ()>,
}

/// 本地库里的一个文件（用于删除/清理/打开）
#[derive(Clone)]
struct LibEntry {
    path: PathBuf,
    size: u64,
    modified: std::time::SystemTime,
    is_video: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LibSort {
    Newest,
    Largest,
    Name,
}

/// Key 在线校验状态
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyTest {
    Idle,
    Testing,
    Ok,
    Fail,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Ok,
    Err,
    Warn,
}

struct Toast {
    text: String,
    kind: ToastKind,
    until: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemStatus {
    Pending,
    Downloading,
    Done,
    Skipped,
    Failed,
    Canceled,
}

struct JobItemUi {
    name: String,
    /// 保留原始任务：失败可重试，右键可复制链接
    task: DownloadTask,
    status: ItemStatus,
    got: u64,
    total: Option<u64>,
    speed: f64,
    error: Option<String>,
    path: Option<PathBuf>,
}

struct Job {
    items: Vec<JobItemUi>,
    total: usize,
    ok: usize,
    skipped: usize,
    failed: usize,
    canceled: usize,
    running: bool,
    out_dir: String,
    message: String,
    /// 取消句柄（逐项 / 全部取消）
    engine: Option<Engine>,
    started: Instant,
}

impl Job {
    fn done(&self) -> usize {
        self.ok + self.skipped + self.failed + self.canceled
    }
    fn speed(&self) -> f64 {
        self.items.iter().filter(|i| i.status == ItemStatus::Downloading).map(|i| i.speed).sum()
    }
    fn got(&self) -> u64 {
        self.items.iter().map(|i| i.got).sum()
    }
    fn total_bytes(&self) -> u64 {
        self.items.iter().filter_map(|i| i.total).sum()
    }
}

struct FilterState {
    orientation: String,
    size: String,
    order: String,
    image_type: String,
    rating: String,
    safe_mirror: bool,
    resolution: String,
    custom_url: String,
    /// 本地筛选：最低短边分辨率（0 = 不限，1080 / 1440 / 2160）
    min_side: u32,
    /// 本地筛选：横竖屏（"" = 不限，landscape / portrait）
    aspect: String,
}

impl FilterState {
    fn for_source(id: &str) -> Self {
        let order = match id {
            "unsplash" => "relevant",
            "pixabay" => "popular",
            "abyss" => "highest_rated",
            "interfacelift" => "date",
            _ => "",
        };
        Self {
            orientation: String::new(),
            size: if id == "mixkit" { "720".to_string() } else { String::new() },
            order: order.to_string(),
            image_type: if id == "mixkit" { "nature".to_string() } else { "photo".to_string() },
            rating: "safe".to_string(),
            safe_mirror: false,
            resolution: "2560x1600".to_string(),
            // pexels 用它当尺寸偏好，mixkit 用它当视频清晰度（720 默认，省流量）
            custom_url: String::new(),
            min_side: 0,
            aspect: String::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum NetState {
    Unknown,
    Checking,
    Ok(u32),
    /// 站点有响应，但拒绝了匿名访问（401/403）——通常是可达但需要 Key 或换 UA
    Limited(u32),
    Fail,
}

/// 代理面板的状态（只影响界面显示，不影响请求）
#[derive(Clone, Debug, Default, PartialEq)]
enum ProxyState {
    #[default]
    Idle,
    Checking,
    /// 测试通过：附带一句人话
    Ok(String),
    Bad(String),
}

/// 视频预览进度：把 mp4 下到临时目录，再交给系统播放器。
/// egui 本身不做视频解码，硬塞解码器会让安装包大几十 MB，所以这里用「边下边播的准备」方式。
struct VideoProg {
    /// 0 = 下载中，1 = 完成，2 = 失败
    state: u8,
    pct: f32,
    path: Option<PathBuf>,
    msg: String,
}

struct PvVideo {
    key: String,
    prog: Arc<Mutex<VideoProg>>,
}

// ============================== 应用主体 ==============================

pub struct WallpaperApp {
    source_idx: usize,
    query: String,
    limit: usize,
    conc: usize,
    out_dir: String,
    keys: SavedKeys,
    env_keys: SavedKeys,
    filter: FilterState,

    // 搜索结果
    tasks: Vec<DownloadTask>,
    /// 已选条目（只存 key，用于 O(1) 判断是否被勾选）
    selected: std::collections::HashSet<String>,
    /// 选择篮：保存完整任务数据，换页/换来源/清空搜索结果都不会丢
    basket: Vec<DownloadTask>,
    /// Shift 区间选择的锚点（可见列表中的位置）
    sel_anchor: Option<usize>,
    /// 框选（橡皮筋）起点与当前点
    marquee: Option<(Pos2, Pos2)>,
    has_searched: bool,
    searching: bool,
    /// 搜索代次：快速切换来源时丢弃过期结果，避免旧结果盖掉新列表
    search_seq: u64,
    search_error: Option<String>,
    search_rx: Option<Receiver<(u64, Result<Vec<DownloadTask>, String>, bool)>>,
    result_source: String,

    // 缩略图
    textures: HashMap<String, TextureHandle>,
    grain: TextureHandle,
    texture_failed: std::collections::HashSet<String>,
    thumb_queued: std::collections::HashSet<String>,
    thumb_tx: Sender<ThumbJob>,
    thumb_out_rx: Receiver<ThumbOut>,

    // 下载任务
    job: Option<Job>,
    job_tx: Sender<downloader::Event>,
    job_rx: Receiver<downloader::Event>,
    show_job_panel: bool,

    // 本地库（下载目录里的文件管理：预览 / 删除 / 清理残留 / 打开）
    show_library: bool,
    lib: Vec<LibEntry>,
    lib_selected: std::collections::HashSet<PathBuf>,
    lib_loading: bool,
    lib_rx: Option<Receiver<Vec<LibEntry>>>,
    /// 进入本地库后是否已经自动扫过一次（避免空文件夹时每帧重扫、卡住空状态提示）
    lib_auto_scanned: bool,
    lib_sort: LibSort,
    confirm_delete: Option<Vec<PathBuf>>,
    lib_thumbs: HashMap<String, TextureHandle>,
    lib_thumb_failed: std::collections::HashSet<String>,

    // Key 在线校验
    key_test: HashMap<String, KeyTest>,
    key_test_rx: Option<Receiver<Vec<(String, bool)>>>,

    // 网络连通性检测（实测各站点在当前网络下能否连通）
    net: Vec<NetState>,
    net_probing: bool,
    net_rx: Option<Receiver<Vec<(usize, NetState, u32)>>>,

    // 大图预览 & 下载文件夹选择
    preview_idx: Option<usize>,
    /// 高清预览图（由原图解码而来）缓存，按 key 索引
    preview_tex: HashMap<String, TextureHandle>,
    preview_tex_order: Vec<String>,
    preview_loading: std::collections::HashSet<String>,
    preview_failed: std::collections::HashSet<String>,
    preview_tx: Sender<PreviewJob>,
    preview_out_rx: Receiver<PreviewOut>,
    show_folder_modal: bool,
    picker_dir: String,
    picker_new_name: String,
    picker_error: Option<String>,

    // 界面状态
    show_filter_panel: bool,
    banner_idx: usize,
    banner_last: Instant,
    thumb_born: HashMap<String, Instant>,
    show_key_modal: bool,
    focus_search_now: bool,
    search_focused: bool,
    toast: Option<Toast>,
    saved: SavedConfig,

    // 网络：代理（懒人式 —— 自动探测本机端口 + 直连失败自动回退）
    proxy: String,
    auto_proxy: bool,
    proxy_state: ProxyState,
    proxy_rx: Option<Receiver<Result<String, String>>>,
    /// 正在后台从公开列表筛选「内置免费代理」（设置页显示对应的进行中文案）
    free_proxy_busy: bool,
    /// 本次运行是否已经「自动」找过免费代理（搜失败自动触发只做一次，避免反复等待）
    free_proxy_auto_tried: bool,

    // 侧栏按媒体类型分类：全部 / 图片 / 动态壁纸 / 素材
    cat_filter: Option<MediaKind>,

    // 动态壁纸预览播放
    pv_video: Option<PvVideo>,
    // 预览缓存概况（设置弹层里显示：几个文件、占多少空间）
    pv_cache: preview_cache::Stat,
    // 预览弹层淡入动画的起始时刻（None = 弹层未打开；打开瞬间记一次时间，180ms 内平滑淡入）
    pv_open_time: Option<f64>,
}

impl WallpaperApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_fonts(&cc.egui_ctx);
        setup_style(&cc.egui_ctx);

        let saved = load_config();
        let source_idx = SOURCES
            .iter()
            .position(|s| s.id == saved.source)
            .unwrap_or(0);
        let limit = if [12usize, 24, 48, 96].contains(&saved.limit) {
            saved.limit
        } else {
            24
        };
        let conc = if [2usize, 4, 6, 8].contains(&saved.conc) {
            saved.conc
        } else {
            4
        };
        let out_dir = if saved.out_dir.trim().is_empty() {
            default_out_dir().display().to_string()
        } else {
            saved.out_dir.clone()
        };
        let env_keys = SavedKeys {
            unsplash: std::env::var("UNSPLASH_ACCESS_KEY").unwrap_or_default(),
            pexels: std::env::var("PEXELS_API_KEY").unwrap_or_default(),
            pixabay: std::env::var("PIXABAY_API_KEY").unwrap_or_default(),
            alphacoders: std::env::var("ALPHACODERS_KEY").unwrap_or_default(),
            wallhaven: std::env::var("WALLHAVEN_API_KEY").unwrap_or_default(),
        };

        // 缩略图下载线程池（4 个常驻工作线程）
        let (thumb_tx, thumb_rx) = mpsc::channel::<ThumbJob>();
        let (thumb_out_tx, thumb_out_rx) = mpsc::channel::<ThumbOut>();
        let shared_rx = Arc::new(Mutex::new(thumb_rx));
        for _ in 0..4 {
            let rx = Arc::clone(&shared_rx);
            let tx = thumb_out_tx.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || thumb_worker(rx, tx, ctx));
        }

        // 大图预览线程（2 个，下载并解码原图）
        let (preview_tx, preview_rx) = mpsc::channel::<PreviewJob>();
        let (preview_out_tx, preview_out_rx) = mpsc::channel::<PreviewOut>();
        let shared_preview_rx = Arc::new(Mutex::new(preview_rx));
        for _ in 0..2 {
            let rx = Arc::clone(&shared_preview_rx);
            let tx = preview_out_tx.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || preview_worker(rx, tx, ctx));
        }

        let (job_tx, job_rx) = mpsc::channel::<downloader::Event>();

        let mut app = Self {
            source_idx,
            query: String::new(),
            limit,
            conc,
            out_dir,
            keys: saved.keys.clone(),
            env_keys,
            filter: FilterState::for_source(SOURCES[source_idx].id),
            tasks: Vec::new(),
            selected: std::collections::HashSet::new(),
            basket: Vec::new(),
            sel_anchor: None,
            marquee: None,
            has_searched: false,
            searching: false,
            search_seq: 0,
            search_error: None,
            search_rx: None,
            result_source: SOURCES[source_idx].id.to_string(),
            textures: HashMap::new(),
            grain: make_grain_texture(&cc.egui_ctx),
            texture_failed: std::collections::HashSet::new(),
            thumb_queued: std::collections::HashSet::new(),
            thumb_tx,
            thumb_out_rx,
            job: None,
            job_tx,
            job_rx,
            show_job_panel: false,
            show_library: false,
            lib: Vec::new(),
            lib_selected: std::collections::HashSet::new(),
            lib_loading: false,
            lib_rx: None,
            lib_auto_scanned: false,
            lib_sort: LibSort::Newest,
            confirm_delete: None,
            lib_thumbs: HashMap::new(),
            lib_thumb_failed: std::collections::HashSet::new(),
            key_test: HashMap::new(),
            key_test_rx: None,
            net: vec![NetState::Unknown; SOURCES.len()],
            net_probing: false,
            net_rx: None,
            preview_idx: None,
            preview_tex: HashMap::new(),
            preview_tex_order: Vec::new(),
            preview_loading: std::collections::HashSet::new(),
            preview_failed: std::collections::HashSet::new(),
            preview_tx,
            preview_out_rx,
            show_folder_modal: false,
            picker_dir: String::new(),
            picker_new_name: String::new(),
            picker_error: None,
            show_filter_panel: false,
            banner_idx: 0,
            banner_last: Instant::now(),
            thumb_born: HashMap::new(),
            show_key_modal: false,
            focus_search_now: false,
            search_focused: false,
            toast: None,
            proxy: saved.proxy.clone(),
            auto_proxy: saved.auto_proxy,
            proxy_state: ProxyState::Idle,
            proxy_rx: None,
            free_proxy_busy: false,
            free_proxy_auto_tried: false,
            cat_filter: None,
            pv_video: None,
            pv_cache: preview_cache::Stat::default(),
            pv_open_time: None,
            saved,
        };
        // 启动清理：旧版本（v0.6.0）留在系统临时目录里的预览文件整体删掉；
        // 新缓存目录（下载文件夹/.preview-cache）里过期或超量的文件也顺手清掉。
        preview_cache::clear_legacy();
        let cache_dir = preview_cache::dir_for(&app.resolve_out_dir());
        preview_cache::sweep(&cache_dir, preview_cache::MAX_AGE, preview_cache::MAX_BYTES, None);
        app.pv_cache = preview_cache::stat(&cache_dir);
        app.persist();
        // 启动就把当前来源的内容拉出来：不要先给一个空页面让用户自己点
        app.start_search(&cc.egui_ctx);
        app
    }

    fn persist(&mut self) {
        self.saved = SavedConfig {
            source: SOURCES[self.source_idx].id.to_string(),
            limit: self.limit,
            out_dir: self.out_dir.clone(),
            conc: self.conc,
            keys: self.keys.clone(),
            proxy: self.proxy.clone(),
            auto_proxy: self.auto_proxy,
        };
        store_config(&self.saved);
    }

    fn toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        let secs = match kind {
            ToastKind::Err => 5,
            ToastKind::Warn => 4,
            _ => 3,
        };
        self.toast = Some(Toast {
            text: text.into(),
            kind,
            until: Instant::now() + Duration::from_secs(secs),
        });
    }

    /// 侧栏分类过滤：None = 全部
    fn cat_ok(&self, s: &SourceInfo) -> bool {
        self.cat_filter.map(|k| s.media == k).unwrap_or(true)
    }

    /// 当前生效的代理（空字符串视为直连）
    fn effective_proxy(&self) -> Option<String> {
        let p = self.proxy.trim();
        if p.is_empty() {
            None
        } else {
            Some(p.to_string())
        }
    }

    fn current_source(&self) -> &'static SourceInfo {
        &SOURCES[self.source_idx]
    }

    fn env_has(&self, key: &str) -> bool {
        !self.env_keys.get(key).trim().is_empty()
    }

    fn key_has(&self, key: &str) -> bool {
        !self.keys.get(key).trim().is_empty() || self.env_has(key)
    }

    fn select_source(&mut self, idx: usize, ctx: &egui::Context) {
        // 不管当前在哪个页面（本地库 / 设置），点来源都先回到发现页：
        // 否则用户点了来源却看不到任何变化，会以为程序坏了。
        self.show_library = false;
        if idx == self.source_idx {
            // 同一个来源再点一次 = 重新加载（空列表/上次失败时特别有用，不用去找「重试」按钮）
            if !self.searching && (self.tasks.is_empty() || self.search_error.is_some()) {
                self.start_search(ctx);
            }
            return;
        }
        let changed = self.source_idx != idx;
        self.source_idx = idx;
        if changed {
            self.filter = FilterState::for_source(SOURCES[idx].id);
        }
        self.persist();
        let s = &SOURCES[idx];
        if s.needs_key && !self.key_has(s.id) {
            // 需要 Key 但还没填：回到发现页，顶部会提示去填 Key
            self.has_searched = false;
            self.toast(format!("{} 需要先填免费的 API Key（左下角「设置与 API Key」）", s.name), ToastKind::Warn);
            return;
        }
        // 点到哪个来源，就立刻把它当前的热门榜/精选加载出来，不用再点一次
        self.start_search(ctx);
    }

    fn resolve_out_dir(&self) -> PathBuf {
        let raw = self.out_dir.trim();
        let raw = if raw.is_empty() { "wallpapers" } else { raw };
        let expanded = if let Some(rest) = raw.strip_prefix("~/") {
            let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
            format!("{home}/{rest}")
        } else {
            raw.to_string()
        };
        let p = PathBuf::from(expanded);
        if p.is_absolute() {
            p
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(p)
        }
    }

    fn build_request(&self) -> SearchRequest {
        let s = self.current_source();
        let order = match s.id {
            "unsplash" => {
                if self.filter.order == "latest" { "latest" } else { "relevant" }
            }
            "pixabay" => {
                if self.filter.order == "latest" { "latest" } else { "popular" }
            }
            "abyss" => {
                if self.filter.order == "newest" { "newest" } else { "highest_rated" }
            }
            "interfacelift" => self.filter.order.as_str(),
            _ => "",
        };
        SearchRequest {
            source: s.id.to_string(),
            query: if s.no_query { String::new() } else { self.query.trim().to_string() },
            limit: self.limit,
            pages: 0,
            orientation: self.filter.orientation.clone(),
            size: self.filter.size.clone(),
            order: order.to_string(),
            image_type: self.filter.image_type.clone(),
            min_width: if self.filter.min_side > 0 { Some(self.filter.min_side) } else { None },
            min_height: if self.filter.min_side > 0 { Some(self.filter.min_side) } else { None },
            width: None,
            rating: self.filter.rating.clone(),
            safe: self.filter.safe_mirror,
            resolution: self.filter.resolution.clone(),
            url: self.filter.custom_url.trim().to_string(),
            cookie: String::new(),
            api_keys: self.keys.to_api(),
        }
    }

    /// 请求加载某张壁纸的原图高清预览（异步；同一张只请求一次）
    fn request_preview(&mut self, t: &DownloadTask) {
        // 动态壁纸是 mp4，图片解码器解不了；直接用封面缩略图做预览，别白下几十 MB
        if t.is_video() {
            return;
        }
        let key = dedupe_key(&t.source, &t.id);
        if self.preview_tex.contains_key(&key)
            || self.preview_loading.contains(&key)
            || self.preview_failed.contains(&key)
        {
            return;
        }
        self.preview_loading.insert(key.clone());
        let _ = self.preview_tx.send(PreviewJob {
            key,
            url: t.image_url.clone(),
            referer: t.referer.clone(),
            proxy: self.effective_proxy(),
        });
    }

    fn start_search(&mut self, ctx: &egui::Context) {
        // 注意：这里**不能**因为「上一轮还在加载」就直接 return。
        // 用户在加载中切换来源/分类时，旧写法会让界面停在上一个来源的空页面上，
        // 看起来就像程序坏了。改为直接开新一轮：旧线程的结果回来时会因为
        // search_seq 不匹配被丢弃（下面 poll_channels 里已有这个判断）。
        self.searching = true;
        self.has_searched = true;
        self.search_error = None;
        self.search_seq += 1;
        let seq = self.search_seq;
        self.tasks.clear();
        // 注意：不清空选择篮 —— 用户翻页/换来源后已经选好的东西必须还在
        self.textures.clear();
        self.texture_failed.clear();
        self.thumb_queued.clear();
        self.result_source = self.current_source().id.to_string();
        self.preview_idx = None;
        self.preview_tex.clear();
        self.preview_tex_order.clear();
        self.preview_loading.clear();
        self.preview_failed.clear();
        self.banner_idx = 0;
        self.banner_last = Instant::now();
        self.sel_anchor = None;
        self.marquee = None;
        let req = self.build_request();
        let (tx, rx) = mpsc::channel();
        self.search_rx = Some(rx);
        let repaint = ctx.clone();
        let proxy = self.effective_proxy();
        let auto_fallback = self.auto_proxy;
        let needs_proxy = self.current_source().access == CnAccess::Proxy;
        let src_name = self.current_source().name;
        std::thread::spawn(move || {
            let run = |px: Option<&str>| -> Result<Vec<DownloadTask>, String> {
                // 直连尝试用短超时（6 秒连接）：被墙的站点连不上就赶紧换代理，别让用户干等 20 秒
                let (conn, total) = if px.is_some() {
                    (Duration::from_secs(10), Duration::from_secs(90))
                } else {
                    (Duration::from_secs(6), Duration::from_secs(45))
                };
                let client = http::build_client_ex(px, conn, total).map_err(|e| format!("{e:#}"))?;
                sources::search_sync(&client, &req).map_err(|e| format!("{e:#}"))
            };
            // 有代理时：侧栏归在「通常需要代理」里的来源直接先走代理（不必先在直连上卡一轮）；
            // 归在「国内一般直连」的来源照旧先直连，失败且开了「自动回退」再走代理。
            let (result, via_proxy) = if needs_proxy {
                if let Some(px) = proxy.as_deref() {
                    match run(Some(px)) {
                        Ok(v) => (Ok(v), true),
                        Err(e1) => {
                            if auto_fallback {
                                match run(None) {
                                    Ok(v) => (Ok(v), false),
                                    Err(e2) => (
                                        Err(format!("走代理 {px} 失败：{e1}\n直连也失败：{e2}")),
                                        false,
                                    ),
                                }
                            } else {
                                (Err(format!("走代理 {px} 失败：{e1}")), false)
                            }
                        }
                    }
                } else {
                    match run(None) {
                        Ok(v) => (Ok(v), false),
                        // 没填代理、该来源又需要代理：告诉用户下一步该点哪里，而不是只甩一句英文报错
                        Err(e) => (
                            Err(format!(
                                "{e}\n提示：{src_name} 在国内通常需要代理。到左下角「设置与 API Key」点「自动检测」，找到后会自动填好并重新加载。"
                            )),
                            false,
                        ),
                    }
                }
            } else {
                match run(None) {
                    Ok(v) => (Ok(v), false),
                    Err(e1) => match (auto_fallback, proxy.as_deref()) {
                        (true, Some(px)) => match run(Some(px)) {
                            Ok(v) => (Ok(v), true),
                            Err(e2) => (
                                Err(format!("直连失败：{e1}\n走代理 {px} 也失败：{e2}")),
                                false,
                            ),
                        },
                        _ => (Err(e1), false),
                    },
                }
            };
            let _ = tx.send((seq, result, via_proxy));
            repaint.request_repaint();
        });
        ctx.request_repaint();
    }

    fn queue_thumbs(&mut self) {
        for t in &self.tasks {
            let Some(url) = t.thumb_url.as_ref().filter(|u| !u.trim().is_empty()) else {
                continue;
            };
            let key = dedupe_key(&t.source, &t.id);
            if self.textures.contains_key(&key)
                || self.texture_failed.contains(&key)
                || self.thumb_queued.contains(&key)
            {
                continue;
            }
            self.thumb_queued.insert(key.clone());
            let _ = self.thumb_tx.send(ThumbJob {
                key,
                url: url.clone(),
                referer: t.referer.clone(),
                proxy: self.effective_proxy(),
                local: None,
            });
        }
    }

    fn is_selected(&self, idx: usize) -> bool {
        self.tasks
            .get(idx)
            .map(|t| self.selected.contains(&dedupe_key(&t.source, &t.id)))
            .unwrap_or(false)
    }

    /// 加入选择篮（同时保存完整任务，换来源后下载仍然有效）
    fn pick(&mut self, task: &DownloadTask) {
        let key = dedupe_key(&task.source, &task.id);
        if self.selected.insert(key) {
            self.basket.push(task.clone());
        }
    }

    fn unpick(&mut self, task: &DownloadTask) {
        let key = dedupe_key(&task.source, &task.id);
        if self.selected.remove(&key) {
            self.basket.retain(|t| dedupe_key(&t.source, &t.id) != key);
        }
    }

    /// 单击：普通点击 = 切换；Shift = 区间选择；Ctrl/Cmd = 追加切换
    fn click_select(&mut self, idx: usize, shift: bool, additive: bool) {
        let Some(task) = self.tasks.get(idx).cloned() else { return };
        let vis = self.visible_indices();
        let pos = vis.iter().position(|&i| i == idx);

        if shift {
            if let (Some(anchor), Some(pos)) = (self.sel_anchor, pos) {
                let anchor_pos = vis
                    .iter()
                    .position(|&i| i == anchor)
                    .unwrap_or(pos);
                let (lo, hi) = if anchor_pos <= pos { (anchor_pos, pos) } else { (pos, anchor_pos) };
                for &i in &vis[lo..=hi] {
                    if let Some(t) = self.tasks.get(i).cloned() {
                        self.pick(&t);
                    }
                }
                self.toast(format!("已选中连续 {} 张（共 {} 张）", hi - lo + 1, self.basket.len()), ToastKind::Ok);
                return;
            }
        }

        let already = self.selected.contains(&dedupe_key(&task.source, &task.id));
        if additive {
            if already {
                self.unpick(&task);
            } else {
                self.pick(&task);
            }
        } else if already {
            self.unpick(&task);
        } else {
            self.pick(&task);
        }
        self.sel_anchor = Some(idx);
    }

    /// 框选：把与矩形相交的卡片全部加入选择篮
    fn marquee_select(&mut self, rect: Rect, hits: &[(usize, Rect)]) {
        let mut n = 0;
        for (idx, r) in hits {
            if rect.intersects(*r) {
                if let Some(t) = self.tasks.get(*idx).cloned() {
                    let before = self.basket.len();
                    self.pick(&t);
                    if self.basket.len() > before {
                        n += 1;
                    }
                }
            }
        }
        if n > 0 {
            self.toast(format!("框选加入 {n} 张（共 {} 张）", self.basket.len()), ToastKind::Ok);
        }
    }

    fn toggle_select(&mut self, idx: usize) {
        if let Some(t) = self.tasks.get(idx).cloned() {
            if self.selected.contains(&dedupe_key(&t.source, &t.id)) {
                self.unpick(&t);
            } else {
                self.pick(&t);
            }
        }
    }

    fn toggle_select_all(&mut self) {
        let vis = self.visible_indices();
        if vis.is_empty() {
            return;
        }
        let all_selected = vis.iter().all(|&i| self.is_selected(i));
        if all_selected {
            for &i in &vis {
                if let Some(t) = self.tasks.get(i).cloned() {
                    self.unpick(&t);
                }
            }
            self.toast("已取消全选", ToastKind::Ok);
        } else {
            let mut added = 0;
            for &i in &vis {
                if let Some(t) = self.tasks.get(i).cloned() {
                    let before = self.basket.len();
                    self.pick(&t);
                    if self.basket.len() > before {
                        added += 1;
                    }
                }
            }
            let total = self.basket.len();
            self.toast(
                format!("已选中 {added} 张，累计 {total} 张（换来源也不会丢）"),
                ToastKind::Ok,
            );
        }
    }

    /// 当前筛选条件下可见的结果下标（本地即时筛选，任意来源都生效）
    fn visible_indices(&self) -> Vec<usize> {
        self.tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| self.task_passes(t))
            .map(|(i, _)| i)
            .collect()
    }

    fn task_passes(&self, t: &DownloadTask) -> bool {
        let dims = t.resolution.as_deref().and_then(parse_res);
        if self.filter.min_side > 0 {
            if let Some((w, h)) = dims {
                if w.min(h) < self.filter.min_side {
                    return false;
                }
            }
        }
        match self.filter.aspect.as_str() {
            "landscape" => {
                if let Some((w, h)) = dims {
                    if w <= h {
                        return false;
                    }
                }
            }
            "portrait" => {
                if let Some((w, h)) = dims {
                    if h <= w {
                        return false;
                    }
                }
            }
            _ => {}
        }
        true
    }

    fn active_filter_count(&self) -> usize {
        let mut n = 0;
        if self.filter.min_side > 0 { n += 1; }
        if !self.filter.aspect.is_empty() { n += 1; }
        if !self.filter.orientation.is_empty() { n += 1; }
        if !self.filter.size.is_empty() { n += 1; }
        if !self.filter.custom_url.trim().is_empty() { n += 1; }
        if self.filter.rating != "safe" { n += 1; }
        if self.filter.safe_mirror { n += 1; }
        n
    }

    /// 点击热门标签：切换到对应站点、填入关键词并立即搜索
    fn explore_tag(&mut self, source_idx: usize, tag: &str, ctx: &egui::Context) {
        self.source_idx = source_idx;
        self.filter = FilterState::for_source(SOURCES[source_idx].id);
        self.query = tag.to_string();
        self.persist();
        self.start_search(ctx);
    }

    /// 回到“发现”页（选择篮保留：用户已经挑好的东西不该因为换页被清掉）
    fn go_discover(&mut self) {
        self.has_searched = false;
        self.searching = false;
        self.search_error = None;
        self.tasks.clear();
        self.textures.clear();
        self.texture_failed.clear();
        self.thumb_queued.clear();
        self.thumb_born.clear();
        self.preview_idx = None;
        self.banner_idx = 0;
        self.show_library = false;
    }

    fn start_download(&mut self, ctx: &egui::Context) {
        if self.basket.is_empty() {
            self.toast("先点卡片右上角的圆圈选几张（也可以按住鼠标左键在网格里框选）", ToastKind::Warn);
            return;
        }
        let chosen = self.basket.clone();
        // 下载过就从选择篮里移除，避免重复点
        let out = self.start_download_tasks(chosen, ctx);
        if out {
            self.basket.clear();
            self.selected.clear();
        }
    }

    /// 下载指定的一组壁纸；返回是否真的启动了任务
    fn start_download_tasks(&mut self, chosen: Vec<DownloadTask>, ctx: &egui::Context) -> bool {
        if self.job.as_ref().map(|j| j.running).unwrap_or(false) {
            self.toast("已有一批任务在跑，等它结束或点任务面板里的「全部取消」", ToastKind::Warn);
            return false;
        }
        if chosen.is_empty() {
            return false;
        }
        let out = self.resolve_out_dir();
        self.persist();
        if let Err(e) = fs::create_dir_all(&out) {
            self.toast(format!("无法创建保存目录 {}：{e}", out.display()), ToastKind::Err);
            return false;
        }

        let specs: Vec<downloader::Spec> = chosen
            .iter()
            .map(|t| downloader::Spec::new(t.clone(), plan_filename(t)))
            .collect();
        let items: Vec<JobItemUi> = specs
            .iter()
            .map(|s| JobItemUi {
                name: s.name.clone(),
                task: s.task.clone(),
                status: ItemStatus::Pending,
                got: 0,
                total: None,
                speed: 0.0,
                error: None,
                path: None,
            })
            .collect();
        let total = items.len();
        let videos = chosen.iter().filter(|t| t.is_video()).count();

        let tx = self.job_tx.clone();
        let repaint: Arc<dyn Fn() + Send + Sync> = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let engine = downloader::start(specs, out.clone(), self.conc, self.effective_proxy(), tx, Some(repaint));

        self.job = Some(Job {
            items,
            total,
            ok: 0,
            skipped: 0,
            failed: 0,
            canceled: 0,
            running: true,
            out_dir: out.display().to_string(),
            message: if videos > 0 {
                format!("正在下载 {total} 项（其中 {videos} 个动态壁纸）…")
            } else {
                format!("正在下载 {total} 张壁纸…")
            },
            engine: Some(engine),
            started: Instant::now(),
        });
        self.show_job_panel = true;
        self.toast(format!("开始下载 {total} 项，保存到 {}", out.display()), ToastKind::Ok);
        ctx.request_repaint();
        true
    }

    /// 重试失败项（只针对失败的）
    fn retry_failed(&mut self, ctx: &egui::Context) {
        let failed: Vec<DownloadTask> = self
            .job
            .as_ref()
            .map(|j| {
                j.items
                    .iter()
                    .filter(|i| matches!(i.status, ItemStatus::Failed | ItemStatus::Canceled))
                    .map(|i| i.task.clone())
                    .collect()
            })
            .unwrap_or_default();
        if failed.is_empty() {
            self.toast("没有需要重试的项", ToastKind::Warn);
            return;
        }
        self.start_download_tasks(failed, ctx);
    }

    /// 一键检测所有站点在当前网络下是否可连通（后台线程并行探测）
    fn start_net_probe(&mut self, ctx: &egui::Context) {
        if self.net_probing {
            return;
        }
        self.net_probing = true;
        self.net = vec![NetState::Checking; SOURCES.len()];
        let (tx, rx) = mpsc::channel();
        self.net_rx = Some(rx);
        let repaint = ctx.clone();
        let proxy = self.effective_proxy();
        std::thread::spawn(move || {
            let hosts: Vec<(usize, &'static str)> =
                SOURCES.iter().enumerate().map(|(i, s)| (i, s.host)).collect();
            let mut results: Vec<(usize, NetState, u32)> = Vec::new();
            std::thread::scope(|scope| {
                let (rtx, rrx) = mpsc::channel::<(usize, NetState, u32)>();
                for (i, host) in hosts {
                    let rtx = rtx.clone();
                    let proxy = proxy.clone();
                    scope.spawn(move || {
                        // 和搜索/下载用同一个客户端入口（含代理、浏览器 UA）：
                        // 旧版这里写死直连，填了代理也会把能用的站点测成红色「不可达」
                        let client = http::build_client_ex(
                            proxy.as_deref(),
                            Duration::from_secs(6),
                            Duration::from_secs(8),
                        );
                        let item = match client {
                            Ok(c) => {
                                let t0 = Instant::now();
                                match c.get(host).send() {
                                    Ok(resp) => {
                                        let code = resp.status().as_u16();
                                        let ms = t0.elapsed().as_millis() as u32;
                                        // 2xx/3xx = 通；401/403 = 有响应但拒绝匿名访问（可达，需 Key/UA），
                                        // 4xx 其它（如 429）= 限流但可达；5xx 视为站点故障
                                        let state = if code < 400 {
                                            NetState::Ok(ms)
                                        } else if code == 401 || code == 403 || code == 429 {
                                            NetState::Limited(ms)
                                        } else if code == 404 {
                                            NetState::Ok(ms)
                                        } else {
                                            NetState::Fail
                                        };
                                        (i, state, ms)
                                    }
                                    Err(_) => (i, NetState::Fail, 0),
                                }
                            }
                            Err(_) => (i, NetState::Fail, 0),
                        };
                        let _ = rtx.send(item);
                    });
                }
                drop(rtx);
                for item in rrx {
                    results.push(item);
                }
            });
            let _ = tx.send(results);
            repaint.request_repaint();
        });
        ctx.request_repaint();
    }

    /// 打开内置文件夹选择器，初始定位到当前下载目录
    fn open_folder_picker(&mut self) {
        let cur = self.resolve_out_dir();
        let start = if cur.is_dir() {
            cur
        } else if let Some(parent) = cur.parent().filter(|p| p.is_dir()) {
            parent.to_path_buf()
        } else {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
        };
        self.picker_dir = start.display().to_string();
        self.picker_new_name.clear();
        self.picker_error = None;
        self.show_folder_modal = true;
    }

    fn poll_channels(&mut self, ctx: &egui::Context) {
        // 搜索结果（带代次，过期结果直接丢弃）
        if let Some(rx) = &self.search_rx {
            match rx.try_recv() {
                Ok((seq, result, via_proxy)) => {
                    self.search_rx = None;
                    self.searching = false;
                    if seq != self.search_seq {
                        // 用户已经切到别的来源/关键词，这一批结果作废
                        return;
                    }
                    match result {
                        Ok(tasks) => {
                            let n = tasks.len();
                            if via_proxy {
                                self.toast("直连不通，已自动改用代理拿到结果", ToastKind::Ok);
                            }
                            self.tasks = tasks;
                            self.sel_anchor = None;
                            self.queue_thumbs();
                            if n == 0 {
                                self.toast("没有找到结果，试试换个关键词或站点", ToastKind::Warn);
                            }
                        }
                        Err(msg) => {
                            self.search_error = Some(msg);
                            // 懒人兜底：这个来源需要代理 + 当前没填代理 + 开了「直连失败自动改用代理」
                            // → 自动去公开列表筛一个免费代理；筛到后 poll_proxy 会用新代理自动重搜。
                            let needs_proxy = self.current_source().access == CnAccess::Proxy;
                            if needs_proxy
                                && self.auto_proxy
                                && self.effective_proxy().is_none()
                                && !self.free_proxy_auto_tried
                                && self.proxy_rx.is_none()
                            {
                                self.free_proxy_auto_tried = true;
                                self.toast("直连不通，正在自动寻找免费代理（约 10–25 秒）…", ToastKind::Warn);
                                self.start_free_proxy(ctx);
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.search_rx = None;
                    self.searching = false;
                    self.search_error = Some("搜索线程意外退出".to_string());
                }
            }
        }
        // 下载引擎事件
        while let Ok(ev) = self.job_rx.try_recv() {
            match ev {
                downloader::Event::Started(i) => {
                    if let Some(job) = self.job.as_mut() {
                        if let Some(it) = job.items.get_mut(i) {
                            it.status = ItemStatus::Downloading;
                        }
                    }
                }
                downloader::Event::Progress { idx, got, total, speed } => {
                    if let Some(job) = self.job.as_mut() {
                        if let Some(it) = job.items.get_mut(idx) {
                            it.status = ItemStatus::Downloading;
                            it.got = got;
                            it.total = total;
                            it.speed = speed;
                        }
                    }
                }
                downloader::Event::Done { idx, bytes, path } => {
                    if let Some(job) = self.job.as_mut() {
                        if let Some(it) = job.items.get_mut(idx) {
                            it.status = ItemStatus::Done;
                            it.got = bytes;
                            it.speed = 0.0;
                            it.path = Some(path);
                        }
                        job.ok += 1;
                    }
                }
                downloader::Event::Skipped { idx, path } => {
                    if let Some(job) = self.job.as_mut() {
                        if let Some(it) = job.items.get_mut(idx) {
                            it.status = ItemStatus::Skipped;
                            it.path = Some(path);
                        }
                        job.skipped += 1;
                    }
                }
                downloader::Event::Failed { idx, reason, retryable } => {
                    if let Some(job) = self.job.as_mut() {
                        if let Some(it) = job.items.get_mut(idx) {
                            it.status = ItemStatus::Failed;
                            it.error = Some(if retryable {
                                format!("{reason}（可重试）")
                            } else {
                                reason
                            });
                        }
                        job.failed += 1;
                    }
                }
                downloader::Event::Canceled(idx) => {
                    if let Some(job) = self.job.as_mut() {
                        if let Some(it) = job.items.get_mut(idx) {
                            it.status = ItemStatus::Canceled;
                            it.speed = 0.0;
                        }
                        job.canceled += 1;
                    }
                }
                downloader::Event::Finished { ok, skipped, failed, canceled } => {
                    let mut summary = None;
                    if let Some(job) = self.job.as_mut() {
                        job.running = false;
                        job.engine = None;
                        job.ok = ok;
                        job.skipped = skipped;
                        job.failed = failed;
                        job.canceled = canceled;
                        job.message = format!(
                            "全部结束：成功 {ok} · 跳过 {skipped} · 失败 {failed} · 取消 {canceled}"
                        );
                        summary = Some((ok, skipped, failed, canceled));
                    }
                    if let Some((ok, skipped, failed, canceled)) = summary {
                        let kind = if failed > 0 { ToastKind::Warn } else { ToastKind::Ok };
                        self.toast(
                            format!("下载结束：成功 {ok}，跳过 {skipped}，失败 {failed}，取消 {canceled}"),
                            kind,
                        );
                        // 完成后刷新本地库（如果正开着）
                        if self.show_library {
                            self.reload_library(None);
                        }
                    }
                }
            }
        }
    }

    // ------------------------------ 本地库 ------------------------------

    /// 扫描下载目录（后台线程，避免大目录卡界面）
    fn reload_library(&mut self, ctx: Option<&egui::Context>) {
        if self.lib_loading {
            return;
        }
        self.lib_loading = true;
        let dir = self.resolve_out_dir();
        let (tx, rx) = mpsc::channel();
        self.lib_rx = Some(rx);
        let repaint = ctx.cloned();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            if let Ok(rd) = fs::read_dir(&dir) {
                for ent in rd.flatten() {
                    let path = ent.path();
                    let Ok(md) = ent.metadata() else { continue };
                    if md.is_dir() {
                        continue;
                    }
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if name.is_empty() || name.starts_with('.') {
                        continue;
                    }
                    let is_video = matches!(
                        path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),
                        "mp4" | "webm" | "mov" | "m4v"
                    );
                    out.push(LibEntry {
                        path,
                        size: md.len(),
                        modified: md.modified().unwrap_or(std::time::UNIX_EPOCH),
                        is_video,
                    });
                }
            }
            let _ = tx.send(out);
            if let Some(c) = repaint {
                c.request_repaint();
            }
        });
    }

    /// 删除一组文件（先弹确认再由界面调用这里）
    fn delete_files(&mut self, paths: &[PathBuf]) {
        let mut ok = 0;
        let mut fail: Vec<String> = Vec::new();
        for p in paths {
            match fs::remove_file(p) {
                Ok(_) => {
                    ok += 1;
                    self.lib.retain(|e| e.path != *p);
                    self.lib_selected.remove(p);
                    if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                        self.lib_thumbs.remove(&format!("file:{name}"));
                    }
                }
                Err(e) => fail.push(format!("{}：{e}", p.file_name().and_then(|n| n.to_str()).unwrap_or("?"))),
            }
        }
        if fail.is_empty() {
            self.toast(format!("已删除 {ok} 个文件"), ToastKind::Ok);
        } else {
            self.toast(format!("删除 {ok} 个，失败 {} 个：{}", fail.len(), fail.join("；")), ToastKind::Err);
        }
    }

    /// 清理下载目录里残留的 `.part`（下载中断留下的半成品）
    fn clean_parts(&mut self) {
        let dir = self.resolve_out_dir();
        let mut n = 0;
        let mut bytes = 0u64;
        if let Ok(rd) = fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                let name = p.file_name().and_then(|x| x.to_str()).unwrap_or("").to_string();
                if name.ends_with(".part") {
                    let sz = ent.metadata().map(|m| m.len()).unwrap_or(0);
                    if fs::remove_file(&p).is_ok() {
                        n += 1;
                        bytes += sz;
                    }
                }
            }
        }
        if n == 0 {
            self.toast("没有残留的 .part 临时文件", ToastKind::Ok);
        } else {
            self.toast(format!("清理了 {n} 个残留文件，释放 {}", downloader::fmt_bytes(bytes)), ToastKind::Ok);
        }
        self.reload_library(None);
    }

    fn lib_sorted(&self) -> Vec<LibEntry> {
        let mut v = self.lib.clone();
        match self.lib_sort {
            LibSort::Newest => v.sort_by(|a, b| b.modified.cmp(&a.modified)),
            LibSort::Largest => v.sort_by(|a, b| b.size.cmp(&a.size)),
            LibSort::Name => v.sort_by(|a, b| {
                a.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase()
                    .cmp(&b.path.file_name().unwrap_or_default().to_string_lossy().to_lowercase())
            }),
        }
        v
    }
}

fn default_out_dir() -> PathBuf {
    // 优先落盘到系统“图片”目录，找不到再退回当前目录/wallpapers
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    if let Some(h) = home {
        let pics = PathBuf::from(h).join("Pictures");
        if pics.is_dir() {
            return pics.join("wallpaper-dl");
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("wallpapers")
}

fn thumb_worker(rx: Arc<Mutex<Receiver<ThumbJob>>>, tx: Sender<ThumbOut>, ctx: egui::Context) {
    // 客户端按代理设置缓存：代理没变就一直复用同一个连接池；用户在设置里改了代理立刻生效。
    // （旧版在这里固定用直连客户端，导致开了代理后搜索有结果、所有缩略图却是一片空白）
    let mut cached: Option<(Option<String>, Option<reqwest::blocking::Client>)> = None;
    // 直连客户端：设置了代理但某个缩略图走代理失败时，回退直连再试一次（代理是公共节点时尤其有用）
    let direct: Option<reqwest::blocking::Client> = http::build_client().ok();
    loop {
        let job = {
            let guard = match rx.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            guard.recv()
        };
        let Ok(job) = job else { break };
        if job.local.is_none() {
            let want = job.proxy.clone().filter(|p| !p.trim().is_empty());
            if cached.as_ref().map(|(k, _)| k != &want).unwrap_or(true) {
                let c = http::build_client_with_proxy(want.as_deref())
                    .ok()
                    .or_else(|| http::build_client().ok());
                cached = Some((want, c));
            }
        }
        let client_ref = cached.as_ref().and_then(|(_, c)| c.as_ref());
        let result = (|| -> Result<egui::ColorImage, ()> {
            let bytes: Vec<u8> = if let Some(path) = job.local.as_ref() {
                std::fs::read(path).map_err(|_| ())?
            } else {
                // 用某个客户端把这张缩略图拉下来：按回退链逐个试
                // （例如 i3.wp.com → i0/i1/i2.wp.com：某个 CDN 分片被墙时自动换下一个）
                let fetch_with = |client: &reqwest::blocking::Client| -> Option<Vec<u8>> {
                    for url in http::thumb_fallback_urls(&job.url) {
                        let mut req = client
                            .get(&url)
                            .header("User-Agent", http::DEFAULT_UA)
                            .header("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8");
                        if let Some(r) = job.referer.as_deref() {
                            req = req.header("Referer", r);
                        }
                        let Ok(resp) = req.send() else { continue };
                        if !resp.status().is_success() {
                            continue;
                        }
                        match resp.bytes() {
                            Ok(b) if !b.is_empty() => return Some(b.to_vec()),
                            _ => continue,
                        }
                    }
                    None
                };
                // 先用当前客户端（有代理就是走代理）；失败且配了代理时，再用直连兜底一次
                let got = client_ref
                    .and_then(fetch_with)
                    .or_else(|| if client_ref.is_some() { direct.as_ref().and_then(fetch_with) } else { None });
                got.ok_or(())?
            };
            let img = image::load_from_memory(&bytes).map_err(|_| ())?;
            // 卡片缩略图保留 720×480 上限，在高分屏上也保持清晰
            let thumb = img.thumbnail(720, 480);
            let rgba = thumb.to_rgba8();
            let (w, h) = rgba.dimensions();
            Ok(egui::ColorImage::from_rgba_unmultiplied(
                [w as usize, h as usize],
                rgba.as_raw(),
            ))
        })();
        let _ = tx.send(ThumbOut { key: job.key, result });
        ctx.request_repaint();
    }
}

/// 大图预览工作线程：下载原图并解码，缩放到最多 1600×1000 的纹理
fn preview_worker(
    rx: Arc<Mutex<Receiver<PreviewJob>>>,
    tx: Sender<PreviewOut>,
    ctx: egui::Context,
) {
    // 同 thumb_worker：客户端跟着任务的代理走，否则开了代理也拉不到原图高清预览
    let mut cached: Option<(Option<String>, Option<reqwest::blocking::Client>)> = None;
    // 大图预览同理：走代理失败时回退直连再试一次
    let direct: Option<reqwest::blocking::Client> = http::build_client().ok();
    loop {
        let job = {
            let guard = match rx.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            guard.recv()
        };
        let Ok(job) = job else { break };
        let want = job.proxy.clone().filter(|p| !p.trim().is_empty());
        if cached.as_ref().map(|(k, _)| k != &want).unwrap_or(true) {
            let c = http::build_client_with_proxy(want.as_deref())
                .ok()
                .or_else(|| http::build_client().ok());
            cached = Some((want, c));
        }
        let client_ref = cached.as_ref().and_then(|(_, c)| c.as_ref());
        let result = (|| -> Result<egui::ColorImage, ()> {
            let fetch_with = |client: &reqwest::blocking::Client| -> Option<Vec<u8>> {
                let mut req = client
                    .get(&job.url)
                    .header("User-Agent", http::DEFAULT_UA)
                    .header("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8");
                if let Some(r) = job.referer.as_deref() {
                    req = req.header("Referer", r);
                }
                let resp = req.send().ok()?;
                if !resp.status().is_success() {
                    return None;
                }
                let b = resp.bytes().ok()?;
                if b.is_empty() { None } else { Some(b.to_vec()) }
            };
            let bytes = client_ref
                .and_then(fetch_with)
                .or_else(|| if client_ref.is_some() { direct.as_ref().and_then(fetch_with) } else { None })
                .ok_or(())?;
            let img = image::load_from_memory(&bytes).map_err(|_| ())?;
            let big = img.thumbnail(1600, 1000);
            let rgba = big.to_rgba8();
            let (w, h) = rgba.dimensions();
            Ok(egui::ColorImage::from_rgba_unmultiplied(
                [w as usize, h as usize],
                rgba.as_raw(),
            ))
        })();
        let _ = tx.send(PreviewOut { key: job.key, result });
        ctx.request_repaint();
    }
}

fn open_external(url: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

/// 人类可读的体积
fn human_size(n: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let f = n as f64;
    if n as f64 >= GB {
        format!("{:.2} GB", f / GB)
    } else if n as f64 >= MB {
        format!("{:.1} MB", f / MB)
    } else if n as f64 >= KB {
        format!("{:.0} KB", f / KB)
    } else {
        format!("{n} B")
    }
}

/// 经指定代理实际访问一个「需要代理的站点」：拿到任何 HTTP 响应（2xx / 401 / 403 / 429）就算代理可用。
/// 按顺序试多个站点并限制总耗时，避免单个站点抽风或限流把用户明明开着的代理误判成「不可用」。
fn probe_via_proxy(proxy: &str) -> Result<(String, u16), String> {
    const TARGETS: &[&str] = &[
        "https://wallhaven.cc/",
        "https://unsplash.com/",
        "https://www.backiee.com/",
    ];
    let client = http::build_client_ex(Some(proxy), Duration::from_secs(4), Duration::from_secs(6))
        .map_err(|e| format!("{e:#}"))?;
    let t0 = Instant::now();
    let mut last = String::new();
    for url in TARGETS {
        if t0.elapsed() > Duration::from_secs(11) {
            break;
        }
        match client.get(*url).send() {
            Ok(r) => {
                let code = r.status().as_u16();
                if r.status().is_success() || matches!(code, 401 | 403 | 429) {
                    return Ok(((*url).to_string(), code));
                }
                last = format!("{url} 返回 HTTP {code}");
            }
            Err(e) => last = format!("{url}：{e}"),
        }
    }
    Err(if last.is_empty() {
        "超时，没有拿到任何响应".to_string()
    } else {
        last
    })
}

/// 用系统默认程序打开一个本地文件（视频预览用）
fn open_file_external(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("cmd")
            .args(["/C", "start", "", &path.display().to_string()])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(path).spawn();
    }
}

/// 在系统文件管理器里「定位到」某个文件（资源管理器高亮选中）
fn reveal_in_folder(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let arg = format!("/select,{}", path.display());
        let _ = Command::new("explorer").arg(arg).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(parent) = path.parent() {
            let _ = Command::new("xdg-open").arg(parent).spawn();
        }
    }
}

/// 把 SystemTime 格式化成 `2026-12-18 14:03`（不引入 chrono，纯手算民用历）
fn fmt_time(t: std::time::SystemTime) -> String {
    let secs = t
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, mi) = (rem / 3600, (rem % 3600) / 60);
    // Howard Hinnant 的 civil_from_days 算法
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}")
}

fn open_folder(path: &str) {
    let p = Path::new(path);
    #[cfg(target_os = "windows")]
    {
        if p.exists() {
            let _ = Command::new("explorer").arg(p).spawn();
        }
    }
    #[cfg(target_os = "macos")]
    {
        if p.exists() {
            let _ = Command::new("open").arg(p).spawn();
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if p.exists() {
            let _ = Command::new("xdg-open").arg(p).spawn();
        }
    }
}

// ============================== 界面绘制辅助 ==============================

fn paint_glow_circles(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    // 极低透明度的密集同心圆叠加，近似平滑的径向光晕（1/255 级步进，基本看不出色带）
    let steps = 24u8;
    let per = ((color.a() as f32 / steps as f32) * 0.5).max(1.0).round() as u8;
    let c = with_alpha(color, per);
    for i in (1..=steps).rev() {
        let t = i as f32 / steps as f32;
        let r = radius * t.powf(0.9);
        painter.circle_filled(center, r, c);
    }
}

fn make_grain_texture(ctx: &egui::Context) -> TextureHandle {
    // 细颗粒抖动噪声：打破深色径向渐变的 8bit 色带，同时增加胶片质感
    let n = 128usize;
    let mut px = Vec::with_capacity(n * n * 4);
    let mut seed: u32 = 0x9E37_79B9;
    for _ in 0..(n * n) {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let v = (seed >> 8) as u8;
        let a = 1 + (v & 3);
        if v & 8 == 0 {
            px.extend_from_slice(&[255, 255, 255, a]);
        } else {
            px.extend_from_slice(&[0, 0, 0, a]);
        }
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([n, n], &px);
    ctx.load_texture("grain", img, egui::TextureOptions::NEAREST_REPEAT)
}

fn paint_aurora(ui: &Ui, grain: &TextureHandle) {
    let rect = ui.max_rect();
    let p = ui.painter();
    // Wallpaper Engine 式深色底：右上角冷蓝光晕 + 左下角极淡青色反光
    paint_glow_circles(
        p,
        pos2(rect.right() - rect.width() * 0.08, rect.top() + rect.height() * 0.02),
        rect.width() * 0.46,
        rgba(38, 150, 255, 46),
    );
    paint_glow_circles(
        p,
        pos2(rect.left() + rect.width() * 0.06, rect.bottom() - rect.height() * 0.04),
        rect.width() * 0.40,
        rgba(34, 211, 238, 22),
    );
    // 不叠加颗粒噪点：苹果风格追求干净通透的渐变底色
    let _ = grain;
}

fn parse_res(s: &str) -> Option<(u32, u32)> {
    let mut it = s.split(['x', '×', 'X']);
    let w = it.next()?.trim().parse::<u32>().ok()?;
    let h = it.next()?.trim().parse::<u32>().ok()?;
    if w > 0 && h > 0 { Some((w, h)) } else { None }
}

/// 计算纹理的 UV 裁剪区域，使图片按 cover 方式铺满目标矩形（不变形、不留白）
fn uv_for_cover(tex: Vec2, target: Vec2) -> Rect {
    let ta = (tex.x / tex.y.max(1.0)).max(0.01);
    let ra = (target.x / target.y.max(1.0)).max(0.01);
    if ta > ra {
        let keep = ra / ta;
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
    } else {
        let keep = ta / ra;
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(0.0, pad), pos2(1.0, 1.0 - pad))
    }
}

/// 程序内生成的窗口图标（64x64 蓝青渐变圆角方块 + 白色 W），不依赖外部资源
fn app_icon() -> egui::IconData {
    let n = 64usize;
    let mut px = vec![0u8; n * n * 4];
    let r_outer = 15.0f32;
    let c1 = (38.0f32, 150.0, 255.0);
    let c2 = (34.0f32, 211.0, 238.0);
    for y in 0..n {
        for x in 0..n {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // 圆角方形 SDF
            let dx = (fx - n as f32 * 0.5).abs() - (n as f32 * 0.5 - r_outer);
            let dy = (fy - n as f32 * 0.5).abs() - (n as f32 * 0.5 - r_outer);
            let ox = dx.max(0.0);
            let oy = dy.max(0.0);
            let dist = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - r_outer;
            let alpha = ((-dist).clamp(0.0, 1.0) * 255.0) as u8;
            if alpha == 0 {
                continue;
            }
            let t = (fx + fy) / (2.0 * n as f32);
            let (r, g, b) = (
                c1.0 + (c2.0 - c1.0) * t,
                c1.1 + (c2.1 - c1.1) * t,
                c1.2 + (c2.2 - c1.2) * t,
            );
            // W 字形：四段粗线
            let seg = |ax: f32, ay: f32, bx: f32, by: f32| -> f32 {
                let (px_, py_) = (fx - ax, fy - ay);
                let (vx, vy) = (bx - ax, by - ay);
                let len2 = vx * vx + vy * vy;
                let tt = ((px_ * vx + py_ * vy) / len2).clamp(0.0, 1.0);
                let (qx, qy) = (px_ - vx * tt, py_ - vy * tt);
                (qx * qx + qy * qy).sqrt()
            };
            let d = seg(17.0, 21.0, 26.0, 44.0)
                .min(seg(26.0, 44.0, 32.0, 30.0))
                .min(seg(32.0, 30.0, 38.0, 44.0))
                .min(seg(38.0, 44.0, 47.0, 21.0));
            let w_a = (2.9 - d).clamp(0.0, 1.0);
            let i = (y * n + x) * 4;
            let mixw = |bg: f32| (bg * (1.0 - w_a) + 255.0 * w_a).round().clamp(0.0, 255.0) as u8;
            px[i] = mixw(r);
            px[i + 1] = mixw(g);
            px[i + 2] = mixw(b);
            px[i + 3] = alpha;
        }
    }
    egui::IconData { rgba: px, width: n as u32, height: n as u32 }
}

fn fit_text(painter: &egui::Painter, text: &str, font_id: FontId, max_width: f32) -> String {
    if max_width <= 8.0 {
        return String::new();
    }
    let measure = |s: &str| -> f32 {
        painter
            .layout_no_wrap(s.to_string(), font_id.clone(), Color32::WHITE)
            .size()
            .x
    };
    if measure(text) <= max_width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        if measure(&candidate) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut out: String = chars[..lo.min(chars.len())].iter().collect();
    out.push('…');
    out
}

fn sidebar_row(
    ui: &mut Ui,
    icon: u8,
    label: &str,
    active: bool,
    badge: Option<usize>,
    ctx: &egui::Context,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let h = ctx.animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    let p = ui.painter().clone();
    if active {
        p.rect_filled(rect, Rounding::same(8.0), with_alpha(ACCENT, 88));
    } else if h > 0.01 {
        p.rect_filled(rect, Rounding::same(8.0), white_a((14.0 * h) as u8));
    }
    let c = if active { Color32::WHITE } else { mix(TEXT_SOFT, Color32::WHITE, h) };
    let ic = pos2(rect.left() + 17.0, rect.center().y);
    match icon {
        0 => {
            let icol = if active { Color32::WHITE } else { mix(ACCENT_SOFT, Color32::WHITE, h * 0.6) };
            p.circle_stroke(ic, 6.5, Stroke::new(1.6_f32, icol));
            p.line_segment([ic + vec2(-2.8, 2.8), ic + vec2(2.8, -2.8)], Stroke::new(1.6_f32, icol));
        }
        1 => {
            p.line_segment([ic + vec2(0.0, -5.5), ic + vec2(0.0, 2.5)], Stroke::new(1.6_f32, c));
            p.line_segment([ic + vec2(-3.5, -1.0), ic + vec2(0.0, 2.6)], Stroke::new(1.6_f32, c));
            p.line_segment([ic + vec2(3.5, -1.0), ic + vec2(0.0, 2.6)], Stroke::new(1.6_f32, c));
            p.line_segment([ic + vec2(-6.5, 4.5), ic + vec2(6.5, 4.5)], Stroke::new(1.6_f32, c));
        }
        _ => {
            p.circle_stroke(ic, 5.6, Stroke::new(1.6_f32, c));
            p.circle_filled(ic, 2.0, c);
        }
    }
    p.text(
        pos2(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        if active { bold(12.5) } else { font(12.5) },
        c,
    );
    if let Some(n) = badge {
        if n > 0 {
            let bp = pos2(rect.right() - 18.0, rect.center().y);
            let w = if n > 99 { 26.0 } else { 20.0 };
            let br = Rect::from_center_size(bp, vec2(w, 17.0));
            p.rect_filled(br, Rounding::same(8.5), ACCENT);
            p.text(
                br.center(),
                Align2::CENTER_CENTER,
                if n > 99 { "99+".to_string() } else { n.to_string() },
                bold(9.5),
                Color32::WHITE,
            );
        }
    }
    resp
}

/// 读取某个文件夹下的所有子文件夹（供内置文件夹选择器使用）
fn list_subdirs(dir: &str) -> Result<Vec<(String, String)>, String> {
    let rd = fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut out: Vec<(String, String)> = Vec::new();
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_dir() {
            if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                out.push((name.to_string(), p.display().to_string()));
            }
        }
    }
    out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    Ok(out)
}

/// 结果区顶部的快捷筛选胶囊按钮：选中时蓝底白字，一眼看出当前筛了什么
fn filter_chip(ui: &mut Ui, id: &str, label: &str, active: bool) -> Response {
    let f = if active { bold(11.5) } else { font(11.5) };
    let tw = ui.painter().layout_no_wrap(label.to_string(), f.clone(), Color32::WHITE).size().x;
    let size = vec2(tw + 22.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let h = ui.ctx().animate_bool_with_time(resp.id.with(id).with("h"), resp.hovered(), 0.12);
    let p = ui.painter().clone();
    let bg = if active {
        mix(ACCENT, ACCENT_SOFT, h * 0.35)
    } else {
        mix(white_a(10), white_a(26), h)
    };
    p.rect_filled(rect, Rounding::same(13.0), bg);
    p.rect_stroke(
        rect,
        Rounding::same(13.0),
        Stroke::new(
            1.0_f32,
            if active { with_alpha(Color32::WHITE, 70) } else { white_a(24 + (30.0 * h) as u8) },
        ),
    );
    if active {
        // 左侧小勾，强调「已启用」
        let c = pos2(rect.left() + 11.0, rect.center().y);
        p.line_segment([c + vec2(-3.0, 0.2), c + vec2(-0.8, 2.4)], Stroke::new(1.7_f32, Color32::WHITE));
        p.line_segment([c + vec2(-0.8, 2.4), c + vec2(3.2, -2.2)], Stroke::new(1.7_f32, Color32::WHITE));
        p.text(
            pos2(rect.left() + 18.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            f,
            Color32::WHITE,
        );
    } else {
        p.text(rect.center(), Align2::CENTER_CENTER, label, f, mix(MUTED, TEXT, h));
    }
    resp
}

/// 把站点的英文筛选词翻译成中文。
/// 请求时仍然发英文 slug（站点只认英文），只有界面显示用中文。
fn tag_text(slug: &str) -> &str {
    let key = slug.trim().to_ascii_lowercase();
    match key.as_str() {
        "cyberpunk" => "赛博朋克",
        "anime" => "动漫",
        "landscape" | "scenery" => "风景",
        "nature" => "自然",
        "city" => "城市",
        "space" | "star" => "星空",
        "minimal" => "极简",
        "abstract" => "抽象",
        "fantasy" => "奇幻",
        "car" => "汽车",
        "game" => "游戏",
        "pixel art" => "像素风",
        "naruto" => "火影忍者",
        "mountain" => "山景",
        "sunset" => "日落",
        "ocean" | "sea" => "海洋",
        "night" => "夜景",
        "sky" | "cloud" => "天空",
        "forest" => "森林",
        "desert" => "沙漠",
        "coffee" => "咖啡",
        "snow" | "winter" => "雪景",
        "road" => "公路",
        "street" => "街景",
        "beach" => "海滩",
        "flower" | "flowers" => "花卉",
        "rain" => "雨天",
        "animal" => "动物",
        "water" => "水面",
        "moon" => "月亮",
        "original" => "原创",
        "texture" => "纹理",
        "desk" => "桌面",
        "workspace" => "工位",
        "food" => "美食",
        "summer" => "夏天",
        "mountains" => "山景",
        "architecture" => "建筑",
        "autumn" | "fall" => "秋天",
        "office" => "办公",
        "people" => "人物",
        "fashion" => "时尚",
        "business" => "商务",
        "colorful" => "多彩",
        "evening" => "傍晚",
        "green" => "绿意",
        "outdoors" => "户外",
        "flat-lay" => "俯拍",
        "ai-images" => "AI 图",
        "free-4k-wallpapers" => "4K 壁纸",
        "background" | "backgrounds" => "背景",
        "abstract-backgrounds" => "抽象背景",
        _ => slug,
    }
}

fn tag_chip(ui: &mut Ui, text: &str, accent: bool) -> Response {
    let f = font(12.0);
    let tw = ui
        .painter()
        .layout_no_wrap(text.to_string(), f.clone(), Color32::WHITE)
        .size()
        .x;
    let (rect, resp) = ui.allocate_exact_size(vec2(tw + 24.0, 28.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let h = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    let p = ui.painter().clone();
    let fill = if accent {
        with_alpha(ACCENT, (50.0 + 50.0 * h) as u8)
    } else {
        mix(white_a(12), with_alpha(ACCENT, 64), h)
    };
    p.rect_filled(rect, Rounding::same(14.0), fill);
    p.rect_stroke(
        rect,
        Rounding::same(14.0),
        Stroke::new(
            1.0_f32,
            if accent {
                with_alpha(ACCENT, 170)
            } else {
                mix(white_a(22), with_alpha(ACCENT, 190), h)
            },
        ),
    );
    let col = if accent {
        ACCENT_SOFT
    } else {
        mix(TEXT_SOFT, Color32::WHITE, h)
    };
    p.text(rect.center(), Align2::CENTER_CENTER, text, f, col);
    resp
}

#[allow(dead_code)]
fn section_label(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).font(bold(12.0)).color(TEXT_SOFT));
    ui.add_space(2.0);
}

fn seg_row(ui: &mut Ui, id: &str, current: &mut String, opts: &[(&str, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (v, t) in opts {
            let active = current.as_str() == *v;
            let f = font(12.0);
            let tw = ui
                .painter()
                .layout_no_wrap((*t).to_string(), f.clone(), Color32::WHITE)
                .size()
                .x;
            let (rect, resp) = ui.allocate_exact_size(vec2(tw + 20.0, 28.0), Sense::click());
            let _ = id;
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            let h = ui
                .ctx()
                .animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
            let p = ui.painter().clone();
            let fill = if active {
                with_alpha(ACCENT, 90)
            } else {
                mix(white_a(12), white_a(28), h)
            };
            p.rect_filled(rect, Rounding::same(8.0), fill);
            p.rect_stroke(
                rect,
                Rounding::same(8.0),
                Stroke::new(
                    1.0_f32,
                    if active {
                        with_alpha(ACCENT_SOFT, 170)
                    } else {
                        mix(white_a(22), white_a(70), h)
                    },
                ),
            );
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                *t,
                f.clone(),
                if active { Color32::WHITE } else { mix(MUTED, TEXT, h) },
            );
            if resp.clicked() && !active {
                *current = (*v).to_string();
                changed = true;
            }
        }
    });
    changed
}

fn combo_row(
    ui: &mut Ui,
    id: &str,
    label: &str,
    current: &mut String,
    options: &[(&str, &str)],
) -> bool {
    let before = current.clone();
    ui.horizontal(|ui| {
        ui.add_sized(
            vec2(66.0, 30.0),
            egui::Label::new(RichText::new(label).font(font(12.0)).color(MUTED)),
        );
        let cur_text = options
            .iter()
            .find(|(v, _)| *v == current.as_str())
            .map(|(_, t)| *t)
            .unwrap_or("");
        egui::ComboBox::from_id_salt(id)
            .selected_text(RichText::new(cur_text).font(font(12.5)).color(TEXT))
            .width(170.0)
            .show_ui(ui, |ui| {
                for (v, t) in options {
                    ui.selectable_value(current, (*v).to_string(), *t);
                }
            });
    });
    *current != before
}

#[allow(dead_code)]
fn combo_box(
    ui: &mut Ui,
    id: &str,
    label: &str,
    current: &mut String,
    options: &[(&str, &str)],
) {
    ui.label(RichText::new(label).font(font(12.0)).color(MUTED));
    let cur_text = options
        .iter()
        .find(|(v, _)| *v == current.as_str())
        .map(|(_, t)| *t)
        .unwrap_or("");
    egui::ComboBox::from_id_salt(id)
        .selected_text(RichText::new(cur_text).font(font(12.5)).color(TEXT))
        .width(116.0)
        .show_ui(ui, |ui| {
            for (v, t) in options {
                ui.selectable_value(current, (*v).to_string(), *t);
            }
        });
    ui.add_space(4.0);
}

fn stat_chip(ui: &mut Ui, label: &str, value: usize, color: Color32) {
    let w = (ui.available_width() - 18.0) / 4.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w.max(56.0), 48.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(10.0), white_a(12));
    p.rect_stroke(rect, Rounding::same(10.0), Stroke::new(1.0_f32, white_a(18)));
    p.text(
        pos2(rect.center().x, rect.center().y - 8.0),
        Align2::CENTER_CENTER,
        value.to_string(),
        bold(15.0),
        color,
    );
    p.text(
        pos2(rect.center().x, rect.center().y + 10.0),
        Align2::CENTER_CENTER,
        label,
        font(10.5),
        MUTED,
    );
}

// ============================== eframe::App ==============================

impl eframe::App for WallpaperApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1) 收集后台线程消息（缩略图纹理直接用 ctx 加载）
        self.poll_channels_with_ctx(ctx);
        // 动态壁纸预览还在下载时，保持界面刷新（进度条要动）
        if let Some(pv) = &self.pv_video {
            let busy = pv.prog.lock().map(|p| p.state == 0).unwrap_or(false);
            if busy {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
        }

        // 2) 快捷键
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.confirm_delete.is_some() {
                self.confirm_delete = None;
            } else if self.preview_idx.is_some() {
                self.preview_idx = None;
            } else if self.show_library {
                self.show_library = false;
            } else if self.show_folder_modal {
                self.show_folder_modal = false;
            } else if self.show_filter_panel {
                self.show_filter_panel = false;
            } else {
                self.show_key_modal = false;
            }
        }
        // Ctrl+A：全选当前筛出的结果（不在输入框里时生效）
        if !self.search_focused
            && !self.show_folder_modal
            && !self.show_key_modal
            && self.preview_idx.is_none()
            && self.has_searched
            && !self.searching
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A))
        {
            self.toggle_select_all();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Slash)) && !ctx.wants_keyboard_input() {
            self.focus_search_now = true;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) && !self.searching {
            self.start_search(ctx);
        }
        if let Some(t) = &self.toast {
            if Instant::now() >= t.until {
                self.toast = None;
            }
        }

        // 3) 左侧图标导航栏
        egui::SidePanel::left("rail")
            .resizable(false)
            .exact_width(236.0)
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, white_a(12)))
                    .inner_margin(Margin::symmetric(12.0, 12.0)),
            )
            .show(ctx, |ui| self.ui_rail(ui, ctx));

        // 4) 右侧筛选面板（可开关）
        if self.show_filter_panel {
            egui::SidePanel::right("filter_panel")
                .resizable(false)
                .exact_width(288.0)
                .frame(
                    egui::Frame::none()
                        .fill(PANEL)
                        .stroke(Stroke::new(1.0_f32, white_a(12)))
                        .inner_margin(Margin::symmetric(18.0, 16.0)),
                )
                .show(ctx, |ui| self.ui_filter_panel(ui, ctx));
        }

        // 5) 底部操作栏
        egui::TopBottomPanel::bottom("dock")
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, white_a(16)))
                    .inner_margin(Margin::symmetric(18.0, 10.0)),
            )
            .show(ctx, |ui| self.ui_dock(ui, ctx));

        // 6) 主区域
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(Margin {
                        left: 22.0,
                        right: 22.0,
                        top: 14.0,
                        bottom: 8.0,
                    }),
            )
            .show(ctx, |ui| {
                paint_aurora(ui, &self.grain);
                self.ui_main(ui, ctx);
            });

        // 7) 浮层
        self.ui_preview_modal(ctx);
        self.ui_folder_modal(ctx);
        self.ui_job_panel(ctx);
        self.ui_key_modal(ctx);
        self.ui_confirm_delete(ctx);
        self.ui_toast(ctx);

        // 8) 需要动画/轮播时持续刷新
        let running = self.job.as_ref().map(|j| j.running).unwrap_or(false);
        let thumbs_loading = !self.thumb_queued.is_empty();
        let fading = self
            .thumb_born
            .values()
            .any(|t| t.elapsed() < Duration::from_millis(450));
        let banner_live = self.has_searched && !self.tasks.is_empty() && self.search_error.is_none();
        let hero_live = !self.has_searched && !self.searching;
        let preview_loading = self.preview_idx.is_some() && !self.preview_loading.is_empty();
        if self.searching || running || self.toast.is_some() || self.net_probing || (thumbs_loading && self.has_searched) || fading || hero_live || preview_loading {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if banner_live {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        // 关窗时先取消正在下载的任务，避免退出被后台线程拖住
        if ctx.input(|i| i.viewport().close_requested()) {
            if let Some(engine) = self.job.as_ref().and_then(|j| j.engine.clone()) {
                engine.cancel_all();
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(engine) = self.job.as_ref().and_then(|j| j.engine.clone()) {
            engine.cancel_all();
        }
    }
}

impl WallpaperApp {
    /// 代理检测结果（自动探测 / 手动测试共用一条通道）
    fn poll_proxy(&mut self, ctx: &egui::Context) {
        if let Some(rx) = self.proxy_rx.take() {
            match rx.try_recv() {
                Ok(Ok(p)) => {
                    let from_free = self.free_proxy_busy;
                    self.free_proxy_busy = false;
                    self.proxy = p.clone();
                    self.proxy_state = ProxyState::Ok(p.clone());
                    self.persist();
                    if from_free {
                        self.toast(
                            format!("已启用内置免费代理 {p}（公共节点，失效就再点一次「免费代理」）"),
                            ToastKind::Ok,
                        );
                    } else {
                        self.toast("代理可用，已保存", ToastKind::Ok);
                    }
                    // 自动检测成功后，如果现在页面是空的或刚才报错，立刻用新代理重新加载
                    // —— 别让用户「检测成功」之后还要自己再点一次搜索/来源
                    if self.has_searched && !self.searching && (self.tasks.is_empty() || self.search_error.is_some()) {
                        self.start_search(ctx);
                    }
                }
                Ok(Err(msg)) => {
                    self.free_proxy_busy = false;
                    self.proxy_state = ProxyState::Bad(msg.clone());
                    self.toast(msg, ToastKind::Warn);
                }
                Err(TryRecvError::Empty) => self.proxy_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.free_proxy_busy = false;
                    self.proxy_state = ProxyState::Bad("检测线程意外退出".to_string());
                }
            }
        }
    }

    fn poll_channels_with_ctx(&mut self, ctx: &egui::Context) {
        self.poll_proxy(ctx);
        // 本地库扫描结果
        let mut lib_done = None;
        if let Some(rx) = &self.lib_rx {
            if let Ok(list) = rx.try_recv() {
                lib_done = Some(list);
            }
        }
        if let Some(list) = lib_done {
            self.lib_rx = None;
            self.lib_loading = false;
            self.lib = list;
            let alive: std::collections::HashSet<PathBuf> =
                self.lib.iter().map(|e| e.path.clone()).collect();
            self.lib_selected.retain(|p| alive.contains(p));
        }
        // 缩略图（需要 ctx.load_texture）
        while let Ok(out) = self.thumb_out_rx.try_recv() {
            self.thumb_queued.remove(&out.key);
            if out.key.starts_with("file:") {
                match out.result {
                    Ok(img) => {
                        let handle = ctx.load_texture(
                            format!("lthumb_{}", out.key),
                            img,
                            TextureOptions::LINEAR,
                        );
                        self.lib_thumbs.insert(out.key, handle);
                    }
                    Err(()) => {
                        self.lib_thumb_failed.insert(out.key);
                    }
                }
                continue;
            }
            match out.result {
                Ok(img) => {
                    if !self.textures.contains_key(&out.key) {
                        let name = format!("thumb_{}", out.key);
                        let handle = ctx.load_texture(name, img, TextureOptions::LINEAR);
                        self.thumb_born.insert(out.key.clone(), Instant::now());
                        self.textures.insert(out.key, handle);
                    }
                }
                Err(()) => {
                    self.texture_failed.insert(out.key);
                }
            }
        }
        // 高清预览图结果
        while let Ok(out) = self.preview_out_rx.try_recv() {
            self.preview_loading.remove(&out.key);
            match out.result {
                Ok(img) => {
                    let handle = ctx.load_texture(
                        format!("preview_{}", out.key),
                        img,
                        TextureOptions::LINEAR,
                    );
                    self.preview_tex.insert(out.key.clone(), handle);
                    self.preview_tex_order.push(out.key.clone());
                    // 最多缓存 4 张高清预览，超出后淘汰最早的
                    while self.preview_tex_order.len() > 4 {
                        let old = self.preview_tex_order.remove(0);
                        self.preview_tex.remove(&old);
                    }
                }
                Err(()) => {
                    self.preview_failed.insert(out.key);
                }
            }
        }
        // Key 在线校验结果
        let mut key_done = None;
        if let Some(rx) = &self.key_test_rx {
            if let Ok(list) = rx.try_recv() {
                key_done = Some(list);
            }
        }
        if let Some(list) = key_done {
            self.key_test_rx = None;
            let mut ok_n = 0;
            let mut bad_n = 0;
            for (id, ok) in list {
                self.key_test.insert(id, if ok { KeyTest::Ok } else { KeyTest::Fail });
                if ok {
                    ok_n += 1;
                } else {
                    bad_n += 1;
                }
            }
            if bad_n == 0 {
                self.toast(format!("{ok_n} 个 Key 全部可用"), ToastKind::Ok);
            } else {
                self.toast(
                    format!("{ok_n} 个可用，{bad_n} 个不可用（看 Key 那一行的 ✘）"),
                    ToastKind::Warn,
                );
            }
        }
        // 网络检测结果
        let mut net_done = None;
        if let Some(rx) = &self.net_rx {
            if let Ok(list) = rx.try_recv() {
                net_done = Some(list);
            }
        }
        if let Some(list) = net_done {
            for (i, state, _ms) in list {
                if i < self.net.len() {
                    self.net[i] = state;
                }
            }
            self.net_rx = None;
            self.net_probing = false;
        }
        self.poll_channels(ctx);
    }

// ------------------------------ 左侧导航栏 ------------------------------

    fn ui_rail(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.spacing_mut().item_spacing.y = 4.0;

        // 品牌区（苹果风格：大标题 + 细副标题）
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            let (logo, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
            let p = ui.painter().clone();
            p.rect_filled(logo, Rounding::same(9.0), ACCENT);
            p.rect_filled(
                Rect::from_min_max(logo.left_top() + vec2(1.5, 1.5), pos2(logo.right() - 1.5, logo.center().y)),
                Rounding::same(8.0),
                rgba(120, 220, 255, 70),
            );
            p.rect_stroke(logo, Rounding::same(9.0), Stroke::new(1.0_f32, white_a(60)));
            p.text(logo.center(), Align2::CENTER_CENTER, "W", bold(15.0), Color32::WHITE);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("壁纸工坊").font(bold(15.0)).color(TEXT));
                ui.label(RichText::new("Wallpaper Studio").font(font(9.5)).color(FAINT));
            });
        });
        ui.add_space(10.0);

        // 主导航
        if sidebar_row(ui, 0, "发现", !self.has_searched && !self.show_library, None, ctx).clicked() {
            self.go_discover();
        }
        let sel = self.basket.len();
        if sidebar_row(
            ui,
            1,
            "下载任务",
            self.show_job_panel,
            if sel > 0 { Some(sel) } else { None },
            ctx,
        )
        .clicked()
        {
            self.show_job_panel = !self.show_job_panel;
        }
        if sidebar_row(ui, 2, "本地库", self.show_library, None, ctx).clicked() {
            self.show_library = !self.show_library;
            if self.show_library {
                self.lib_loading = false;
                self.lib_auto_scanned = false;
                // 下载已结束的「下载结束」浮层会挡住本地库右上角的删除/排序，进本地库时自动收起；还在下载就留着方便看进度
                let finished = self.job.as_ref().map(|j| !j.running).unwrap_or(true);
                if finished {
                    self.show_job_panel = false;
                }
            }
        }
        if sidebar_row(ui, 3, "设置与 API Key", self.show_key_modal, None, ctx).clicked() {
            self.show_key_modal = true;
        }
        ui.add_space(6.0);
        let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(sep, 0.0, SEP);
        ui.add_space(4.0);

        // 壁纸源标题 + 连通性检测按钮
        ui.horizontal(|ui| {
            ui.label(RichText::new("壁纸源").font(bold(11.0)).color(FAINT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if self.net_probing { "检测中…" } else { "检测连接" };
                let b = egui::Button::new(
                    RichText::new(label).font(font(10.5)).color(if self.net_probing { FAINT } else { ACCENT_SOFT }),
                )
                .frame(false);
                let resp = ui.add_enabled(!self.net_probing, b);
                if resp.clicked() {
                    self.start_net_probe(ctx);
                }
            });
        });

        // 来源列表（按“国内直连 / 需代理”分组）
        let mut clicked: Option<usize> = None;
        let mut cat_switch: Option<usize> = None;
        let scroll_h = (ui.available_height() - 40.0).max(140.0);
        egui::ScrollArea::vertical()
            .id_salt("src_scroll")
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                // 分类过滤：一次只留一类来源，减少「到底该点哪个」的决策成本
                let mut new_cat = self.cat_filter;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    for (label, kind) in [
                        ("全部", None),
                        ("图片", Some(MediaKind::Image)),
                        ("动态", Some(MediaKind::Video)),
                        ("素材", Some(MediaKind::Material)),
                    ] {
                        let on = self.cat_filter == kind;
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .font(font(10.5))
                                .color(if on { Color32::WHITE } else { MUTED }),
                        )
                        .fill(if on { with_alpha(ACCENT, 120) } else { white_a(10) })
                        .stroke(Stroke::new(1.0_f32, white_a(if on { 40 } else { 18 })))
                        .rounding(Rounding::same(7.0))
                        .min_size(vec2(38.0, 22.0));
                        if ui.add(btn).clicked() {
                            new_cat = kind;
                        }
                    }
                });
                if new_cat != self.cat_filter {
                    self.cat_filter = new_cat;
                    // 当前来源被这一分类过滤掉了：自动切到该分类的第一个来源，
                    // 否则用户看到的是「空分类 + 不相干的页面」，会以为程序坏了
                    if !self.cat_ok(&SOURCES[self.source_idx]) {
                        if let Some((i, _)) = SOURCES.iter().enumerate().find(|(_, s)| self.cat_ok(s))
                        {
                            cat_switch = Some(i);
                        }
                    }
                }
                for group in [CnAccess::Direct, CnAccess::Proxy] {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(group.label())
                                .font(bold(10.5))
                                .color(FAINT),
                        );
                        let total = SOURCES
                            .iter()
                            .filter(|s| s.access == group && self.cat_ok(s))
                            .count();
                        let ok = SOURCES
                            .iter()
                            .enumerate()
                            .filter(|(i, s)| {
                                s.access == group
                                    && self.cat_ok(s)
                                    && matches!(self.net[*i], NetState::Ok(_))
                            })
                            .count();
                        let mut tip = format!("{total} 个");
                        if self.net.iter().any(|n| matches!(n, NetState::Ok(_) | NetState::Fail)) {
                            tip = format!("{ok}/{total} 可连通");
                        }
                        ui.label(RichText::new(tip).font(font(10.0)).color(FAINT));
                    });
                    ui.add_space(2.0);

                    for (i, s) in SOURCES.iter().enumerate() {
                        if s.access != group || !self.cat_ok(s) {
                            continue;
                        }
                        let active = i == self.source_idx;
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                        let h = ui
                            .ctx()
                            .animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
                        let p = ui.painter().clone();
                        if active {
                            p.rect_filled(rect, Rounding::same(8.0), with_alpha(ACCENT, 78));
                        } else if h > 0.01 {
                            p.rect_filled(rect, Rounding::same(8.0), white_a((14.0 * h) as u8));
                        }
                        let b = Rect::from_center_size(
                            pos2(rect.left() + 16.0, rect.center().y),
                            vec2(22.0, 22.0),
                        );
                        p.rect_filled(b, Rounding::same(6.0), s.c1);
                        p.text(b.center(), Align2::CENTER_CENTER, s.badge, bold(8.0), Color32::WHITE);

                        // 右侧状态点（连通性实测结果）+ Key 标记
                        let mut rx = rect.right() - 11.0;
                        match self.net[i] {
                            NetState::Unknown => {}
                            NetState::Checking => {
                                p.circle_filled(pos2(rx, rect.center().y), 3.6, WARN);
                                rx -= 11.0;
                            }
                            NetState::Ok(_) => {
                                p.circle_filled(pos2(rx, rect.center().y), 3.6, OK);
                                rx -= 11.0;
                            }
                            NetState::Limited(_) => {
                                p.circle_filled(pos2(rx, rect.center().y), 3.6, WARN);
                                rx -= 11.0;
                            }
                            NetState::Fail => {
                                p.circle_filled(pos2(rx, rect.center().y), 3.6, ERR);
                                rx -= 11.0;
                            }
                        }
                        if s.media.is_video() {
                            let vr = Rect::from_center_size(pos2(rx - 11.0, rect.center().y), vec2(20.0, 15.0));
                            p.rect_filled(vr, Rounding::same(4.5), rgba(191, 90, 242, 40));
                            p.rect_stroke(vr, Rounding::same(4.5), Stroke::new(1.0_f32, rgba(191, 90, 242, 120)));
                            p.text(vr.center(), Align2::CENTER_CENTER, "动", bold(8.0), ACCENT2);
                            rx -= 24.0;
                        }
                        if s.needs_key && !self.key_has(s.id) {
                            let kr = Rect::from_center_size(pos2(rx - 11.0, rect.center().y), vec2(22.0, 15.0));
                            p.rect_filled(kr, Rounding::same(4.5), rgba(255, 214, 10, 30));
                            p.rect_stroke(kr, Rounding::same(4.5), Stroke::new(1.0_f32, rgba(255, 214, 10, 100)));
                            p.text(kr.center(), Align2::CENTER_CENTER, "Key", bold(7.5), WARN);
                        }

                        let f = if active { bold(12.5) } else { font(12.5) };
                        let name_w = (rect.width() - 36.0 - 34.0).max(40.0);
                        let nm = fit_text(&p, s.name, f.clone(), name_w);
                        p.text(
                            pos2(rect.left() + 32.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            nm,
                            f,
                            if active { Color32::WHITE } else { mix(TEXT_SOFT, Color32::WHITE, h) },
                        );
                        if resp.clicked() {
                            clicked = Some(i);
                        }
                    }
                    ui.add_space(6.0);
                }
                ui.label(
                    RichText::new("绿点可连通 · 红点超时（点上方「检测连接」实测）")
                        .font(font(9.5))
                        .color(FAINT),
                );
            });

        if let Some(i) = clicked {
            self.select_source(i, ctx);
        } else if let Some(i) = cat_switch {
            self.select_source(i, ctx);
        }

        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("壁纸工坊 v{}", env!("CARGO_PKG_VERSION")))
                    .font(font(10.0))
                    .color(FAINT),
            );
        });
    }

    // ------------------------------ 右侧筛选面板 ------------------------------

    fn ui_filter_panel(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let active_n = self.active_filter_count();
        ui.horizontal(|ui| {
            ui.label(RichText::new("筛选").font(bold(17.0)).color(TEXT));
            if active_n > 0 {
                let pill = Rect::from_min_size(
                    pos2(ui.cursor().left() + 4.0, ui.cursor().top() + 3.0),
                    vec2(76.0, 18.0),
                );
                ui.painter().rect_filled(pill, Rounding::same(9.0), with_alpha(ACCENT, 60));
                ui.painter().text(
                    pill.center(),
                    Align2::CENTER_CENTER,
                    format!("已启用 {active_n} 项"),
                    bold(9.5),
                    ACCENT_SOFT,
                );
                ui.add_space(66.0);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let b = egui::Button::new(RichText::new("×").font(font(14.0)).color(MUTED)).frame(false);
                if ui.add(b).clicked() {
                    self.show_filter_panel = false;
                }
            });
        });
        ui.label(
            RichText::new(format!(
                "当前站点：{}　·　带「立刻生效」的选项点一下马上过滤，不用重新搜索",
                self.current_source().name
            ))
            .font(font(11.0))
            .color(MUTED),
        );
        ui.add_space(10.0);

        egui::ScrollArea::vertical()
            .id_salt("filter_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // ① 最容易理解的筛选放最上面，并写明「立刻生效」
                ui.label(RichText::new("要看多清晰的图？立刻生效").font(bold(12.5)).color(TEXT_SOFT));
                ui.label(
                    RichText::new("想找能当 4K 壁纸的就点 4K+，只会留下短边 ≥2160 的图片")
                        .font(font(10.5))
                        .color(FAINT),
                );
                ui.add_space(3.0);
                let mut res_val = self.filter.min_side.to_string();
                if seg_row(
                    ui,
                    "f_min_side",
                    &mut res_val,
                    &[("0", "不限"), ("1080", "1080P+"), ("1440", "2K+"), ("2160", "4K+")],
                ) {
                    self.filter.min_side = res_val.parse().unwrap_or(0);
                }
                ui.add_space(10.0);

                ui.label(RichText::new("横屏还是竖屏？立刻生效").font(bold(12.5)).color(TEXT_SOFT));
                ui.label(
                    RichText::new("电脑桌面选「横屏」，平板或手机选「竖屏」")
                        .font(font(10.5))
                        .color(FAINT),
                );
                ui.add_space(3.0);
                let mut asp = self.filter.aspect.clone();
                if seg_row(
                    ui,
                    "f_aspect",
                    &mut asp,
                    &[("", "全部"), ("landscape", "横屏"), ("portrait", "竖屏")],
                ) {
                    self.filter.aspect = asp;
                }

                // ② 来源专属选项：用分段按钮代替下拉框，一眼看清有哪些选择
                let sid = self.current_source().id;
                let mut order_opts: Option<&[(&str, &str)]> = None;
                match sid {
                    "unsplash" => order_opts = Some(&[("relevant", "相关度"), ("latest", "最新")]),
                    "pixabay" => order_opts = Some(&[("popular", "热门"), ("latest", "最新")]),
                    "abyss" => order_opts = Some(&[("highest_rated", "最高评分"), ("newest", "最新")]),
                    "interfacelift" => {
                        order_opts = Some(&[("date", "最新"), ("downloads", "下载最多"), ("rating", "评分最高")])
                    }
                    _ => {}
                }
                if let Some(opts) = order_opts {
                    ui.add_space(12.0);
                    ui.label(RichText::new("按什么排序？需重新搜索").font(bold(12.5)).color(TEXT_SOFT));
                    ui.add_space(3.0);
                    let before = self.filter.order.clone();
                    seg_row(ui, "f_order", &mut self.filter.order, opts);
                    if self.filter.order != before && self.has_searched && !self.searching {
                        self.start_search(ctx);
                    }
                }

                // 动态壁纸（Mixkit）：分类 + 清晰度，都是“点一下就能换一批”
                if sid == "mixkit" {
                    ui.add_space(12.0);
                    ui.label(RichText::new("素材分类（需重新搜索）").font(bold(12.5)).color(TEXT_SOFT));
                    ui.label(
                        RichText::new("不填关键词时按分类浏览；填了关键词就按关键词搜")
                            .font(font(10.5))
                            .color(FAINT),
                    );
                    ui.add_space(3.0);
                    let cats: Vec<(&str, &str)> = crate::mixkit::CATEGORIES.to_vec();
                    let before = self.filter.image_type.clone();
                    // 分段按钮太多，这里用两行小胶囊
                    for chunk in cats.chunks(4) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for (slug, label) in chunk {
                                let active = self.filter.image_type == *slug;
                                if filter_chip(ui, &format!("mix_{slug}"), label, active).clicked() {
                                    self.filter.image_type = (*slug).to_string();
                                }
                            }
                        });
                    }
                    if self.filter.image_type != before && self.has_searched && !self.searching {
                        self.start_search(ctx);
                    }
                    ui.add_space(10.0);
                    ui.label(RichText::new("视频清晰度（需重新搜索）").font(bold(12.5)).color(TEXT_SOFT));
                    ui.label(
                        RichText::new("1080p 单个文件可能上百 MB，先用 720p 试水")
                            .font(font(10.5))
                            .color(FAINT),
                    );
                    ui.add_space(3.0);
                    let before = self.filter.size.clone();
                    seg_row(
                        ui,
                        "f_vsize",
                        &mut self.filter.size,
                        &[("720", "720p"), ("1080", "1080p")],
                    );
                    if self.filter.size != before && self.has_searched && !self.searching {
                        self.start_search(ctx);
                    }
                }
                if matches!(sid, "unsplash" | "pexels" | "pixabay") {
                    let opts: &[(&str, &str)] = if sid == "pixabay" {
                        &[("", "不限"), ("horizontal", "横向"), ("vertical", "纵向")]
                    } else if sid == "pexels" {
                        &[("", "不限"), ("landscape", "横向"), ("portrait", "纵向"), ("square", "方形")]
                    } else {
                        &[("", "不限"), ("landscape", "横向"), ("portrait", "纵向"), ("squarish", "方形")]
                    };
                    ui.add_space(12.0);
                    ui.label(RichText::new("让网站按方向过滤（需重新搜索）").font(bold(12.5)).color(TEXT_SOFT));
                    ui.add_space(3.0);
                    if combo_row(ui, "f_orientation", "方向", &mut self.filter.orientation, opts) {
                        if self.has_searched && !self.searching {
                            self.start_search(ctx);
                        }
                    }
                }
                if sid == "pixabay" {
                    let before = self.filter.image_type.clone();
                    ui.add_space(10.0);
                    ui.label(RichText::new("内容类型（需重新搜索）").font(bold(12.5)).color(TEXT_SOFT));
                    ui.add_space(3.0);
                    seg_row(
                        ui,
                        "f_type",
                        &mut self.filter.image_type,
                        &[("photo", "照片"), ("illustration", "插画"), ("vector", "矢量")],
                    );
                    if self.filter.image_type != before && self.has_searched && !self.searching {
                        self.start_search(ctx);
                    }
                }
                if sid == "pexels" {
                    ui.add_space(12.0);
                    ui.label(RichText::new("图片尺寸偏好（需重新搜索）").font(bold(12.5)).color(TEXT_SOFT));
                    ui.add_space(3.0);
                    if combo_row(
                        ui,
                        "f_size",
                        "尺寸",
                        &mut self.filter.size,
                        &[("", "不限"), ("large", "大"), ("medium", "中"), ("small", "小")],
                    ) {
                        if self.has_searched && !self.searching {
                            self.start_search(ctx);
                        }
                    }
                }
                if sid == "interfacelift" {
                    ui.add_space(12.0);
                    ui.label(RichText::new("目标分辨率（需重新搜索）").font(bold(12.5)).color(TEXT_SOFT));
                    ui.add_space(3.0);
                    let before = self.filter.resolution.clone();
                    seg_row(
                        ui,
                        "f_res",
                        &mut self.filter.resolution,
                        &[
                            ("2560x1600", "2560×1600"),
                            ("1920x1080", "1920×1080"),
                            ("3840x2160", "3840×2160"),
                            ("1680x1050", "1680×1050"),
                            ("1440x900", "1440×900"),
                        ],
                    );
                    if self.filter.resolution != before && self.has_searched && !self.searching {
                        self.start_search(ctx);
                    }
                }
                if sid == "konachan" || sid == "yande" {
                    ui.add_space(12.0);
                    ui.label(RichText::new("内容分级（需重新搜索）").font(bold(12.5)).color(TEXT_SOFT));
                    ui.label(
                        RichText::new("默认只看安全的 SFW 内容")
                            .font(font(10.5))
                            .color(FAINT),
                    );
                    ui.add_space(3.0);
                    let before = self.filter.rating.clone();
                    seg_row(
                        ui,
                        "f_rating",
                        &mut self.filter.rating,
                        &[
                            ("safe", "仅 SFW"),
                            ("questionable", "擦边"),
                            ("explicit", "NSFW"),
                            ("all", "全部"),
                        ],
                    );
                    if self.filter.rating != before && self.has_searched && !self.searching {
                        self.start_search(ctx);
                    }
                    if sid == "konachan" {
                        let before = self.filter.safe_mirror;
                        ui.checkbox(
                            &mut self.filter.safe_mirror,
                            RichText::new("走 konachan.net 安全镜像").font(font(12.0)).color(MUTED),
                        );
                        if self.filter.safe_mirror != before && self.has_searched && !self.searching {
                            self.start_search(ctx);
                        }
                    }
                }
                if matches!(sid, "desktopography" | "simpledesktops" | "interfacelift") {
                    ui.add_space(12.0);
                    ui.label(RichText::new("列表页 URL（高级选项，可留空）").font(bold(12.5)).color(TEXT_SOFT));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.filter.custom_url)
                            .hint_text(RichText::new("留空就用默认入口").font(font(12.0)).color(FAINT))
                            .font(font(12.0))
                            .desired_width(ui.available_width())
                            .margin(Margin::symmetric(8.0, 6.0)),
                    );
                }

                // ③ 数量与并发
                ui.add_space(14.0);
                ui.label(RichText::new("每次搜索加载多少张？").font(bold(12.5)).color(TEXT_SOFT));
                ui.add_space(3.0);
                let mut limit_val = self.limit.to_string();
                if seg_row(
                    ui,
                    "f_limit",
                    &mut limit_val,
                    &[("12", "12"), ("24", "24"), ("48", "48"), ("96", "96")],
                ) {
                    if let Ok(v) = limit_val.parse::<usize>() {
                        self.limit = v;
                        self.persist();
                    }
                }
                ui.add_space(10.0);
                ui.label(RichText::new("同时下载几个文件？").font(bold(12.5)).color(TEXT_SOFT));
                ui.label(
                    RichText::new("网速慢就别开太多，4 个线程最稳")
                        .font(font(10.5))
                        .color(FAINT),
                );
                ui.add_space(3.0);
                let mut conc_val = self.conc.to_string();
                if seg_row(
                    ui,
                    "f_conc",
                    &mut conc_val,
                    &[("2", "2"), ("4", "4"), ("6", "6"), ("8", "8")],
                ) {
                    if let Ok(v) = conc_val.parse::<usize>() {
                        self.conc = v;
                        self.persist();
                    }
                }

                ui.add_space(14.0);
                let primary = egui::Button::new(
                    RichText::new("按以上设置重新搜索").font(bold(13.0)).color(Color32::WHITE),
                )
                .fill(ACCENT)
                .stroke(Stroke::new(1.0_f32, white_a(40)))
                .rounding(Rounding::same(9.0))
                .min_size(vec2(ui.available_width(), 38.0));
                if ui.add(primary).clicked() && !self.searching {
                    self.start_search(ctx);
                }
                ui.add_space(4.0);
                let reset = egui::Button::new(
                    RichText::new("全部恢复默认").font(font(12.5)).color(MUTED),
                )
                .fill(white_a(10))
                .stroke(Stroke::new(1.0_f32, white_a(24)))
                .rounding(Rounding::same(9.0))
                .min_size(vec2(ui.available_width(), 34.0));
                if ui.add(reset).clicked() {
                    let id = self.current_source().id;
                    self.filter = FilterState::for_source(id);
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new("提示：改完「清晰度 / 横竖屏」后，结果区会立刻只剩符合条件的壁纸。")
                        .font(font(10.5))
                        .color(FAINT),
                );
            });
    }

    // ------------------------------ 底部操作栏 ------------------------------

    fn ui_dock(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let running = self.job.as_ref().map(|j| j.running).unwrap_or(false);
        // 第一行：下载位置（醒目展示 + 选择文件夹 + 打开）
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let row_w = ui.available_width();
            ui.label(RichText::new("下载到").font(bold(12.0)).color(TEXT_SOFT));
            let (fold, _) = ui.allocate_exact_size(vec2(15.0, 15.0), Sense::hover());
            let p = ui.painter().clone();
            p.rect_filled(
                Rect::from_min_max(fold.left_top() + vec2(0.0, 2.5), fold.right_bottom()),
                Rounding::same(2.5),
                ACCENT_SOFT,
            );
            p.rect_filled(
                Rect::from_min_max(fold.left_top(), pos2(fold.left() + 8.0, fold.top() + 5.0)),
                Rounding::same(1.5),
                ACCENT_SOFT,
            );
            let edit_w = (row_w - 330.0).clamp(200.0, 620.0);
            let out_resp = ui.add(
                egui::TextEdit::singleline(&mut self.out_dir)
                    .font(font(12.5))
                    .desired_width(edit_w)
                    .hint_text(RichText::new("选择或输入保存文件夹").color(FAINT))
                    .margin(Margin::symmetric(8.0, 5.0)),
            );
            if out_resp.lost_focus() {
                self.persist();
            }
            let pick = egui::Button::new(
                RichText::new("选择文件夹…").font(font(12.0)).color(TEXT_SOFT),
            )
            .fill(white_a(14))
            .stroke(Stroke::new(1.0_f32, white_a(26)))
            .rounding(Rounding::same(8.0))
            .min_size(vec2(94.0, 28.0));
            if ui.add(pick).clicked() {
                self.open_folder_picker();
            }
            let open = egui::Button::new(RichText::new("打开文件夹").font(font(12.0)).color(TEXT_SOFT))
                .fill(white_a(14))
                .stroke(Stroke::new(1.0_f32, white_a(26)))
                .rounding(Rounding::same(8.0))
                .min_size(vec2(84.0, 28.0));
            if ui.add(open).clicked() {
                let d = self.resolve_out_dir();
                let _ = fs::create_dir_all(&d);
                open_folder(&d.display().to_string());
            }
        });
        ui.add_space(7.0);

        // 第二行：已选数量 + 清空 + 并发 + 下载
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            let n = self.basket.len();
            let srcs: std::collections::HashSet<&str> =
                self.basket.iter().map(|t| t.source.as_str()).collect();
            ui.label(
                RichText::new(n.to_string())
                    .font(bold(19.0))
                    .color(if n > 0 { ACCENT_SOFT } else { MUTED }),
            );
            ui.label(RichText::new("项已选").font(font(12.0)).color(MUTED));
            if n > 0 && srcs.len() > 1 {
                ui.label(
                    RichText::new(format!("来自 {} 个来源", srcs.len()))
                        .font(font(10.5))
                        .color(ACCENT_SOFT),
                );
            }
            if n > 0 {
                let clr = egui::Button::new(RichText::new("清空").font(font(11.5)).color(MUTED))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0_f32, white_a(22)))
                    .rounding(Rounding::same(7.0))
                    .min_size(vec2(48.0, 24.0));
                if ui.add(clr).clicked() {
                    self.basket.clear();
                    self.selected.clear();
                }
            } else if !self.tasks.is_empty() {
                let vis_n = self.visible_indices().len();
                let all_btn = egui::Button::new(
                    RichText::new(format!("全选当前 {vis_n} 张"))
                        .font(bold(11.5))
                        .color(ACCENT_SOFT),
                )
                .fill(with_alpha(ACCENT, 34))
                .stroke(Stroke::new(1.0_f32, with_alpha(ACCENT_SOFT, 110)))
                .rounding(Rounding::same(7.0))
                .min_size(vec2(104.0, 26.0));
                if ui.add(all_btn).clicked() {
                    self.toggle_select_all();
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new("并发").font(font(12.0)).color(MUTED));
            let before = self.conc;
            egui::ComboBox::from_id_salt("conc")
                .selected_text(RichText::new(self.conc.to_string()).font(font(12.5)).color(TEXT))
                .width(54.0)
                .show_ui(ui, |ui| {
                    for n in [2usize, 4, 6, 8] {
                        ui.selectable_value(&mut self.conc, n, format!("{n} 线程"));
                    }
                });
            if before != self.conc {
                self.persist();
            }
            let hint = if n == 0 {
                "点卡片勾选，或在空白处按住鼠标拖一个框 / 按住 Shift 点选一段；选完点「下载所选」"
            } else {
                "点卡片单选 · 点右上角⭕可多选 · 按住 Ctrl 多选 / Shift 连选 · 空白处拖动框选 · 已选会一直留在篮子里，翻页、换来源都不丢"
            };
            ui.label(RichText::new(hint).font(font(11.0)).color(FAINT));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if running {
                    "下载中…".to_string()
                } else if n == 0 {
                    "下载所选".to_string()
                } else {
                    format!("下载所选 ({n})")
                };
                let can = n > 0 && !running;
                let btn = egui::Button::new(
                    RichText::new(label).font(bold(14.0)).color(Color32::WHITE),
                )
                .fill(if can { ACCENT } else { with_alpha(ACCENT, 80) })
                .stroke(Stroke::new(1.0_f32, white_a(30)))
                .rounding(Rounding::same(9.0))
                .min_size(vec2(150.0, 36.0));
                let resp = ui.add_enabled(can, btn);
                if can && resp.hovered() {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    self.start_download(ctx);
                }
                if running {
                    if let Some(j) = &self.job {
                        ui.label(
                            RichText::new(format!("{}/{}", j.done(), j.total))
                                .font(bold(12.5))
                                .color(CYAN),
                        );
                    }
                }
            });
        });
    }

    // ------------------------------ 大图预览弹层 ------------------------------

    fn ui_preview_modal(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.preview_idx else {
            self.pv_open_time = None;
            return;
        };
        if idx >= self.tasks.len() {
            self.preview_idx = None;
            self.pv_open_time = None;
            return;
        }
        let task = self.tasks[idx].clone();
        let key = dedupe_key(&task.source, &task.id);
        self.request_preview(&task);
        let src = source_by_id(&task.source);
        let selected = self.is_selected(idx);
        let screen = ctx.screen_rect();
        // 淡入：打开后 180ms 内 0→1（smoothstep）。期间主动 request_repaint，空闲时也能画完动画不卡半透明。
        let now = ctx.input(|i| i.time);
        let t0 = *self.pv_open_time.get_or_insert(now);
        let ft = (((now - t0) as f32) / 0.18).clamp(0.0, 1.0);
        let fade = ft * ft * (3.0 - 2.0 * ft);
        if ft < 1.0 {
            ctx.request_repaint();
        }

        let mut close = false;
        egui::Area::new(egui::Id::new("preview_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(0, 0, 0, (fade * 185.0) as u8),
                );
                if resp.clicked() {
                    close = true;
                }
            });

        let mut toggle_sel = false;
        let mut dl = false;
        let mut open_page = false;
        let mut play_video = false;
        let mut keep_video = false;
        let mut drop_preview = false;
        let modal_w = (screen.width() - 140.0).clamp(420.0, 940.0).min(screen.width() - 40.0);
        let img_h = (screen.height() - 360.0).clamp(180.0, 520.0).min(screen.height() - 220.0);

        egui::Window::new("preview_modal")
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .movable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, white_a(26)))
                    .rounding(Rounding::same(16.0))
                    .inner_margin(Margin::same(18.0))
                    .shadow(Shadow {
                        offset: vec2(0.0, 26.0),
                        blur: 64.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(200),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(modal_w);
                let (img_rect, _) = ui.allocate_exact_size(vec2(modal_w, img_h), Sense::hover());
                let p = ui.painter().clone();
                let clip = p.with_clip_rect(img_rect);
                let bg = mix(mix(src.c1, src.c2, 0.5), BG, 0.72);
                clip.rect_filled(img_rect, Rounding::same(12.0), bg);
                let hi_ready = self.preview_tex.contains_key(&key);
                // 优先显示原图高清预览；原图还在下载时先用卡片缩略图垫底
                if let Some(tex) = self.preview_tex.get(&key).or_else(|| self.textures.get(&key)) {
                    let uv = uv_for_cover(tex.size_vec2(), img_rect.size());
                    clip.image(
                        tex.id(),
                        img_rect,
                        uv,
                        Color32::from_white_alpha((fade.clamp(0.0, 1.0) * 255.0) as u8),
                    );
                } else {
                    let txt = if self.texture_failed.contains(&key) {
                        "预览图加载失败"
                    } else {
                        "预览图加载中…"
                    };
                    clip.text(img_rect.center(), Align2::CENTER_CENTER, txt, font(13.0), MUTED);
                }
                // 动态壁纸：封面 + 播放标记 + 说明（不假装能内嵌播放）
                if task.is_video() {
                    let c = img_rect.center();
                    p.circle_filled(c, 30.0, rgba(0, 0, 0, 150));
                    p.circle_stroke(c, 30.0, Stroke::new(1.5_f32, white_a(170)));
                    p.add(egui::Shape::convex_polygon(
                        vec![c + vec2(-9.0, -12.0), c + vec2(-9.0, 12.0), c + vec2(13.0, 0.0)],
                        Color32::WHITE,
                        Stroke::NONE,
                    ));
                }
                // 左下角清晰度标记：原图 / 加载中
                let (badge_txt, badge_col) = if task.is_video() {
                    (
                        format!(
                            "动态壁纸 · {} · 下载后可用播放器或 Wallpaper Engine 打开",
                            task.resolution.clone().unwrap_or_else(|| "分辨率未知".into())
                        ),
                        ACCENT2,
                    )
                } else if !hi_ready && self.preview_failed.contains(&key) {
                    ("原图加载失败，当前为压缩缩略图".to_string(), WARN)
                } else {
                    ("正在加载原图（和下载的是同一张）…".to_string(), ACCENT_SOFT)
                };
                let bf = bold(10.0);
                let bs = p.layout_no_wrap(badge_txt.clone(), bf.clone(), badge_col).size();
                let br = Rect::from_min_size(
                    pos2(img_rect.left() + 12.0, img_rect.bottom() - 32.0),
                    vec2(bs.x + 20.0, 22.0),
                );
                p.rect_filled(br, Rounding::same(11.0), rgba(10, 10, 12, 190));
                p.rect_stroke(br, Rounding::same(11.0), Stroke::new(1.0_f32, with_alpha(badge_col, 130)));
                p.circle_filled(pos2(br.left() + 11.0, br.center().y), 3.0, badge_col);
                p.text(
                    pos2(br.left() + 18.0, br.center().y),
                    Align2::LEFT_CENTER,
                    badge_txt,
                    bf,
                    badge_col,
                );
                p.rect_stroke(img_rect, Rounding::same(12.0), Stroke::new(1.0_f32, white_a(22)));

                // 右上角关闭圆钮
                let cl_c = pos2(img_rect.right() - 22.0, img_rect.top() + 22.0);
                let clr = Rect::from_center_size(cl_c, vec2(32.0, 32.0));
                let c_resp = ui
                    .interact(clr, ui.id().with("pv_close"), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand);
                let ch = ctx.animate_bool_with_time(c_resp.id.with("h"), c_resp.hovered(), 0.12);
                p.circle_filled(cl_c, 14.0, rgba(18, 18, 20, 215));
                p.circle_stroke(
                    cl_c,
                    14.0,
                    Stroke::new(1.0_f32, mix(white_a(90), white_a(210), ch)),
                );
                let xc = mix(TEXT_SOFT, Color32::WHITE, ch);
                p.line_segment(
                    [cl_c + vec2(-4.5, -4.5), cl_c + vec2(4.5, 4.5)],
                    Stroke::new(1.8_f32, xc),
                );
                p.line_segment(
                    [cl_c + vec2(-4.5, 4.5), cl_c + vec2(4.5, -4.5)],
                    Stroke::new(1.8_f32, xc),
                );
                if c_resp.clicked() {
                    close = true;
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        let title_raw = task
                            .title
                            .clone()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| format!("#{}", task.id));
                        ui.add(egui::Label::new(
                            RichText::new(fit_text(
                                ui.painter(),
                                &title_raw,
                                bold(17.0),
                                (modal_w - 330.0).max(180.0),
                            ))
                            .font(bold(17.0))
                            .color(TEXT),
                        ));
                        ui.label(
                            RichText::new(format!(
                                "{}  ·  下载原图 {} · {}",
                                src.name,
                                task.resolution
                                    .clone()
                                    .unwrap_or_else(|| "分辨率未知".into())
                                    .replace('x', "×"),
                                task.ext.to_uppercase()
                            ))
                            .font(font(12.0))
                            .color(MUTED),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if task.is_video() {
                            let busy = self
                                .pv_video
                                .as_ref()
                                .map(|p| {
                                    p.key == key
                                        && p.prog.lock().map(|g| g.state == 0).unwrap_or(false)
                                })
                                .unwrap_or(false);
                            let pv_btn = egui::Button::new(
                                RichText::new(if busy { "准备中…" } else { "预览播放" })
                                    .font(font(12.5))
                                    .color(TEXT_SOFT),
                            )
                            .fill(white_a(14))
                            .stroke(Stroke::new(1.0_f32, white_a(26)))
                            .rounding(Rounding::same(9.0))
                            .min_size(vec2(84.0, 36.0));
                            let r = ui.add_enabled(!busy, pv_btn);
                            if r.clicked() {
                                play_video = true;
                            }
                            if !busy {
                                r.on_hover_text(
                                    "下到预览缓存（下载文件夹/.preview-cache）后用系统播放器播放；\n3 天没用或超过 600 MB 自动清理，想留着就点「保留到下载文件夹」",
                                );
                            }
                        }
                        let dl_btn = egui::Button::new(
                            RichText::new("下载这张").font(bold(13.0)).color(Color32::WHITE),
                        )
                        .fill(ACCENT)
                        .stroke(Stroke::new(1.0_f32, white_a(30)))
                        .rounding(Rounding::same(9.0))
                        .min_size(vec2(96.0, 36.0));
                        if ui.add(dl_btn).clicked() {
                            dl = true;
                        }
                        let sel_btn = egui::Button::new(
                            RichText::new(if selected { "取消选中" } else { "选中" })
                                .font(font(12.5))
                                .color(if selected { Color32::WHITE } else { TEXT_SOFT }),
                        )
                        .fill(if selected { with_alpha(ACCENT, 110) } else { white_a(14) })
                        .stroke(Stroke::new(1.0_f32, white_a(26)))
                        .rounding(Rounding::same(9.0))
                        .min_size(vec2(78.0, 36.0));
                        if ui.add(sel_btn).clicked() {
                            toggle_sel = true;
                        }
                        if task.page_url.is_some() {
                            let pg_btn = egui::Button::new(
                                RichText::new("原网页").font(font(12.5)).color(TEXT_SOFT),
                            )
                            .fill(white_a(14))
                            .stroke(Stroke::new(1.0_f32, white_a(26)))
                            .rounding(Rounding::same(9.0))
                            .min_size(vec2(70.0, 36.0));
                            if ui.add(pg_btn).clicked() {
                                open_page = true;
                            }
                        }
                    });
                });
                ui.add_space(8.0);
                ui.label(
                            RichText::new(format!("将保存到：{}", self.resolve_out_dir().display()))
                                .font(font(11.0))
                                .color(FAINT),
                        );
                if task.is_video() {
                    if let Some((st, pct, msg)) = self.pv_video_progress(&key) {
                        ui.add_space(6.0);
                        match st {
                            0 => {
                                ui.add(
                                    egui::ProgressBar::new(pct)
                                        .desired_width(modal_w)
                                        .fill(ACCENT2)
                                        .text(format!("正在准备预览：{:.0}%", pct * 100.0)),
                                );
                            }
                            1 => {
                                ui.label(
                                    RichText::new(format!(
                                        "{msg} · 自动清理：3 天未用或超过 600 MB"
                                    ))
                                    .font(font(11.5))
                                    .color(OK),
                                );
                                ui.add_space(3.0);
                                let pv_path = self.pv_video_path(&key);
                                ui.horizontal(|ui| {
                                    if let Some(p) = &pv_path {
                                        ui.label(
                                            RichText::new(format!(
                                                "缓存文件：{}（{}）",
                                                p.display(),
                                                fs::metadata(p)
                                                    .map(|m| human_size(m.len()))
                                                    .unwrap_or_else(|_| "已不在".into())
                                            ))
                                            .font(font(10.5))
                                            .color(FAINT),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new("这个视频已不在预览缓存里")
                                                .font(font(10.5))
                                                .color(FAINT),
                                        );
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let mk = |t: &str, col: Color32| {
                                            egui::Button::new(RichText::new(t).font(font(11.0)).color(col))
                                                .fill(white_a(12))
                                                .stroke(Stroke::new(1.0_f32, white_a(24)))
                                                .rounding(Rounding::same(8.0))
                                                .min_size(vec2(58.0, 26.0))
                                        };
                                        if pv_path.is_some() {
                                            if ui.add(mk("删除临时文件", MUTED)).clicked() {
                                                drop_preview = true;
                                            }
                                            if ui
                                                .add(mk("保留到下载文件夹", ACCENT_SOFT))
                                                .on_hover_text("把预览好的这段 mp4 挪进正式下载文件夹，和直接下载的文件同名，本地库能看到")
                                                .clicked()
                                            {
                                                keep_video = true;
                                            }
                                        }
                                    });
                                });
                            }
                            _ => {
                                ui.label(
                                    RichText::new(format!("预览播放失败：{msg}"))
                                        .font(font(11.0))
                                        .color(ERR),
                                );
                            }
                        }
                    }
                }
            });

        if close {
            self.preview_idx = None;
            return;
        }
        if toggle_sel {
            self.toggle_select(idx);
        }
        if open_page {
            if let Some(u) = task.page_url.clone() {
                open_external(&u);
            }
        }
        if keep_video {
            self.keep_preview_video(&key, &task, ctx);
        }
        if drop_preview {
            self.drop_preview_cache(&key, ctx);
        }
        if play_video {
            self.play_video_preview(&task, ctx);
        }
        if dl {
            self.start_download_tasks(vec![task], ctx);
        }
    }

    /// 视频预览的当前状态：(state, 进度, 说明)
    fn pv_video_progress(&self, key: &str) -> Option<(u8, f32, String)> {
        let pv = self.pv_video.as_ref()?;
        if pv.key != key {
            return None;
        }
        let g = pv.prog.lock().ok()?;
        Some((g.state, g.pct, g.msg.clone()))
    }

    /// 当前预览视频的缓存文件路径（仅当状态为「已就绪」且文件还在时）
    fn pv_video_path(&self, key: &str) -> Option<PathBuf> {
        let pv = self.pv_video.as_ref()?;
        if pv.key != key {
            return None;
        }
        let g = pv.prog.lock().ok()?;
        g.path.clone()
    }

    /// 预览缓存被挪走/删掉后，把状态里的路径清空（再点「预览播放」会重新下载）
    fn forget_pv_path(&self, key: &str, msg: &str) {
        if let Some(pv) = &self.pv_video {
            if pv.key == key {
                if let Ok(mut g) = pv.prog.lock() {
                    g.path = None;
                    g.msg = msg.to_string();
                }
            }
        }
    }

    /// 「保留到下载文件夹」：把预览缓存里的临时 mp4 挪进正式下载目录，命名与直接下载完全一致，
    /// 这样本地库能直接看到它，之后再点下载也会被识别为「已下载」而跳过。
    fn keep_preview_video(&mut self, key: &str, task: &DownloadTask, ctx: &egui::Context) {
        let Some(src) = self.pv_video_path(key) else {
            self.toast("还没有预览文件，先点一次「预览播放」", ToastKind::Warn);
            return;
        };
        if !src.is_file() {
            self.forget_pv_path(key, "预览缓存已不存在，需要的话重新点「预览播放」");
            self.toast("预览缓存已经不在了，重新点一次「预览播放」", ToastKind::Warn);
            return;
        }
        let out_dir = self.resolve_out_dir();
        if let Err(e) = fs::create_dir_all(&out_dir) {
            self.toast(format!("无法创建下载文件夹：{e}"), ToastKind::Err);
            return;
        }
        let dest = crate::common::task_path(&out_dir, task);
        let names = |p: &Path| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        };
        if dest.exists() {
            // 已有同名文件：绝不覆盖用户已有文件，只把重复的预览缓存删掉
            let _ = fs::remove_file(&src);
            self.forget_pv_path(key, &format!("下载文件夹里已有「{}」，预览缓存已删除", names(&dest)));
            self.pv_cache = preview_cache::stat(&preview_cache::dir_for(&out_dir));
            self.toast(format!("下载文件夹里已有同名文件，未覆盖；已删掉预览缓存"), ToastKind::Ok);
            if self.show_library {
                self.reload_library(Some(ctx));
            }
            return;
        }
        // 同盘直接改名（瞬间完成、不额外占空间）；跨盘改名失败再退回复制 + 删除
        let moved = fs::rename(&src, &dest).is_ok()
            || (fs::copy(&src, &dest).is_ok() && fs::remove_file(&src).is_ok());
        if !moved {
            self.toast("保留失败：无法写入下载文件夹，检查一下路径和磁盘空间", ToastKind::Err);
            return;
        }
        self.forget_pv_path(key, &format!("已保留到下载文件夹：{}", names(&dest)));
        self.pv_cache = preview_cache::stat(&preview_cache::dir_for(&out_dir));
        self.toast(format!("已保留到下载文件夹：{}", dest.display()), ToastKind::Ok);
        if self.show_library {
            self.reload_library(Some(ctx));
        }
    }

    /// 「删除临时文件」：只删掉当前这个预览缓存文件，不碰下载文件夹里的正式文件
    fn drop_preview_cache(&mut self, key: &str, ctx: &egui::Context) {
        let Some(p) = self.pv_video_path(key) else {
            return;
        };
        match fs::remove_file(&p) {
            Ok(_) => {
                self.forget_pv_path(key, "预览临时文件已删除");
                self.pv_cache =
                    preview_cache::stat(&preview_cache::dir_for(&self.resolve_out_dir()));
                self.toast("已删除预览临时文件", ToastKind::Ok);
            }
            Err(e) => {
                // Windows 上播放器还开着文件时会拒绝删除：如实告诉用户，别假装删了
                self.toast(
                    format!("删除失败（播放器可能还占用着，先关掉播放器再删）：{e}"),
                    ToastKind::Warn,
                );
            }
        }
        ctx.request_repaint();
    }

    /// 预览播放动态壁纸：把 mp4 下到预览缓存目录，再用系统播放器打开。
    /// 说明：egui 不做视频解码，硬塞解码器会让安装包暴涨几十 MB；
    /// 这里复用了同一套 HTTP 客户端与代理设置，属于「真下载 + 系统播放器」，不是套壳网页。
    ///
    /// 缓存策略见 `crate::preview_cache`：
    /// * 缓存存在且完整 → 直接复用（第二次预览秒开，也不多占一份空间）；
    /// * 下载先写 `.part` 再改名，失败不会留下半截文件冒充完整缓存；
    /// * 下载前按过期时间/总量上限腾地方，下载完成后再按上限收一次（正在用的这个不删）。
    fn play_video_preview(&mut self, task: &DownloadTask, ctx: &egui::Context) {
        let key = dedupe_key(&task.source, &task.id);
        if let Some(pv) = &self.pv_video {
            if pv.key == key {
                if let Ok(g) = pv.prog.lock() {
                    if g.state == 0 {
                        return; // 正在下载
                    }
                    if g.state == 1 {
                        if let Some(p) = g.path.clone() {
                            if Path::new(&p).is_file() {
                                drop(g);
                                open_file_external(&p);
                                return;
                            }
                        }
                    }
                }
            }
        }
        let out_dir = self.resolve_out_dir();
        let ext = if task.ext.trim().is_empty() {
            "mp4".to_string()
        } else {
            task.ext.clone()
        };
        let dir = preview_cache::resolve_dir(&out_dir);
        let path = dir.join(preview_cache::file_name_for(&key, &ext));

        // 已经缓存过且是完整文件：直接复用，不重复下载
        if let Ok(md) = fs::metadata(&path) {
            if md.is_file() && md.len() >= 1024 {
                // 更新修改时间：淘汰时按「最久没动过」排序，刚用过的自然排在后面
                if let Ok(f) = fs::OpenOptions::new().write(true).open(&path) {
                    let _ = f.set_modified(std::time::SystemTime::now());
                }
                preview_cache::sweep(
                    &dir,
                    preview_cache::MAX_AGE,
                    preview_cache::MAX_BYTES,
                    Some(&path),
                );
                self.pv_cache = preview_cache::stat(&dir);
                open_file_external(&path);
                self.pv_video = Some(PvVideo {
                    key,
                    prog: Arc::new(Mutex::new(VideoProg {
                        state: 1,
                        pct: 1.0,
                        path: Some(path),
                        msg: format!("复用上次缓存的预览（{}），已在系统播放器打开", human_size(md.len())),
                    })),
                });
                ctx.request_repaint();
                return;
            }
        }

        // 开下之前先腾地方：过期的、超量的旧缓存删掉，别让缓存越滚越大
        preview_cache::sweep(&dir, preview_cache::MAX_AGE, preview_cache::MAX_BYTES, None);
        self.pv_cache = preview_cache::stat(&dir);

        let prog = Arc::new(Mutex::new(VideoProg {
            state: 0,
            pct: 0.0,
            path: None,
            msg: "连接中…".to_string(),
        }));
        self.pv_video = Some(PvVideo {
            key: key.clone(),
            prog: Arc::clone(&prog),
        });
        let url = task.image_url.clone();
        let referer = task.referer.clone();
        let proxy = self.effective_proxy();
        let ctx2 = ctx.clone();
        let dir2 = dir.clone();
        let path2 = path.clone();
        let fname = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| preview_cache::file_name_for(&key, &ext));
        let part = dir.join(format!("{fname}{}", preview_cache::PART_SUFFIX));
        std::thread::spawn(move || {
            let finish_err = |msg: String| {
                let _ = fs::remove_file(&part); // 失败不留半截文件
                if let Ok(mut g) = prog.lock() {
                    g.state = 2;
                    g.msg = msg;
                }
                ctx2.request_repaint();
            };
            let client = match http::build_client_with_proxy(proxy.as_deref()) {
                Ok(c) => c,
                Err(e) => return finish_err(format!("{e:#}")),
            };
            let mut resp = match http::with_browser_headers(client.get(&url), referer.as_deref())
                .send()
            {
                Ok(r) => r,
                Err(e) => return finish_err(format!("请求失败：{e}")),
            };
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                return finish_err(if code == 403 || code == 401 {
                    format!("站点拒绝下载预览（HTTP {code}）：这个来源可能需要在设置里开代理")
                } else {
                    format!("HTTP {code}")
                });
            }
            let total = resp.content_length().unwrap_or(0);
            let mut file = match fs::File::create(&part) {
                Ok(f) => f,
                Err(e) => return finish_err(format!("无法写入缓存文件：{e}")),
            };
            let mut got: u64 = 0;
            let mut last = Instant::now();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match resp.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Err(e) = file.write_all(&buf[..n]) {
                            return finish_err(format!("写文件失败：{e}"));
                        }
                        got += n as u64;
                        if last.elapsed().as_millis() >= 120 {
                            if let Ok(mut g) = prog.lock() {
                                g.pct = if total > 0 {
                                    (got as f32 / total as f32).clamp(0.0, 0.999)
                                } else {
                                    0.0
                                };
                                g.msg = format!("{} / {}", human_size(got), human_size(total));
                            }
                            last = Instant::now();
                            ctx2.request_repaint();
                        }
                    }
                    Err(e) => return finish_err(format!("下载中断：{e}")),
                }
            }
            let _ = file.flush();
            drop(file); // Windows 上改名之前必须先关掉文件句柄
            if got < 1024 {
                return finish_err("下到的内容太小，可能被站点拦截了".to_string());
            }
            // 完整下载完才改名成正式缓存文件：下次预览直接复用，也不会把半截文件当缓存
            if let Err(e) = fs::rename(&part, &path2) {
                return finish_err(format!("缓存文件改名失败：{e}"));
            }
            // 下完再收一次：总量超上限时淘汰最旧的，正在用的这一个不删
            preview_cache::sweep(
                &dir2,
                preview_cache::MAX_AGE,
                preview_cache::MAX_BYTES,
                Some(&path2),
            );
            if let Ok(mut g) = prog.lock() {
                g.state = 1;
                g.pct = 1.0;
                g.path = Some(path2.clone());
                g.msg = format!("已在系统播放器打开（{}）", human_size(got));
            }
            open_file_external(&path2);
            ctx2.request_repaint();
        });
        ctx.request_repaint();
    }

    // ------------------------------ 下载文件夹选择器 ------------------------------

    fn ui_folder_modal(&mut self, ctx: &egui::Context) {
        if !self.show_folder_modal {
            return;
        }
        let screen = ctx.screen_rect();
        let mut close = false;
        egui::Area::new(egui::Id::new("folder_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(0, 0, 0, 170),
                );
                if resp.clicked() {
                    close = true;
                }
            });

        let mut confirm = false;
        let mut goto_dir: Option<String> = None;
        let mut mk_dir: Option<String> = None;

        egui::Window::new("folder_modal")
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .movable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, white_a(26)))
                    .rounding(Rounding::same(16.0))
                    .inner_margin(Margin::same(18.0))
                    .shadow(Shadow {
                        offset: vec2(0.0, 22.0),
                        blur: 56.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(190),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(560.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("选择下载文件夹").font(bold(17.0)).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let b = egui::Button::new(RichText::new("×").font(font(12.0)).color(MUTED))
                            .frame(false);
                        if ui.add(b).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(2.0);
                ui.label(
                    RichText::new("以后所有下载的壁纸都会保存到这个文件夹；也可以直接在底部路径框里粘贴路径。")
                        .font(font(11.5))
                        .color(MUTED),
                );
                ui.add_space(10.0);

                // 当前路径编辑 + 前往 + 上一级
                ui.horizontal(|ui| {
                    let up_btn = egui::Button::new(
                        RichText::new("上一级").font(font(12.0)).color(TEXT_SOFT),
                    )
                    .fill(white_a(14))
                    .stroke(Stroke::new(1.0_f32, white_a(24)))
                    .rounding(Rounding::same(8.0))
                    .min_size(vec2(60.0, 28.0));
                    if ui.add(up_btn).clicked() {
                        let p = PathBuf::from(&self.picker_dir);
                        if let Some(parent) = p.parent() {
                            goto_dir = Some(parent.display().to_string());
                        }
                    }
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.picker_dir)
                            .font(font(12.5))
                            .desired_width(370.0)
                            .margin(Margin::symmetric(8.0, 5.0)),
                    );
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        goto_dir = Some(self.picker_dir.clone());
                    }
                    let go = egui::Button::new(RichText::new("前往").font(font(12.0)).color(TEXT_SOFT))
                        .fill(white_a(14))
                        .stroke(Stroke::new(1.0_f32, white_a(24)))
                        .rounding(Rounding::same(8.0))
                        .min_size(vec2(48.0, 28.0));
                    if ui.add(go).clicked() {
                        goto_dir = Some(self.picker_dir.clone());
                    }
                });
                ui.add_space(8.0);

                // 子文件夹列表
                let entries = list_subdirs(&self.picker_dir);
                egui::Frame::none()
                    .fill(Color32::from_rgb(36, 36, 38))
                    .stroke(Stroke::new(1.0_f32, white_a(16)))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::same(6.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical()
                            .id_salt("picker_list")
                            .max_height(236.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                match &entries {
                                    Err(e) => {
                                        ui.label(
                                            RichText::new(format!("无法读取该文件夹：{e}"))
                                                .font(font(12.0))
                                                .color(ERR),
                                        );
                                    }
                                    Ok(dirs) if dirs.is_empty() => {
                                        ui.label(
                                            RichText::new("（这里没有子文件夹）")
                                                .font(font(12.0))
                                                .color(FAINT),
                                        );
                                    }
                                    Ok(dirs) => {
                                        for (name, full) in dirs {
                                            let (rect, resp) = ui.allocate_exact_size(
                                                vec2(ui.available_width(), 30.0),
                                                Sense::click(),
                                            );
                                            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                                            let h = ui.ctx().animate_bool_with_time(
                                                resp.id.with("h"),
                                                resp.hovered(),
                                                0.1,
                                            );
                                            let p = ui.painter().clone();
                                            if h > 0.01 {
                                                p.rect_filled(
                                                    rect,
                                                    Rounding::same(7.0),
                                                    white_a((20.0 * h) as u8),
                                                );
                                            }
                                            let ic = Rect::from_center_size(
                                                pos2(rect.left() + 16.0, rect.center().y),
                                                vec2(16.0, 13.0),
                                            );
                                            p.rect_filled(ic, Rounding::same(2.5), ACCENT_SOFT);
                                            p.rect_filled(
                                                Rect::from_min_size(
                                                    ic.left_top(),
                                                    vec2(7.0, 4.0),
                                                ),
                                                Rounding::same(1.5),
                                                ACCENT_SOFT,
                                            );
                                            let nm = fit_text(
                                                &p,
                                                &name,
                                                font(12.5),
                                                rect.width() - 44.0,
                                            );
                                            p.text(
                                                pos2(rect.left() + 34.0, rect.center().y),
                                                Align2::LEFT_CENTER,
                                                nm,
                                                font(12.5),
                                                TEXT_SOFT,
                                            );
                                            if resp.clicked() {
                                                goto_dir = Some(full.clone());
                                            }
                                        }
                                    }
                                }
                            });
                    });
                ui.add_space(8.0);

                // 新建文件夹
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.picker_new_name)
                            .hint_text(RichText::new("新建文件夹名称…").font(font(12.0)).color(FAINT))
                            .font(font(12.0))
                            .desired_width(260.0)
                            .margin(Margin::symmetric(8.0, 5.0)),
                    );
                    let mk = egui::Button::new(RichText::new("新建文件夹").font(font(12.0)).color(TEXT_SOFT))
                        .fill(white_a(14))
                        .stroke(Stroke::new(1.0_f32, white_a(24)))
                        .rounding(Rounding::same(8.0))
                        .min_size(vec2(88.0, 28.0));
                    if ui.add(mk).clicked() && !self.picker_new_name.trim().is_empty() {
                        mk_dir = Some(self.picker_new_name.trim().to_string());
                    }
                });
                if let Some(err) = &self.picker_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).font(font(11.5)).color(ERR));
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok_btn = egui::Button::new(
                            RichText::new("使用此文件夹").font(bold(13.0)).color(Color32::WHITE),
                        )
                        .fill(ACCENT)
                        .stroke(Stroke::new(1.0_f32, white_a(30)))
                        .rounding(Rounding::same(9.0))
                        .min_size(vec2(118.0, 36.0));
                        if ui.add(ok_btn).clicked() {
                            confirm = true;
                        }
                        let cancel = egui::Button::new(
                            RichText::new("取消").font(font(12.5)).color(TEXT_SOFT),
                        )
                        .fill(white_a(14))
                        .stroke(Stroke::new(1.0_f32, white_a(24)))
                        .rounding(Rounding::same(9.0))
                        .min_size(vec2(70.0, 36.0));
                        if ui.add(cancel).clicked() {
                            close = true;
                        }
                    });
                });
            });

        if let Some(dir) = goto_dir {
            let p = PathBuf::from(&dir);
            if p.is_dir() {
                self.picker_dir = p.display().to_string();
                self.picker_error = None;
            } else {
                self.picker_error = Some(format!("文件夹不存在：{dir}"));
            }
        }
        if let Some(name) = mk_dir {
            let p = PathBuf::from(&self.picker_dir).join(&name);
            match fs::create_dir_all(&p) {
                Ok(_) => {
                    self.picker_new_name.clear();
                    self.picker_error = None;
                    self.toast(format!("已新建文件夹：{}", p.display()), ToastKind::Ok);
                }
                Err(e) => {
                    self.picker_error = Some(format!("新建失败：{e}"));
                }
            }
        }
        if confirm {
            let p = PathBuf::from(&self.picker_dir);
            if p.is_dir() {
                self.out_dir = p.display().to_string();
                self.persist();
                self.show_folder_modal = false;
                self.toast(format!("下载位置已更新：{}", self.out_dir), ToastKind::Ok);
            } else {
                self.picker_error = Some("当前路径不是有效文件夹，请先选择一个存在的文件夹".into());
            }
            return;
        }
        if close {
            self.show_folder_modal = false;
        }
    }

    // ------------------------------ 主区域 ------------------------------

    fn ui_main(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        // 本地库视图：管理已下载的文件（删除、清理、定位）
        if self.show_library {
            self.ui_library(ui, ctx);
            return;
        }
        // 顶部标题 + 排序 + 筛选开关
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new("发现").font(bold(21.0)).color(TEXT));
                ui.label(
                    RichText::new(format!(
                        "{}  ·  原生 Rust 桌面程序，OpenGL 直接渲染",
                        self.current_source().name
                    ))
                    .font(font(10.5))
                    .color(FAINT),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let fc = self.active_filter_count();
                let label = if fc > 0 { format!("筛选 ({fc})") } else { "筛选".to_string() };
                let active = self.show_filter_panel;
                let b = egui::Button::new(
                    RichText::new(label)
                        .font(font(12.5))
                        .color(if active { Color32::WHITE } else { TEXT_SOFT }),
                )
                .fill(if active { with_alpha(ACCENT, 70) } else { white_a(10) })
                .stroke(Stroke::new(
                    1.0_f32,
                    if active { with_alpha(ACCENT, 190) } else { white_a(24) },
                ))
                .rounding(Rounding::same(9.0))
                .min_size(vec2(76.0, 32.0));
                if ui.add(b).clicked() {
                    self.show_filter_panel = !self.show_filter_panel;
                }

                let sid = self.current_source().id;
                let sort_opts: Option<&[(&str, &str)]> = match sid {
                    "unsplash" => Some(&[("relevant", "相关度"), ("latest", "最新")]),
                    "pixabay" => Some(&[("popular", "热门"), ("latest", "最新")]),
                    "abyss" => Some(&[("highest_rated", "最高评分"), ("newest", "最新")]),
                    "interfacelift" => Some(&[("date", "最新"), ("downloads", "下载最多"), ("rating", "评分最高")]),
                    _ => None,
                };
                if let Some(opts) = sort_opts {
                    let cur = self.filter.order.clone();
                    let txt = opts
                        .iter()
                        .find(|(v, _)| *v == cur.as_str())
                        .map(|(_, t)| *t)
                        .unwrap_or("");
                    let before = self.filter.order.clone();
                    egui::ComboBox::from_id_salt("top_sort")
                        .selected_text(
                            RichText::new(format!("排序：{txt}"))
                                .font(font(12.5))
                                .color(TEXT_SOFT),
                        )
                        .width(132.0)
                        .show_ui(ui, |ui| {
                            for (v, t) in opts {
                                ui.selectable_value(&mut self.filter.order, (*v).to_string(), *t);
                            }
                        });
                    if self.filter.order != before && self.has_searched && !self.searching {
                        self.start_search(ctx);
                    }
                }
            });
        });
        ui.add_space(10.0);

        // 搜索框
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let btn_w = 96.0;
            let avail_w = ui.available_width();
            let h = 42.0;
            let (rect, _) = ui.allocate_exact_size(
                vec2((avail_w - btn_w - 10.0).max(120.0), h),
                Sense::hover(),
            );
            let focused = self.search_focused;
            let p = ui.painter().clone();
            p.rect_filled(rect, Rounding::same(10.0), CARD);
            p.rect_stroke(
                rect,
                Rounding::same(10.0),
                Stroke::new(
                    if focused { 1.5_f32 } else { 1.0_f32 },
                    if focused { with_alpha(ACCENT, 210) } else { white_a(26) },
                ),
            );
            let icon_c = pos2(rect.left() + 22.0, rect.center().y - 1.0);
            let icon_col = if focused { ACCENT_SOFT } else { MUTED };
            p.circle_stroke(icon_c, 5.5, Stroke::new(1.6_f32, icon_col));
            p.line_segment(
                [icon_c + vec2(3.8, 3.8), icon_c + vec2(7.6, 7.6)],
                Stroke::new(1.6_f32, icon_col),
            );
            let edit_rect = Rect::from_min_max(
                pos2(rect.left() + 40.0, rect.top() + 2.0),
                pos2(rect.right() - 12.0, rect.bottom() - 2.0),
            );
            let ph = self.current_source().ph;
            let resp = ui.put(
                edit_rect,
                egui::TextEdit::singleline(&mut self.query)
                    .frame(false)
                    .hint_text(RichText::new(ph).font(font(14.0)).color(FAINT))
                    .font(font(14.5))
                    .vertical_align(Align::Center),
            );
            self.search_focused = resp.has_focus();
            if self.focus_search_now {
                resp.request_focus();
                self.focus_search_now = false;
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.start_search(ctx);
            }

            let searching = self.searching;
            let btn = egui::Button::new(
                RichText::new(if searching { "搜索中…" } else { "搜索" })
                    .font(bold(13.5))
                    .color(Color32::WHITE),
            )
            .fill(if searching { with_alpha(ACCENT, 110) } else { ACCENT })
            .stroke(Stroke::new(1.0_f32, white_a(40)))
            .rounding(Rounding::same(10.0))
            .min_size(vec2(btn_w, h));
            let bresp = ui.add_enabled(!searching, btn);
            if !searching && bresp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if bresp.clicked() {
                self.start_search(ctx);
            }
        });
        ui.add_space(10.0);

        // 来源标签页
        self.ui_source_tabs(ui, ctx);
        ui.add_space(8.0);

        // Key 提示横幅
        self.ui_key_banner(ui);

        // 内容区
        if !self.has_searched && !self.searching {
            egui::ScrollArea::vertical()
                .id_salt("discover_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.ui_hero(ui, ctx);
                    ui.add_space(96.0);
                });
            return;
        }

        let sid = self.current_source().id;
        if !self.searching && self.search_error.is_none() {
            let vis = self.visible_indices();
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let meta = if self.tasks.is_empty() {
                    format!("没有找到结果 · {}", source_by_id(&self.result_source).name)
                } else if vis.len() != self.tasks.len() {
                    format!(
                        "筛出 {} 张（共 {} 张）· {}",
                        vis.len(),
                        self.tasks.len(),
                        source_by_id(&self.result_source).name
                    )
                } else {
                    format!(
                        "找到 {} 张壁纸 · {}",
                        self.tasks.len(),
                        source_by_id(&self.result_source).name
                    )
                };
                ui.label(RichText::new(meta).font(font(12.5)).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let n_sel = vis.iter().filter(|&&i| self.is_selected(i)).count();
                    if !self.tasks.is_empty() {
                        let all = !vis.is_empty() && n_sel == vis.len();
                        let b = egui::Button::new(
                            RichText::new(if all { "取消全选" } else { "全选当前结果" })
                                .font(bold(12.0))
                                .color(if all { Color32::WHITE } else { TEXT_SOFT }),
                        )
                        .fill(if all { with_alpha(ACCENT, 130) } else { white_a(12) })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if all { with_alpha(ACCENT_SOFT, 170) } else { white_a(26) },
                        ))
                        .rounding(Rounding::same(8.0))
                        .min_size(vec2(if all { 82.0 } else { 106.0 }, 28.0));
                        if ui.add(b).clicked() {
                            self.toggle_select_all();
                        }
                    }
                    if n_sel > 0 {
                        ui.label(
                            RichText::new(format!("已选 {n_sel} 张"))
                                .font(bold(12.0))
                                .color(ACCENT_SOFT),
                        );
                    }
                });
            });
            if !self.tasks.is_empty() {
                ui.add_space(4.0);
                self.ui_quick_filters(ui);
            }
            ui.add_space(4.0);
        } else if self.searching {
            ui.add_space(6.0);
        }

        egui::ScrollArea::vertical()
            .id_salt("results_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.searching {
                    self.ui_skeletons(ui);
                    return;
                }
                if let Some(err) = self.search_error.clone() {
                    self.ui_error_card(ui, &err, ctx);
                    return;
                }
                if self.tasks.is_empty() {
                    self.ui_empty_card(ui, sid);
                    return;
                }
                self.ui_featured(ui, ctx);
                ui.add_space(10.0);
                self.ui_tags_bar(ui, ctx);
                ui.add_space(6.0);
                self.ui_grid(ui, ctx);
                ui.add_space(90.0);
            });
    }

    /// 结果区常驻的「快速筛选」条：不知道筛选在哪、嫌筛选麻烦的人直接点这里
    fn ui_quick_filters(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("快速筛选").font(font(11.0)).color(FAINT));
            for (val, label) in [(1080u32, "1080P+"), (1440, "2K+"), (2160, "4K+")] {
                let active = self.filter.min_side == val;
                if filter_chip(ui, &format!("qf_q{val}"), label, active).clicked() {
                    self.filter.min_side = if active { 0 } else { val };
                }
            }
            // 细分隔线
            let (sep, _) = ui.allocate_exact_size(vec2(1.0, 16.0), Sense::hover());
            ui.painter().rect_filled(sep, 0.0, white_a(30));
            for (val, label) in [("landscape", "横屏"), ("portrait", "竖屏")] {
                let active = self.filter.aspect == val;
                if filter_chip(ui, &format!("qf_a_{val}"), label, active).clicked() {
                    if active {
                        self.filter.aspect.clear();
                    } else {
                        self.filter.aspect = val.to_string();
                    }
                }
            }
            if self.filter.min_side > 0 || !self.filter.aspect.is_empty() {
                let clr = egui::Button::new(RichText::new("清除筛选").font(font(11.5)).color(ACCENT_SOFT))
                    .frame(false);
                if ui.add(clr).clicked() {
                    self.filter.min_side = 0;
                    self.filter.aspect.clear();
                }
            }
            let vis_n = self.visible_indices().len();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("显示 {} / {} 张", vis_n, self.tasks.len()))
                        .font(font(11.0))
                        .color(if vis_n != self.tasks.len() { ACCENT_SOFT } else { MUTED }),
                );
            });
        });
    }

    // ------------------------------ 来源标签页 ------------------------------

    fn ui_source_tabs(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let mut clicked: Option<usize> = None;
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        ui.horizontal_wrapped(|ui| {
            for (i, s) in SOURCES.iter().enumerate() {
                let active = i == self.source_idx;
                let f = if active { bold(12.0) } else { font(12.0) };
                let tw = ui
                    .painter()
                    .layout_no_wrap(s.name.to_string(), f.clone(), Color32::WHITE)
                    .size()
                    .x;
                let w = tw + 42.0;
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                let h = ui
                    .ctx()
                    .animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
                let p = ui.painter().clone();
                if active {
                    p.rect_filled(rect, Rounding::same(8.0), CARD);
                    p.rect_stroke(rect, Rounding::same(8.0), Stroke::new(1.0_f32, white_a(30)));
                } else if h > 0.01 {
                    p.rect_filled(rect, Rounding::same(8.0), white_a((12.0 * h) as u8));
                }
                let b = Rect::from_center_size(
                    pos2(rect.left() + 18.0, rect.center().y),
                    vec2(18.0, 18.0),
                );
                p.rect_filled(b, Rounding::same(5.0), s.c1);
                p.text(b.center(), Align2::CENTER_CENTER, s.badge, bold(7.5), Color32::WHITE);
                let col = if active { Color32::WHITE } else { mix(MUTED, TEXT, h) };
                p.text(
                    pos2(rect.left() + 32.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    s.name,
                    f,
                    col,
                );
                if resp.clicked() && !active {
                    clicked = Some(i);
                }
            }
        });
        if let Some(i) = clicked {
            self.select_source(i, ctx);
        }
    }

    // ------------------------------ 灵感标签条 ------------------------------

    fn ui_tags_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let tags = self.current_source().tags;
        if tags.is_empty() {
            return;
        }
        let mut picked: Option<String> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
            ui.label(RichText::new("灵感标签").font(font(11.5)).color(FAINT));
            for t in tags.iter().take(10) {
                if tag_chip(ui, tag_text(t), false).clicked() {
                    picked = Some((*t).to_string());
                }
            }
        });
        if let Some(t) = picked {
            let si = self.source_idx;
            self.explore_tag(si, &t, ctx);
        }
    }

    // ------------------------------ Key 横幅 ------------------------------

    fn key_banner(&self) -> Option<(bool, String, String, String)> {
        let sid = self.current_source().id;
        let (warn, title, sub, key) = match sid {
            "unsplash" => (
                true,
                "Unsplash 需要免费的 Access Key 才能搜索",
                "到 unsplash.com/developers 创建应用，复制 Access Key",
                "unsplash",
            ),
            "pexels" => (
                true,
                "Pexels 需要免费的 API Key 才能搜索",
                "到 pexels.com/api 获取 API Key",
                "pexels",
            ),
            "pixabay" => (
                true,
                "Pixabay 需要免费的 API Key 才能搜索",
                "登录 pixabay.com 后在 API 文档页复制 key",
                "pixabay",
            ),
            "abyss" => (
                false,
                "未填写 Alpha Coders Key：只能浏览评分榜前 30（无需 Key）",
                "填写免费 API Key 后可按关键词搜索并翻页",
                "alphacoders",
            ),
            _ => return None,
        };
        if self.key_has(key) {
            if self.env_has(key) && self.keys.get(key).trim().is_empty() {
                return Some((
                    false,
                    "已检测到环境变量中的 Key，可以直接搜索。".to_string(),
                    String::new(),
                    String::new(),
                ));
            }
            return None;
        }
        Some((warn, title.to_string(), sub.to_string(), key.to_string()))
    }

    fn ui_key_banner(&mut self, ui: &mut Ui) {
        let Some((warn, title, sub, key)) = self.key_banner() else {
            return;
        };
        ui.add_space(2.0);
        let (fill, stroke_col, text_col) = if warn {
            (rgba(251, 191, 36, 18), rgba(251, 191, 36, 64), Color32::from_rgb(253, 230, 138))
        } else {
            (rgba(38, 150, 255, 16), rgba(38, 150, 255, 70), Color32::from_rgb(186, 222, 253))
        };
        egui::Frame::none()
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, stroke_col))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::symmetric(14.0, 9.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&title).font(font(12.5)).color(text_col));
                        if !sub.is_empty() {
                            ui.label(RichText::new(&sub).font(font(11.0)).color(MUTED));
                        }
                    });
                    if !key.is_empty() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let b = egui::Button::new(
                                RichText::new("去填写 Key").font(font(12.0)).color(text_col),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0_f32, with_alpha(text_col, 130)))
                            .rounding(Rounding::same(8.0));
                            if ui.add(b).clicked() {
                                self.show_key_modal = true;
                            }
                        });
                    }
                });
            });
        ui.add_space(4.0);
    }

    // ------------------------------ 发现页（Hero + 灵感探索） ------------------------------

    fn ui_hero(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let avail_w = ui.available_width();
        let h = 252.0;
        let (rect, _) = ui.allocate_exact_size(vec2(avail_w, h), Sense::hover());
        let clip = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));

        // 卡片底 + 光晕
        clip.rect_filled(rect, Rounding::same(16.0), Color32::from_rgb(19, 23, 30));
        paint_glow_circles(
            &clip,
            pos2(rect.right() - 140.0, rect.top() + 40.0),
            260.0,
            rgba(38, 150, 255, 52),
        );
        paint_glow_circles(
            &clip,
            pos2(rect.left() + 80.0, rect.bottom() - 20.0),
            200.0,
            rgba(34, 211, 238, 26),
        );

        // 右侧漂浮的装饰卡片
        let t = ui.input(|i| i.time) as f32;
        for k in 0..3usize {
            let phase = t * 0.9 + k as f32 * 1.7;
            let bob = phase.sin() * 6.0;
            let src = match k {
                0 => &SOURCES[0],
                1 => &SOURCES[1],
                _ => &SOURCES[9],
            };
            let cr = Rect::from_center_size(
                pos2(rect.right() - 310.0 + k as f32 * 104.0, rect.center().y - 6.0 + bob + (k % 2) as f32 * 18.0),
                vec2(148.0, 206.0),
            );
            let base = mix(src.c1, src.c2, 0.5);
            clip.rect_filled(cr, Rounding::same(14.0), mix(base, Color32::from_rgb(14, 16, 20), 0.62));
            clip.rect_stroke(cr, Rounding::same(14.0), Stroke::new(1.0_f32, white_a(44)));
            // 卡片内页：柔和竖向渐变 + 高光，模拟一张真实壁纸缩略图
            let inner = Rect::from_min_max(cr.min + vec2(11.0, 46.0), pos2(cr.right() - 11.0, cr.bottom() - 11.0));
            let top_c = mix(base, Color32::WHITE, 0.22);
            let bot_c = mix(base, BG, 0.34);
            let steps = 14usize;
            let iclip = clip.clone().with_clip_rect(inner.intersect(clip.clip_rect()));
            for si in 0..steps {
                let t0 = si as f32 / steps as f32;
                let t1 = (si + 1) as f32 / steps as f32;
                let c = mix(top_c, bot_c, t0);
                let y0 = inner.top() + inner.height() * t0;
                let y1 = inner.top() + inner.height() * t1 + 0.5;
                iclip.rect_filled(
                    Rect::from_min_max(pos2(inner.left(), y0), pos2(inner.right(), y1)),
                    0.0,
                    with_alpha(c, 235),
                );
            }
            // 迷你风景剪影：太阳 + 两座山，让装饰卡看起来像一张真实的壁纸
            let sun_c = pos2(inner.right() - inner.width() * 0.26, inner.top() + inner.height() * 0.24);
            iclip.circle_filled(sun_c, inner.width() * 0.12, white_a(190));
            let far = vec![
                pos2(inner.left(), inner.bottom()),
                pos2(inner.left() + inner.width() * 0.36, inner.top() + inner.height() * 0.52),
                pos2(inner.left() + inner.width() * 0.82, inner.bottom()),
            ];
            iclip.add(egui::Shape::convex_polygon(far, rgba(0, 0, 0, 36), Stroke::NONE));
            let near = vec![
                pos2(inner.left() + inner.width() * 0.18, inner.bottom()),
                pos2(inner.left() + inner.width() * 0.66, inner.top() + inner.height() * 0.62),
                pos2(inner.right(), inner.bottom()),
            ];
            iclip.add(egui::Shape::convex_polygon(near, rgba(0, 0, 0, 62), Stroke::NONE));
            iclip.rect_stroke(inner, Rounding::same(10.0), Stroke::new(1.0_f32, white_a(50)));
            let b = Rect::from_min_size(cr.min + vec2(11.0, 11.0), vec2(26.0, 26.0));
            clip.rect_filled(b, Rounding::same(8.0), src.c1);
            clip.text(b.center(), Align2::CENTER_CENTER, src.badge, bold(9.0), Color32::WHITE);
            clip.text(
                pos2(b.right() + 8.0, b.center().y),
                Align2::LEFT_CENTER,
                src.name,
                font(10.5),
                TEXT_SOFT,
            );
        }

        // 左侧文案
        let tx = rect.left() + 34.0;
        let p = ui.painter().clone();
        p.text(
            pos2(tx, rect.top() + 40.0),
            Align2::LEFT_CENTER,
            &format!(
                "EXPLORE  ·  {} 个来源 / {} 个免 Key",
                SOURCES.len(),
                SOURCES.iter().filter(|s| !s.needs_key).count()
            ),
            bold(11.0),
            ACCENT_SOFT,
        );
        p.text(pos2(tx, rect.top() + 82.0), Align2::LEFT_CENTER, "发现属于你的下一张", bold(29.0), TEXT);
        p.text(pos2(tx, rect.top() + 120.0), Align2::LEFT_CENTER, "桌面壁纸", bold(29.0), ACCENT_SOFT);
        p.text(
            pos2(tx, rect.top() + 154.0),
            Align2::LEFT_CENTER,
            "不知道搜什么？直接点下面的灵感标签，或先看看当前站点的热门榜单。",
            font(12.5),
            MUTED,
        );

        // 按钮：浏览当前站点热门
        let hot_rect = Rect::from_min_size(pos2(tx, rect.top() + 184.0), vec2(178.0, 38.0));
        let hot = ui
            .interact(hot_rect, ui.id().with("hero_hot"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let hh = ctx.animate_bool_with_time(hot.id.with("h"), hot.hovered(), 0.12);
        p.rect_filled(hot_rect, Rounding::same(9.0), mix(ACCENT, rgba(96, 186, 255, 255), hh));
        p.rect_stroke(hot_rect, Rounding::same(9.0), Stroke::new(1.0_f32, white_a(50)));
        p.text(
            hot_rect.center(),
            Align2::CENTER_CENTER,
            format!("浏览 {} 热门", self.current_source().name),
            bold(13.0),
            Color32::WHITE,
        );

        // 按钮：随机灵感
        let lucky_rect = Rect::from_min_size(pos2(tx + 190.0, rect.top() + 184.0), vec2(132.0, 38.0));
        let lucky = ui
            .interact(lucky_rect, ui.id().with("hero_lucky"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let lh = ctx.animate_bool_with_time(lucky.id.with("h"), lucky.hovered(), 0.12);
        p.rect_filled(lucky_rect, Rounding::same(9.0), mix(white_a(14), white_a(36), lh));
        p.rect_stroke(
            lucky_rect,
            Rounding::same(9.0),
            Stroke::new(1.0_f32, mix(white_a(36), white_a(110), lh)),
        );
        p.text(lucky_rect.center(), Align2::CENTER_CENTER, "随机灵感", font(13.0), TEXT_SOFT);

        let mut hot_clicked = false;
        if hot.clicked() {
            hot_clicked = true;
        }
        let mut lucky_pick: Option<(usize, String)> = None;
        if lucky.clicked() {
            let rnd = ((t * 977.0) as usize).wrapping_add(ui.id().value() as usize);
            let cur_idx = self.source_idx;
            let pool: &[&str] = if SOURCES[cur_idx].tags.is_empty() {
                SOURCES
                    .iter()
                    .find(|s| !s.tags.is_empty())
                    .map(|s| s.tags)
                    .unwrap_or(&[])
            } else {
                SOURCES[cur_idx].tags
            };
            if !pool.is_empty() {
                let si = if SOURCES[cur_idx].tags.is_empty() {
                    SOURCES.iter().position(|s| !s.tags.is_empty()).unwrap_or(0)
                } else {
                    cur_idx
                };
                lucky_pick = Some((si, pool[rnd % pool.len()].to_string()));
            }
        }

        ui.add_space(18.0);
        ui.label(RichText::new("按主题探索").font(bold(17.0)).color(TEXT));
        ui.add_space(2.0);
        ui.label(
            RichText::new("点任意标签：自动切到对应站点并立即搜索；点站点名称可切换到该来源。")
                .font(font(11.5))
                .color(MUTED),
        );
        ui.add_space(8.0);

        let mut picked: Option<(usize, String)> = None;
        let mut pick_src: Option<usize> = None;
        for (i, s) in SOURCES.iter().enumerate() {
            if s.tags.is_empty() {
                continue;
            }
            egui::Frame::none()
                .fill(CARD)
                .stroke(Stroke::new(1.0_f32, white_a(16)))
                .rounding(Rounding::same(12.0))
                .inner_margin(Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (b, r) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                        let r = r.on_hover_cursor(CursorIcon::PointingHand);
                        let pb = ui.painter().clone();
                        pb.rect_filled(b, Rounding::same(7.0), s.c1);
                        pb.text(b.center(), Align2::CENTER_CENTER, s.badge, bold(9.0), Color32::WHITE);
                        if r.clicked() {
                            pick_src = Some(i);
                        }
                        let nr = ui
                            .add(
                                egui::Label::new(RichText::new(s.name).font(bold(12.5)).color(TEXT))
                                    .sense(Sense::click()),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand);
                        if nr.clicked() {
                            pick_src = Some(i);
                        }
                        if i == self.source_idx {
                            ui.label(
                                RichText::new("当前站点")
                                    .font(font(10.5))
                                    .color(ACCENT_SOFT),
                            );
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for t in s.tags {
                            if tag_chip(ui, tag_text(t), false).clicked() {
                                picked = Some((i, (*t).to_string()));
                            }
                        }
                    });
                });
            ui.add_space(8.0);
        }

        if hot_clicked {
            self.start_search(ctx);
        } else if let Some((si, tag)) = lucky_pick {
            self.explore_tag(si, &tag, ctx);
        } else if let Some(i) = pick_src {
            self.select_source(i, ctx);
        } else if let Some((i, t)) = picked {
            self.explore_tag(i, &t, ctx);
        }
    }

    // ------------------------------ 精选大图轮播 ------------------------------

    fn ui_featured(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let vis = self.visible_indices();
        if vis.is_empty() {
            return;
        }
        let mut cand: Vec<usize> = vis
            .iter()
            .cloned()
            .filter(|&i| {
                let t = &self.tasks[i];
                self.textures.contains_key(&dedupe_key(&t.source, &t.id)) && t.resolution.is_some()
            })
            .collect();
        if cand.is_empty() {
            cand = vis.clone();
        }
        cand.truncate(5);
        if self.banner_idx >= cand.len() {
            self.banner_idx = 0;
        }
        if self.banner_last.elapsed() >= Duration::from_secs(6) {
            self.banner_idx = (self.banner_idx + 1) % cand.len();
            self.banner_last = Instant::now();
        }
        let idx = cand[self.banner_idx];

        let (task_source, task_id, task_title, task_res, task_page) = {
            let t = &self.tasks[idx];
            (
                t.source.clone(),
                t.id.clone(),
                t.title.clone(),
                t.resolution.clone(),
                t.page_url.clone(),
            )
        };
        let key = dedupe_key(&task_source, &task_id);
        let src = source_by_id(&task_source);

        let h = 222.0;
        let avail_w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(avail_w, h), Sense::hover());
        let p = ui.painter().clone();
        let clip = p.with_clip_rect(rect.intersect(p.clip_rect()));
        clip.rect_filled(rect, Rounding::same(16.0), CARD);

        let fade = ctx.animate_value_with_time(
            ui.id().with(("feat_fade", idx, self.banner_idx, key.clone())),
            1.0,
            0.55,
        );
        if let Some(tex) = self.textures.get(&key) {
            let uv = uv_for_cover(tex.size_vec2(), rect.size());
            clip.image(
                tex.id(),
                rect,
                uv,
                Color32::from_white_alpha((fade.clamp(0.0, 1.0) * 255.0) as u8),
            );
        }

        // 左侧渐变遮罩（36 段渐隐，避免明显色阶）
        let grad_w = (rect.width() * 0.62).clamp(300.0, rect.width());
        let steps = 36usize;
        for k in 0..steps {
            let t0 = k as f32 / steps as f32;
            let a = (232.0 * (1.0 - t0).powf(1.5)) as u8;
            let x0 = rect.left() + grad_w * t0;
            let x1 = rect.left() + grad_w * (k + 1) as f32 / steps as f32;
            clip.rect_filled(
                Rect::from_min_max(pos2(x0, rect.top()), pos2(x1 + 0.5, rect.bottom())),
                0.0,
                rgba(8, 10, 13, a),
            );
        }

        let tx = rect.left() + 28.0;
        let pill = Rect::from_min_size(pos2(tx, rect.top() + 22.0), vec2(78.0, 24.0));
        clip.rect_filled(pill, Rounding::same(12.0), with_alpha(ACCENT, 230));
        clip.text(pill.center(), Align2::CENTER_CENTER, "精选推荐", bold(11.0), Color32::WHITE);
        clip.text(
            pos2(pill.right() + 10.0, pill.center().y),
            Align2::LEFT_CENTER,
            format!(
                "{} · {}",
                src.name,
                task_res.clone().unwrap_or_default().replace('x', "×")
            ),
            font(11.5),
            TEXT_SOFT,
        );

        let title_raw = task_title
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("#{}", task_id));
        let max_tw = (rect.width() * 0.56).max(240.0) - 28.0;
        let title = fit_text(&p, &title_raw, bold(25.0), max_tw);
        clip.text(pos2(tx, rect.top() + 84.0), Align2::LEFT_CENTER, title, bold(25.0), Color32::WHITE);
        clip.text(
            pos2(tx, rect.top() + 116.0),
            Align2::LEFT_CENTER,
            format!(
                "来源 {}  ·  分辨率 {}",
                src.name,
                task_res
                    .clone()
                    .unwrap_or_else(|| "未知".into())
                    .replace('x', "×")
            ),
            font(12.0),
            MUTED,
        );

        // 按钮行
        let selected = self.is_selected(idx);
        let by = rect.bottom() - 62.0;
        let b1 = Rect::from_min_size(pos2(tx, by), vec2(112.0, 38.0));
        let r1 = ui
            .interact(b1, ui.id().with("feat_dl"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let h1 = ctx.animate_bool_with_time(r1.id.with("h"), r1.hovered(), 0.12);
        p.rect_filled(b1, Rounding::same(9.0), mix(ACCENT, rgba(96, 186, 255, 255), h1));
        p.rect_stroke(b1, Rounding::same(9.0), Stroke::new(1.0_f32, white_a(50)));
        p.text(b1.center(), Align2::CENTER_CENTER, "下载这张", bold(13.0), Color32::WHITE);

        let w2 = if selected { 80.0 } else { 56.0 };
        let b2 = Rect::from_min_size(pos2(tx + 122.0, by), vec2(w2, 38.0));
        let r2 = ui
            .interact(b2, ui.id().with("feat_sel"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let h2 = ctx.animate_bool_with_time(r2.id.with("h"), r2.hovered(), 0.12);
        p.rect_filled(
            b2,
            Rounding::same(9.0),
            if selected { with_alpha(ACCENT, 120) } else { mix(white_a(16), white_a(36), h2) },
        );
        p.rect_stroke(
            b2,
            Rounding::same(9.0),
            Stroke::new(1.0_f32, if selected { with_alpha(ACCENT_SOFT, 200) } else { mix(white_a(40), white_a(110), h2) }),
        );
        p.text(
            b2.center(),
            Align2::CENTER_CENTER,
            if selected { "已选中" } else { "选中" },
            font(13.0),
            Color32::WHITE,
        );

        let mut open_page = false;
        if task_page.is_some() {
            let b3 = Rect::from_min_size(pos2(tx + 122.0 + w2 + 10.0, by), vec2(88.0, 38.0));
            let r3 = ui
                .interact(b3, ui.id().with("feat_open"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let h3 = ctx.animate_bool_with_time(r3.id.with("h"), r3.hovered(), 0.12);
            p.rect_filled(b3, Rounding::same(9.0), mix(white_a(10), white_a(26), h3));
            p.rect_stroke(b3, Rounding::same(9.0), Stroke::new(1.0_f32, mix(white_a(30), white_a(90), h3)));
            p.text(b3.center(), Align2::CENTER_CENTER, "查看原页", font(12.5), TEXT_SOFT);
            if r3.clicked() {
                open_page = true;
            }
        }

        // 轮播圆点
        for k in 0..cand.len() {
            let dr = pos2(
                rect.right() - 24.0 - (cand.len() - 1 - k) as f32 * 16.0,
                rect.bottom() - 22.0,
            );
            let active = k == self.banner_idx;
            p.circle_filled(dr, if active { 4.5 } else { 3.0 }, if active { Color32::WHITE } else { white_a(110) });
            let hit = Rect::from_center_size(dr, vec2(18.0, 18.0));
            if ui
                .interact(hit, ui.id().with(("fdot", k)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                self.banner_idx = k;
                self.banner_last = Instant::now();
            }
        }
        p.rect_stroke(rect, Rounding::same(16.0), Stroke::new(1.0_f32, white_a(24)));

        if r1.clicked() {
            let t = self.tasks[idx].clone();
            self.start_download_tasks(vec![t], ctx);
        } else if r2.clicked() {
            self.toggle_select(idx);
        } else if open_page {
            if let Some(u) = task_page {
                open_external(&u);
            }
        }
    }

    // ------------------------------ 骨架屏 ------------------------------

    fn ui_skeletons(&mut self, ui: &mut Ui) {
        let t = ui.input(|i| i.time) as f32;
        let avail_w = ui.available_width();
        let gap = 14.0;
        let cols = ((avail_w + gap) / (250.0 + gap)).floor().max(1.0) as usize;
        let cw = (avail_w - gap * (cols as f32 - 1.0)) / cols as f32;
        let thumb_h = cw * 0.60;
        let ch = thumb_h + 44.0;
        for row in 0..3 {
            let (row_rect, _) = ui.allocate_exact_size(vec2(avail_w, ch + gap), Sense::hover());
            let p = ui.painter().clone();
            for c in 0..cols {
                let idx = row * cols + c;
                let r = Rect::from_min_size(
                    pos2(row_rect.left() + c as f32 * (cw + gap), row_rect.top()),
                    vec2(cw, ch),
                );
                p.rect_filled(r, Rounding::same(12.0), CARD);
                let th = Rect::from_min_size(r.min, vec2(cw, thumb_h));
                p.rect_filled(th, Rounding::same(12.0), white_a(10));
                let phase = (t * 0.55 + idx as f32 * 0.08) % 1.0;
                let bw = cw * 0.32;
                let bx = th.left() - bw + (cw + bw) * phase;
                let x0 = bx.max(th.left());
                let x1 = (bx + bw).min(th.right());
                if x1 - x0 > 1.0 {
                    p.rect_filled(
                        Rect::from_min_max(pos2(x0, th.top()), pos2(x1, th.bottom())),
                        0.0,
                        white_a(14),
                    );
                }
                p.rect_filled(
                    Rect::from_min_size(pos2(r.left() + 12.0, th.bottom() + 15.0), vec2(cw * 0.55, 11.0)),
                    Rounding::same(5.0),
                    white_a(14),
                );
            }
        }
    }

    fn ui_error_card(&mut self, ui: &mut Ui, msg: &str, ctx: &egui::Context) {
        let avail_w = ui.available_width();
        // 只按错误正文分类，不看后面「提示：…」那段说明文字：
        // 旧版把整段都拿去匹配，提示里写了「设置与 API Key」，结果网络超时被误判成
        // 「需要填写 API Key」，让用户去填一个根本不需要的 Key。
        let low = msg
            .split("\n提示：")
            .next()
            .unwrap_or(msg)
            .to_lowercase();
        let cloudflare = low.contains("cloudflare") || low.contains("被拦截");
        let network = low.contains("timeout") || low.contains("超时") || low.contains("connect") || low.contains("请求失败") || low.contains("dns") || low.contains("error sending request");
        let (headline, suggestion): (&str, String) = if cloudflare {
            (
                "这个站点在当前网络下拒绝访问",
                "对方站点启用了 Cloudflare 防护，拦截了程序请求——这不是程序坏了。直接换一个来源最快：\nWallpaper Abyss、Pexels、Pixabay 一般国内可直连；或者开启代理后再回来点「重试」。".to_string(),
            )
        } else if low.contains("api key") || low.contains("401") || low.contains("unauthorized") || low.contains("未填写") {
            (
                "这个站点需要先填写免费的 API Key",
                "点左下角「设置与 API Key」，把 Key 粘贴进对应输入框并保存，然后再点「重试」。\nKey 只保存在你自己的电脑上（~/.wallpaper-dl.json），不会上传。".to_string(),
            )
        } else if network {
            (
                "连接这个站点超时了",
                "这类站点在国内直连经常不通。可以：① 到左下角「设置与 API Key」点「自动检测」（电脑上开着 Clash / v2rayN 就能一键配好），再点「重试」；② 换用左侧标着「国内一般直连」的来源；③ 点左侧的「检测连接」看看哪些站点当前能连。".to_string(),
            )
        } else {
            (
                "搜索没有成功",
                "可以先点「重试」，或者换一个更短的关键词、换一个来源试试。".to_string(),
            )
        };

        let mut retry = false;
        let mut go_discover = false;
        let mut open_keys = false;
        let mut pick_direct: Option<usize> = None;

        egui::Frame::none()
            .fill(rgba(255, 69, 58, 12))
            .stroke(Stroke::new(1.0_f32, rgba(255, 69, 58, 70)))
            .rounding(Rounding::same(16.0))
            .inner_margin(Margin::same(26.0))
            .show(ui, |ui| {
                ui.set_width((avail_w - 52.0).max(200.0));
                // 标题区
                ui.horizontal(|ui| {
                    let (icon, _) = ui.allocate_exact_size(vec2(38.0, 38.0), Sense::hover());
                    ui.painter().circle_filled(icon.center(), 18.0, rgba(255, 69, 58, 46));
                    ui.painter().circle_stroke(icon.center(), 18.0, Stroke::new(1.0_f32, rgba(255, 69, 58, 140)));
                    let p = ui.painter();
                    p.line_segment([icon.center() + vec2(0.0, -7.0), icon.center() + vec2(0.0, 2.0)], Stroke::new(2.2_f32, ERR));
                    p.circle_filled(icon.center() + vec2(0.0, 6.5), 1.5, ERR);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(headline).font(bold(16.5)).color(TEXT));
                        ui.label(
                            RichText::new("别担心，按下面任意一步做就行：")
                                .font(font(11.5))
                                .color(MUTED),
                        );
                    });
                });
                ui.add_space(12.0);
                // 建议
                egui::Frame::none()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, white_a(16)))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::symmetric(14.0, 11.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(&suggestion).font(font(12.5)).color(TEXT_SOFT))
                                .wrap(),
                        );
                    });
                ui.add_space(10.0);
                // 技术细节（折叠在小字里，方便排查）
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("技术详情：{msg}"))
                            .font(font(10.5))
                            .color(FAINT),
                    )
                    .wrap(),
                );
                ui.add_space(12.0);
                // 行动按钮
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    let b_retry = egui::Button::new(
                        RichText::new("重试").font(bold(12.5)).color(Color32::WHITE),
                    )
                    .fill(ACCENT)
                    .stroke(Stroke::new(1.0_f32, white_a(36)))
                    .rounding(Rounding::same(9.0))
                    .min_size(vec2(76.0, 34.0));
                    if ui.add(b_retry).clicked() {
                        retry = true;
                    }
                    if cloudflare || network {
                        let b_proxy = egui::Button::new(
                            RichText::new("去设置代理").font(font(12.0)).color(TEXT_SOFT),
                        )
                        .fill(white_a(14))
                        .stroke(Stroke::new(1.0_f32, white_a(26)))
                        .rounding(Rounding::same(9.0))
                        .min_size(vec2(104.0, 34.0));
                        if ui.add(b_proxy).clicked() {
                            open_keys = true;
                        }
                        let b_dir = egui::Button::new(
                            RichText::new("换个国内直连的来源").font(font(12.0)).color(TEXT_SOFT),
                        )
                        .fill(white_a(14))
                        .stroke(Stroke::new(1.0_f32, white_a(26)))
                        .rounding(Rounding::same(9.0))
                        .min_size(vec2(148.0, 34.0));
                        if ui.add(b_dir).clicked() {
                            // 优先切到 Wallpaper Abyss（国内一般可直连且免 Key 可浏览热门榜）
                            pick_direct = SOURCES.iter().position(|s| s.id == "abyss");
                        }
                    }
                    if low.contains("api key") || low.contains("401") || low.contains("unauthorized") || low.contains("未填写") {
                        let b_key = egui::Button::new(
                            RichText::new("去填写 API Key").font(font(12.0)).color(TEXT_SOFT),
                        )
                        .fill(white_a(14))
                        .stroke(Stroke::new(1.0_f32, white_a(26)))
                        .rounding(Rounding::same(9.0))
                        .min_size(vec2(120.0, 34.0));
                        if ui.add(b_key).clicked() {
                            open_keys = true;
                        }
                    }
                    let b_home = egui::Button::new(
                        RichText::new("去发现页找灵感").font(font(12.0)).color(TEXT_SOFT),
                    )
                    .fill(white_a(14))
                    .stroke(Stroke::new(1.0_f32, white_a(26)))
                    .rounding(Rounding::same(9.0))
                    .min_size(vec2(120.0, 34.0));
                    if ui.add(b_home).clicked() {
                        go_discover = true;
                    }
                });
            });

        if retry {
            self.start_search(ctx);
        }
        if let Some(i) = pick_direct {
            self.select_source(i, ctx);
            // 直接浏览该站热门
            self.query.clear();
            self.start_search(ctx);
        }
        if open_keys {
            self.show_key_modal = true;
        }
        if go_discover {
            self.go_discover();
        }
    }

    fn ui_empty_card(&mut self, ui: &mut Ui, _sid: &str) {
        let avail_w = ui.available_width();
        egui::Frame::none()
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, white_a(18)))
            .rounding(Rounding::same(14.0))
            .inner_margin(Margin::same(34.0))
            .show(ui, |ui| {
                ui.set_width((avail_w - 68.0).max(200.0));
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("没有找到匹配的壁纸").font(bold(16.0)).color(TEXT));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("试试更短的关键词、放宽筛选条件，或换一个站点。")
                            .font(font(12.5))
                            .color(MUTED),
                    );
                });
            });
    }

    // ------------------------------ 壁纸卡片网格 ------------------------------

    fn ui_grid(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let vis = self.visible_indices();
        if vis.is_empty() {
            self.ui_empty_card(ui, self.current_source().id);
            return;
        }
        let avail_w = ui.available_width();
        let gap = 14.0;
        let cols = ((avail_w + gap) / (250.0 + gap)).floor().max(1.0) as usize;
        let cw = (avail_w - gap * (cols as f32 - 1.0)) / cols as f32;
        let thumb_h = cw * 0.60;
        let ch = thumb_h + 44.0;
        let n = vis.len();
        let mut clicked: Option<(usize, bool, bool)> = None; // (idx, shift, ctrl)
        let mut open_url: Option<String> = None;
        let mut quick_dl: Option<usize> = None;
        let mut open_preview: Option<usize> = None;
        let mut animating = false;
        let mut hits: Vec<(usize, Rect)> = Vec::new();

        // 整块网格先占一个「背景拖拽层」：在卡片之前创建，卡片后创建会自动获得点击优先级，
        // 于是空白处按下鼠标 = 拉框多选，落在卡片上 = 卡片自己的点击。
        let rows = (n + cols - 1) / cols;
        let total_h = rows as f32 * (ch + gap);
        let (grid_rect, bg_resp) = ui.allocate_exact_size(vec2(avail_w, total_h), Sense::drag());
        if bg_resp.drag_started() {
            if let Some(p) = bg_resp.interact_pointer_pos() {
                self.marquee = Some((p, p));
            }
        }
        if self.marquee.is_some() {
            if let Some(p) = bg_resp.interact_pointer_pos() {
                if let Some((a, _)) = self.marquee {
                    self.marquee = Some((a, p));
                }
            }
        }

        for r in 0..rows {
            let row_count = cols.min(n - r * cols);
            for c in 0..row_count {
                let idx = vis[r * cols + c];
                let base = Rect::from_min_size(
                    pos2(
                        grid_rect.left() + c as f32 * (cw + gap),
                        grid_rect.top() + r as f32 * (ch + gap),
                    ),
                    vec2(cw, ch),
                );
                let id = ui.id().with(("card", idx));
                let resp = ui
                    .interact(base, id, Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand);
                let hover = ctx.animate_bool_with_time(id.with("h"), ui.rect_contains_pointer(base), 0.15);
                let selected = self.is_selected(idx);
                let sel_t = ctx.animate_bool_with_time(id.with("s"), selected, 0.14);
                let rect = base.translate(vec2(0.0, -4.0 * hover));

                let (task_source, task_id, task_title, task_res, task_page, task_thumb) = {
                    let t = &self.tasks[idx];
                    (
                        t.source.clone(),
                        t.id.clone(),
                        t.title.clone(),
                        t.resolution.clone(),
                        t.page_url.clone(),
                        t.thumb_url.clone(),
                    )
                };
                let key = dedupe_key(&task_source, &task_id);
                let src = source_by_id(&task_source);
                let is_video = self.tasks[idx].is_video();
                let painter = ui.painter().clone();

                let card_fill = mix(CARD, mix(CARD, ACCENT, 0.16), sel_t);

                // 悬停投影（多层柔化）
                if hover > 0.01 {
                    for k in 0..3 {
                        let e = 2.0 + k as f32 * 3.0;
                        painter.rect_filled(
                            rect.translate(vec2(0.0, 2.0 + k as f32)).expand(e),
                            Rounding::same(12.0 + e),
                            Color32::from_black_alpha((24.0 * hover * (1.0 - k as f32 * 0.28)) as u8),
                        );
                    }
                }
                painter.rect_filled(rect, Rounding::same(12.0), card_fill);

                let thumb = Rect::from_min_size(rect.min, vec2(cw, thumb_h));
                let clip = painter.with_clip_rect(thumb.intersect(painter.clip_rect()));
                if let Some(tex) = self.textures.get(&key) {
                    let mut alpha = 1.0f32;
                    if let Some(born) = self.thumb_born.get(&key) {
                        let e = born.elapsed().as_secs_f32() / 0.32;
                        if e < 1.0 {
                            alpha = 1.0 - (1.0 - e).powi(3);
                            animating = true;
                        }
                    }
                    let base_uv = uv_for_cover(tex.size_vec2(), thumb.size());
                    let zoom = 1.0 + 0.06 * hover;
                    let half = base_uv.size() * 0.5 / zoom;
                    let uv = Rect::from_center_size(base_uv.center(), half * 2.0);
                    clip.image(
                        tex.id(),
                        thumb,
                        uv,
                        Color32::from_white_alpha((alpha.clamp(0.0, 1.0) * 255.0) as u8),
                    );
                } else {
                    let bgc = mix(src.c1, src.c2, 0.5);
                    clip.rect_filled(thumb, 0.0, mix(bgc, BG, 0.66));
                    clip.text(
                        thumb.center(),
                        Align2::CENTER_CENTER,
                        src.badge,
                        bold(28.0),
                        white_a(150),
                    );
                    if !self.texture_failed.contains(&key) && task_thumb.is_some() {
                        let t = ui.input(|i| i.time) as f32;
                        let phase = (t * 0.55 + idx as f32 * 0.09) % 1.0;
                        let bw = cw * 0.3;
                        let bx = thumb.left() - bw + (cw + bw) * phase;
                        let x0 = bx.max(thumb.left());
                        let x1 = (bx + bw).min(thumb.right());
                        if x1 - x0 > 1.0 {
                            clip.rect_filled(
                                Rect::from_min_max(pos2(x0, thumb.top()), pos2(x1, thumb.bottom())),
                                0.0,
                                white_a(22),
                            );
                            animating = true;
                        }
                    }
                }
                // 圆角遮罩：用卡片底色粗描边压出圆角
                painter.rect_stroke(thumb, Rounding::same(12.0), Stroke::new(11.0_f32, card_fill));

                // 底部渐变（保证徽标与按钮清晰）
                let grad_h = 52.0;
                let g_steps = 10usize;
                for k in 0..g_steps {
                    let t0 = k as f32 / g_steps as f32;
                    let a = ((36.0 + 110.0 * hover) * t0) as u8;
                    let y0 = thumb.bottom() - grad_h * (1.0 - t0);
                    let y1 = thumb.bottom() - grad_h * (1.0 - (k + 1) as f32 / g_steps as f32);
                    clip.rect_filled(
                        Rect::from_min_max(pos2(thumb.left(), y0), pos2(thumb.right(), y1 + 0.5)),
                        0.0,
                        rgba(8, 8, 10, a),
                    );
                }

                // 左上角来源徽标
                let pf = bold(9.5);
                let bgs = painter
                    .layout_no_wrap(src.badge.to_string(), pf.clone(), Color32::WHITE)
                    .size();
                let b_rect = Rect::from_min_size(
                    pos2(thumb.left() + 9.0, thumb.top() + 9.0),
                    vec2(bgs.x + 14.0, 19.0),
                );
                painter.rect_filled(b_rect, Rounding::same(6.0), rgba(10, 10, 12, 185));
                painter.rect_stroke(b_rect, Rounding::same(6.0), Stroke::new(1.0_f32, white_a(40)));
                painter.text(b_rect.center(), Align2::CENTER_CENTER, src.badge, pf, Color32::WHITE);

                // 左下角「动态壁纸」标记 + 播放三角
                if is_video {
                    let vc = pos2(thumb.left() + 21.0, thumb.top() + 24.0);
                    painter.circle_filled(vc, 11.0, rgba(10, 10, 12, 185));
                    painter.circle_stroke(vc, 11.0, Stroke::new(1.0_f32, white_a(70)));
                    let tri = vec![
                        vc + vec2(-3.0, -4.2),
                        vc + vec2(-3.0, 4.2),
                        vc + vec2(4.2, 0.0),
                    ];
                    painter.add(egui::Shape::convex_polygon(tri, Color32::WHITE, Stroke::NONE));
                    let lf = bold(9.0);
                    let ls = painter.layout_no_wrap("动态".to_string(), lf.clone(), Color32::WHITE).size();
                    let lr = Rect::from_min_size(
                        pos2(thumb.left() + 36.0, thumb.top() + 15.0),
                        vec2(ls.x + 12.0, 18.0),
                    );
                    painter.rect_filled(lr, Rounding::same(6.0), rgba(124, 58, 237, 215));
                    painter.text(lr.center(), Align2::CENTER_CENTER, "动态", lf, Color32::WHITE);
                }

                // 右下角分辨率
                if let Some(res) = task_res.as_deref() {
                    let res_txt = res.replace('x', "×");
                    let rf = font(10.0);
                    let rs = painter
                        .layout_no_wrap(res_txt.clone(), rf.clone(), TEXT_SOFT)
                        .size();
                    let r_rect = Rect::from_min_size(
                        pos2(thumb.right() - 9.0 - (rs.x + 12.0), thumb.bottom() - 28.0),
                        vec2(rs.x + 12.0, 19.0),
                    );
                    painter.rect_filled(r_rect, Rounding::same(6.0), rgba(10, 10, 12, 165));
                    painter.rect_stroke(r_rect, Rounding::same(6.0), Stroke::new(1.0_f32, white_a(30)));
                    painter.text(r_rect.center(), Align2::CENTER_CENTER, res_txt, rf, TEXT_SOFT);
                }

                // 右上角「选择圆圈」：放大 + 深色底托，无论壁纸明暗都一眼能看见
                let chk_c = pos2(thumb.right() - 24.0, thumb.top() + 24.0);
                let chk_rect = Rect::from_center_size(chk_c, vec2(42.0, 42.0));
                let chk_resp = ui
                    .interact(chk_rect, id.with("chk"), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(if selected { "点击取消选择这张" } else { "点击选中这张" });
                let chkh = ctx.animate_bool_with_time(id.with("chkh"), chk_resp.hovered(), 0.12);
                // 深色半透明底托（选中时淡出）
                painter.circle_filled(chk_c, 15.5 + chkh * 1.5, rgba(0, 0, 0, (95.0 * (1.0 - sel_t)) as u8));
                let chk_fill = mix(mix(rgba(12, 12, 14, 170), rgba(34, 34, 38, 215), chkh), ACCENT, sel_t);
                painter.circle_filled(chk_c, 13.0, chk_fill);
                painter.circle_stroke(
                    chk_c,
                    13.0,
                    Stroke::new(
                        2.0_f32,
                        mix(mix(white_a(215), Color32::WHITE, chkh), Color32::WHITE, sel_t),
                    ),
                );
                if sel_t > 0.01 {
                    let ck = mix(rgba(255, 255, 255, 0), Color32::WHITE, sel_t);
                    painter.line_segment(
                        [chk_c + vec2(-5.4, 0.2), chk_c + vec2(-1.6, 4.0)],
                        Stroke::new(2.5_f32, ck),
                    );
                    painter.line_segment(
                        [chk_c + vec2(-1.6, 4.0), chk_c + vec2(5.4, -3.8)],
                        Stroke::new(2.5_f32, ck),
                    );
                }

                // 悬停时：中间「预览」胶囊按钮
                let mut preview_clicked = false;
                if hover > 0.01 {
                    let pv_rect = Rect::from_center_size(
                        pos2(thumb.center().x, thumb.center().y - 4.0),
                        vec2(72.0, 30.0),
                    );
                    let pv_resp = ui
                        .interact(pv_rect, id.with("pv"), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("查看大图预览");
                    let pvh = ctx.animate_bool_with_time(id.with("pvh"), pv_resp.hovered(), 0.12);
                    let a = (hover * 255.0) as u8;
                    painter.rect_filled(
                        pv_rect,
                        Rounding::same(15.0),
                        with_alpha(
                            mix(rgba(16, 16, 18, 225), rgba(40, 44, 52, 245), pvh),
                            a,
                        ),
                    );
                    painter.rect_stroke(
                        pv_rect,
                        Rounding::same(15.0),
                        Stroke::new(1.0_f32, with_alpha(mix(white_a(90), white_a(200), pvh), a)),
                    );
                    painter.text(
                        pv_rect.center(),
                        Align2::CENTER_CENTER,
                        "预览",
                        font(12.0),
                        Color32::from_white_alpha(a),
                    );
                    if pv_resp.clicked() {
                        preview_clicked = true;
                    }
                }

                // 悬停时：左下角「单张下载」圆钮
                let mut dl_clicked = false;
                if hover > 0.01 {
                    let dl_c = pos2(thumb.left() + 21.0, thumb.bottom() - 21.0);
                    let dl_rect = Rect::from_center_size(dl_c, vec2(30.0, 30.0));
                    let dresp = ui
                        .interact(dl_rect, id.with("dl"), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("立即下载这张");
                    let dh = ctx.animate_bool_with_time(id.with("dh"), dresp.hovered(), 0.12);
                    let a = (hover * 255.0) as u8;
                    painter.circle_filled(
                        dl_c,
                        15.0,
                        with_alpha(mix(rgba(16, 16, 18, 225), ACCENT, dh), a),
                    );
                    painter.circle_stroke(dl_c, 15.0, Stroke::new(1.0_f32, with_alpha(white_a(120), a)));
                    let ic = Color32::from_white_alpha(a);
                    painter.line_segment([dl_c + vec2(0.0, -5.0), dl_c + vec2(0.0, 1.5)], Stroke::new(1.9_f32, ic));
                    painter.line_segment([dl_c + vec2(-3.6, -1.6), dl_c + vec2(0.0, 2.0)], Stroke::new(1.9_f32, ic));
                    painter.line_segment([dl_c + vec2(3.6, -1.6), dl_c + vec2(0.0, 2.0)], Stroke::new(1.9_f32, ic));
                    painter.line_segment([dl_c + vec2(-5.5, 4.6), dl_c + vec2(5.5, 4.6)], Stroke::new(1.9_f32, ic));
                    if dresp.clicked() {
                        dl_clicked = true;
                    }
                }

                // 底部信息条
                let info = Rect::from_min_max(pos2(rect.left(), thumb.bottom()), rect.max);
                let title_raw = task_title
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("#{}", task_id));
                let max_text_w = (cw - 12.0 - 34.0).max(20.0);
                let title = fit_text(&painter, &title_raw, font(12.5), max_text_w);
                painter.text(
                    pos2(info.left() + 12.0, info.center().y),
                    Align2::LEFT_CENTER,
                    title,
                    font(12.5),
                    mix(TEXT_SOFT, Color32::WHITE, hover.max(sel_t)),
                );

                // 外链按钮
                let mut link_clicked = false;
                if let Some(page) = task_page.clone() {
                    let link_rect = Rect::from_center_size(
                        pos2(info.right() - 20.0, info.center().y),
                        vec2(26.0, 26.0),
                    );
                    let lresp = ui
                        .interact(link_rect, id.with("link"), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("打开原网页");
                    let lh = ctx.animate_bool_with_time(id.with("lh"), lresp.hovered(), 0.12);
                    if lh > 0.01 {
                        painter.rect_filled(link_rect, Rounding::same(7.0), white_a((22.0 * lh) as u8));
                    }
                    let icol = mix(MUTED, Color32::WHITE, lh);
                    let c0 = link_rect.center();
                    painter.line_segment([c0 + vec2(-4.2, 4.2), c0 + vec2(4.2, -4.2)], Stroke::new(1.7_f32, icol));
                    painter.line_segment([c0 + vec2(-0.5, -4.2), c0 + vec2(4.2, -4.2)], Stroke::new(1.7_f32, icol));
                    painter.line_segment([c0 + vec2(4.2, -4.2), c0 + vec2(4.2, 0.5)], Stroke::new(1.7_f32, icol));
                    if lresp.clicked() {
                        link_clicked = true;
                        open_url = Some(page);
                    }
                }

                // 边框
                if sel_t > 0.01 {
                    painter.rect_stroke(
                        rect,
                        Rounding::same(12.0),
                        Stroke::new(2.0_f32, mix(ACCENT, ACCENT_SOFT, sel_t * 0.35)),
                    );
                } else if hover > 0.01 {
                    painter.rect_stroke(
                        rect,
                        Rounding::same(12.0),
                        Stroke::new(1.0_f32, mix(white_a(18), white_a(96), hover)),
                    );
                } else {
                    painter.rect_stroke(rect, Rounding::same(12.0), Stroke::new(1.0_f32, white_a(16)));
                }

                // 点击优先级：预览 > 单张下载 > 勾选圈 > 外链 > 卡片本体 > 双击
                hits.push((idx, base));
                let (shift, ctrl) = ui.input(|i| {
                    (
                        i.modifiers.shift,
                        i.modifiers.command || i.modifiers.ctrl,
                    )
                });
                if preview_clicked {
                    open_preview = Some(idx);
                } else if dl_clicked {
                    quick_dl = Some(idx);
                } else if chk_resp.clicked() {
                    // 勾选圈按「复选框」的直觉：点一下加入，再点一下移出，永远不影响已经选好的其他图
                    clicked = Some((idx, shift, true));
                } else if resp.clicked() && !link_clicked {
                    // 点卡片本体：普通单选（和文件管理器一致：不按修饰键就只保留这一张）
                    clicked = Some((idx, shift, ctrl));
                } else if resp.double_clicked() {
                    open_preview = Some(idx);
                }
            }
        }

        // 框选：按住鼠标左键拖出的矩形，与卡片相交就加入选择篮
        if let Some((a, b)) = self.marquee {
            let band = Rect::from_two_pos(a, b);
            if bg_resp.dragged() {
                let p = ui.painter();
                p.rect_filled(band, Rounding::same(4.0), with_alpha(ACCENT, 38));
                p.rect_stroke(band, Rounding::same(4.0), Stroke::new(1.0_f32, with_alpha(ACCENT_SOFT, 190)));
                animating = true;
            }
            if bg_resp.drag_stopped() {
                self.marquee = None;
                if band.width() > 6.0 || band.height() > 6.0 {
                    self.marquee_select(band, &hits);
                }
            }
        } else if bg_resp.drag_stopped() {
            self.marquee = None;
        }

        if animating {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        if let Some(u) = open_url {
            open_external(&u);
        }
        if let Some(idx) = open_preview {
            self.preview_idx = Some(idx);
        } else if let Some(idx) = quick_dl {
            let t = self.tasks[idx].clone();
            self.start_download_tasks(vec![t], ctx);
        } else if let Some((idx, shift, ctrl)) = clicked {
            self.click_select(idx, shift, ctrl);
        }
    }

// ------------------------------ 本地库（已下载文件管理） ------------------------------

    fn ui_library(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if !self.lib_auto_scanned {
            self.lib_auto_scanned = true;
            self.lib_loading = false;
            self.reload_library(Some(ctx));
        }
        let dir = self.resolve_out_dir();
        let entries = self.lib_sorted();
        let total_size: u64 = self.lib.iter().map(|e| e.size).sum();
        let videos = self.lib.iter().filter(|e| e.is_video).count();

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new("本地库").font(bold(21.0)).color(TEXT));
                ui.label(
                    RichText::new(format!(
                        "{} 个文件 · {} · 其中动态壁纸 {} 个",
                        self.lib.len(),
                        downloader::fmt_bytes(total_size),
                        videos
                    ))
                    .font(font(10.5))
                    .color(FAINT),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let del_n = self.lib_selected.len();
                if del_n > 0 {
                    let b = egui::Button::new(
                        RichText::new(format!("删除所选 ({del_n})")).font(bold(12.0)).color(Color32::WHITE),
                    )
                    .fill(ERR)
                    .stroke(Stroke::new(1.0_f32, white_a(40)))
                    .rounding(Rounding::same(9.0))
                    .min_size(vec2(112.0, 32.0));
                    if ui.add(b).clicked() {
                        let mut v: Vec<PathBuf> = self.lib_selected.iter().cloned().collect();
                        v.sort();
                        self.confirm_delete = Some(v);
                    }
                }
                let b = egui::Button::new(RichText::new("刷新").font(font(12.0)).color(TEXT_SOFT))
                    .fill(white_a(10))
                    .stroke(Stroke::new(1.0_f32, white_a(24)))
                    .rounding(Rounding::same(9.0))
                    .min_size(vec2(60.0, 32.0));
                if ui.add(b).clicked() {
                    self.lib_loading = false;
                    self.lib_auto_scanned = false;
                }
                let b = egui::Button::new(
                    RichText::new("清理 .part 残留").font(font(12.0)).color(TEXT_SOFT),
                )
                .fill(white_a(10))
                .stroke(Stroke::new(1.0_f32, white_a(24)))
                .rounding(Rounding::same(9.0))
                .min_size(vec2(112.0, 32.0));
                if ui.add(b).clicked() {
                    self.clean_parts();
                }
                let b = egui::Button::new(RichText::new("打开文件夹").font(font(12.0)).color(TEXT_SOFT))
                    .fill(white_a(10))
                    .stroke(Stroke::new(1.0_f32, white_a(24)))
                    .rounding(Rounding::same(9.0))
                    .min_size(vec2(92.0, 32.0));
                if ui.add(b).clicked() {
                    let _ = fs::create_dir_all(&dir);
                    open_folder(&dir.display().to_string());
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("排序").font(font(11.0)).color(FAINT));
            let mut cur = format!("{:?}", self.lib_sort);
            let opts = [("Newest", "最新"), ("Largest", "最大"), ("Name", "名称")];
            if seg_row(ui, "lib_sort", &mut cur, &opts) {
                self.lib_sort = match cur.as_str() {
                    "Largest" => LibSort::Largest,
                    "Name" => LibSort::Name,
                    _ => LibSort::Newest,
                };
            }
            ui.add_space(8.0);
            let all_label = if self.lib_selected.len() == self.lib.len() && !self.lib.is_empty() {
                "取消全选".to_string()
            } else {
                format!("全选 {}", entries.len())
            };
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(all_label).font(font(11.5)).color(ACCENT_SOFT),
                    )
                    .frame(false),
                )
                .clicked()
            {
                if self.lib_selected.len() == self.lib.len() {
                    self.lib_selected.clear();
                } else {
                    self.lib_selected = self.lib.iter().map(|e| e.path.clone()).collect();
                }
            }
            ui.label(
                RichText::new(dir.display().to_string())
                    .font(font(10.5))
                    .color(FAINT),
            );
        });
        ui.add_space(8.0);

        if !self.lib_loading && self.lib.is_empty() {
            egui::Frame::none()
                .fill(white_a(8))
                .stroke(Stroke::new(1.0_f32, white_a(18)))
                .rounding(Rounding::same(14.0))
                .inner_margin(Margin::same(28.0))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(18.0);
                        ui.label(RichText::new("这个文件夹里还没有壁纸").font(bold(15.0)).color(TEXT));
                        ui.label(
                            RichText::new("下载完成后会自动出现在这里，可以逐张预览、定位、删除")
                                .font(font(12.0))
                                .color(MUTED),
                        );
                        ui.add_space(18.0);
                    });
                });
            return;
        }

        let mut to_delete: Option<PathBuf> = None;
        let mut reveal: Option<PathBuf> = None;
        let mut toggle: Option<PathBuf> = None;
        let mut copy: Option<PathBuf> = None;

        egui::ScrollArea::vertical()
            .id_salt("lib_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for e in &entries {
                    let name = e
                        .path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("?")
                        .to_string();
                    let key = format!("file:{name}");
                    if !e.is_video
                        && !self.lib_thumbs.contains_key(&key)
                        && !self.lib_thumb_failed.contains(&key)
                        && !self.thumb_queued.contains(&key)
                    {
                        self.thumb_queued.insert(key.clone());
                        let _ = self.thumb_tx.send(ThumbJob {
                            key: key.clone(),
                            url: String::new(),
                            referer: None,
                            proxy: None,
                            local: Some(e.path.clone()),
                        });
                    }
                    let checked = self.lib_selected.contains(&e.path);
                    let (row, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::click());
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    let h = ctx.animate_bool_with_time(resp.id.with("lh"), resp.hovered(), 0.12);
                    let p = ui.painter().clone();
                    p.rect_filled(
                        row,
                        Rounding::same(12.0),
                        if checked {
                            with_alpha(ACCENT, 46)
                        } else {
                            mix(white_a(8), white_a(16), h)
                        },
                    );
                    p.rect_stroke(
                        row,
                        Rounding::same(12.0),
                        Stroke::new(
                            1.0_f32,
                            if checked { with_alpha(ACCENT, 170) } else { white_a(16) },
                        ),
                    );

                    let thumb =
                        Rect::from_min_size(pos2(row.left() + 10.0, row.top() + 8.0), vec2(80.0, 46.0));
                    let clip = p.with_clip_rect(thumb.intersect(p.clip_rect()));
                    if let Some(tex) = self.lib_thumbs.get(&key) {
                        let uv = uv_for_cover(tex.size_vec2(), thumb.size());
                        clip.image(tex.id(), thumb, uv, Color32::WHITE);
                    } else {
                        clip.rect_filled(thumb, Rounding::same(6.0), rgba(255, 255, 255, 12));
                        if e.is_video {
                            let c = thumb.center();
                            clip.add(egui::Shape::convex_polygon(
                                vec![c + vec2(-5.0, -7.0), c + vec2(-5.0, 7.0), c + vec2(7.0, 0.0)],
                                rgba(255, 255, 255, 170),
                                Stroke::NONE,
                            ));
                        }
                    }

                    let chk = Rect::from_center_size(
                        pos2(thumb.right() + 22.0, row.center().y),
                        vec2(26.0, 26.0),
                    );
                    let chk_resp = ui.interact(chk, resp.id.with("chk"), Sense::click());
                    p.circle_filled(chk.center(), 10.0, if checked { ACCENT } else { white_a(20) });
                    p.circle_stroke(chk.center(), 10.0, Stroke::new(1.5_f32, white_a(150)));
                    if checked {
                        p.line_segment(
                            [chk.center() + vec2(-4.0, 0.0), chk.center() + vec2(-1.0, 3.0)],
                            Stroke::new(2.0_f32, Color32::WHITE),
                        );
                        p.line_segment(
                            [chk.center() + vec2(-1.0, 3.0), chk.center() + vec2(4.0, -3.0)],
                            Stroke::new(2.0_f32, Color32::WHITE),
                        );
                    }

                    let text_x = chk.right() + 10.0;
                    let name_w = (row.right() - text_x - 215.0).max(80.0);
                    let nm = fit_text(&p, &name, font(12.5), name_w);
                    p.text(
                        pos2(text_x, row.center().y - 9.0),
                        Align2::LEFT_CENTER,
                        nm,
                        font(12.5),
                        TEXT_SOFT,
                    );
                    let meta = format!(
                        "{} · {}",
                        downloader::fmt_bytes(e.size),
                        fmt_time(e.modified)
                    );
                    p.text(
                        pos2(text_x, row.center().y + 10.0),
                        Align2::LEFT_CENTER,
                        meta,
                        font(10.5),
                        MUTED,
                    );

                    let mut x = row.right() - 10.0;
                    let mut action_btn = |label: &str, color: Color32, id: &str| -> bool {
                        let w = 44.0;
                        let r =
                            Rect::from_min_size(pos2(x - w, row.center().y - 13.0), vec2(w, 26.0));
                        let br = ui.interact(r, resp.id.with(id), Sense::click());
                        if br.clicked() {
                            return true;
                        }
                        if br.hovered() {
                            p.rect_filled(r, Rounding::same(7.0), white_a(18));
                        }
                        p.text(r.center(), Align2::CENTER_CENTER, label, font(11.5), color);
                        x = r.left() - 4.0;
                        false
                    };
                    if action_btn("删除", ERR, "del") {
                        to_delete = Some(e.path.clone());
                    }
                    if action_btn("定位", MUTED, "loc") {
                        reveal = Some(e.path.clone());
                    }
                    if action_btn("复制", MUTED, "cpy") {
                        copy = Some(e.path.clone());
                    }
                    if action_btn("预览", ACCENT_SOFT, "pv") {
                        open_external(&e.path.display().to_string());
                    }

                    // 行本体可点（切换勾选），但右侧「预览/复制/定位/删除」区域要留给按钮，
                    // 否则点删除会被行点击吞掉——之前就是这么点不动的。
                    let body_rect = Rect::from_min_max(row.min, pos2(row.right() - 200.0, row.max.y));
                    let body_resp = ui.interact(body_rect, resp.id.with("body"), Sense::click());
                    if chk_resp.clicked() || body_resp.clicked() {
                        toggle = Some(e.path.clone());
                    }
                }
            });

        if let Some(p) = toggle {
            if !self.lib_selected.remove(&p) {
                self.lib_selected.insert(p);
            }
        }
        if let Some(p) = to_delete {
            self.confirm_delete = Some(vec![p]);
        }
        if let Some(p) = reveal {
            reveal_in_folder(&p);
        }
        if let Some(p) = copy {
            ctx.copy_text(p.display().to_string());
            self.toast("路径已复制到剪贴板", ToastKind::Ok);
        }
    }

    /// 删除确认弹窗
    fn ui_confirm_delete(&mut self, ctx: &egui::Context) {
        let Some(list) = self.confirm_delete.clone() else {
            return;
        };
        let screen = ctx.screen_rect();
        let mut backdrop = false;
        egui::Area::new(egui::Id::new("del_overlay"))
            .order(egui::Order::Middle)
            .fixed_pos(pos2(0.0, 0.0))
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(3, 5, 12, 190));
                if resp.clicked() {
                    backdrop = true;
                }
            });
        let mut close = false;
        let mut go = false;
        // 用 Area + Frame 而不是 Window：Window 会把高度撑到整屏，
        // 一两个文件的确认框拉成 450px 高非常难看。
        egui::Area::new(egui::Id::new("del_modal"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(rgba(40, 40, 42, 252))
                    .stroke(Stroke::new(1.0_f32, with_alpha(ERR, 120)))
                    .rounding(Rounding::same(16.0))
                    .inner_margin(Margin::same(22.0))
                    .shadow(Shadow {
                        offset: vec2(0.0, 20.0),
                        blur: 50.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(190),
                    })
                    .show(ui, |ui| {
                        ui.set_width(420.0);
                        ui.label(RichText::new("确认删除？").font(bold(17.0)).color(TEXT));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "将从磁盘上永久删除 {} 个文件（不进回收站）：",
                                list.len()
                            ))
                            .font(font(12.0))
                            .color(MUTED),
                        );
                        ui.add_space(6.0);
                        // 文件少就直接列出来（弹窗紧贴内容），多了再滚动
                        let draw_names = |ui: &mut Ui| {
                            for p in list.iter().take(40) {
                                ui.label(
                                    RichText::new(
                                        p.file_name()
                                            .unwrap_or_default()
                                            .to_string_lossy()
                                            .to_string(),
                                    )
                                    .font(font(11.5))
                                    .color(TEXT_SOFT),
                                );
                            }
                            if list.len() > 40 {
                                ui.label(
                                    RichText::new(format!("…等 {} 个", list.len()))
                                        .font(font(11.0))
                                        .color(FAINT),
                                );
                            }
                        };
                        if list.len() <= 4 {
                            draw_names(ui);
                        } else {
                            egui::ScrollArea::vertical()
                                .max_height(140.0)
                                .auto_shrink([false, true])
                                .show(ui, draw_names);
                        }
                        ui.add_space(12.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let b = egui::Button::new(
                                RichText::new("永久删除").font(bold(13.0)).color(Color32::WHITE),
                            )
                            .fill(ERR)
                            .stroke(Stroke::new(1.0_f32, white_a(40)))
                            .rounding(Rounding::same(10.0))
                            .min_size(vec2(96.0, 36.0));
                            if ui.add(b).clicked() {
                                go = true;
                            }
                            let c = egui::Button::new(
                                RichText::new("保留").font(font(13.0)).color(MUTED),
                            )
                            .fill(white_a(12))
                            .stroke(Stroke::new(1.0_f32, white_a(26)))
                            .rounding(Rounding::same(10.0))
                            .min_size(vec2(80.0, 36.0));
                            if ui.add(c).clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if go {
            self.delete_files(&list);
            self.confirm_delete = None;
            return;
        }
        if close || backdrop {
            self.confirm_delete = None;
        }
    }

    // ------------------------------ 任务面板 ------------------------------

    fn ui_job_panel(&mut self, ctx: &egui::Context) {
        if !self.show_job_panel {
            return;
        }
        let Some(job) = self.job.as_ref() else {
            return;
        };
        let mut close = false;
        let mut reveal: Option<String> = None;
        let mut cancel_one: Option<usize> = None;
        let mut cancel_all = false;
        let mut retry = false;
        let mut open_lib = false;

        let done = job.done();
        let total = job.total;
        let got = job.got();
        let total_bytes = job.total_bytes();
        let speed = job.speed();
        let running = job.running;
        let failed = job.failed;
        let canceled = job.canceled;

        egui::Area::new(egui::Id::new("job_panel"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_TOP, [-18.0, 18.0])
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(rgba(44, 44, 46, 246))
                    .stroke(Stroke::new(1.0_f32, white_a(26)))
                    .rounding(Rounding::same(16.0))
                    .inner_margin(Margin::same(16.0))
                    .shadow(Shadow {
                        offset: vec2(0.0, 14.0),
                        blur: 38.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(160),
                    })
                    .show(ui, |ui| {
                        ui.set_width(360.0);
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                            let dot_col = if running {
                                OK
                            } else if failed > 0 {
                                ERR
                            } else {
                                CYAN
                            };
                            ui.painter().circle_filled(dot.center(), 4.0, dot_col);
                            ui.label(
                                RichText::new(if running { "正在下载" } else { "下载结束" })
                                    .font(bold(15.5))
                                    .color(TEXT),
                            );
                            ui.label(
                                RichText::new(format!("{done}/{total}"))
                                    .font(font(11.5))
                                    .color(MUTED),
                            );
                            let elapsed = job.started.elapsed().as_secs();
                            if running && elapsed > 0 {
                                ui.label(
                                    RichText::new(format!(
                                        "用时 {}",
                                        if elapsed < 60 {
                                            format!("{elapsed}s")
                                        } else {
                                            format!("{}m{}s", elapsed / 60, elapsed % 60)
                                        }
                                    ))
                                    .font(font(10.5))
                                    .color(FAINT),
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let b = egui::Button::new(
                                    RichText::new("×").font(font(13.0)).color(MUTED),
                                )
                                .frame(false);
                                if ui.add(b).clicked() {
                                    close = true;
                                }
                            });
                        });

                        // 总体进度：有字节信息就按字节，没有就按条数
                        let pct = if total_bytes > 0 {
                            (got as f32 / total_bytes as f32).clamp(0.0, 1.0)
                        } else if total > 0 {
                            (done as f32 / total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let (bar_rect, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
                        let p = ui.painter();
                        p.rect_filled(bar_rect, Rounding::same(4.0), white_a(18));
                        if pct > 0.0 {
                            let w = (bar_rect.width() * pct).max(8.0);
                            let fill = Rect::from_min_size(bar_rect.min, vec2(w, bar_rect.height()));
                            p.rect_filled(fill, Rounding::same(4.0), if failed > 0 { WARN } else { ACCENT });
                            if running {
                                let t = ui.input(|i| i.time) as f32;
                                let sweep = (t * 0.8) % 1.0;
                                let sx = fill.left() + fill.width() * sweep;
                                let hi = Rect::from_min_size(pos2(sx, fill.top()), vec2(14.0, fill.height()))
                                    .intersect(fill);
                                if hi.width() > 0.5 {
                                    p.rect_filled(hi, Rounding::same(4.0), white_a(70));
                                }
                            }
                        }

                        // 速度 / 已下载 / 剩余时间：大图慢链路时这几项才是“有没有在动”的关键
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            if running {
                                ui.label(
                                    RichText::new(format!("{}/s", downloader::fmt_bytes(speed as u64)))
                                        .font(bold(12.0))
                                        .color(CYAN),
                                );
                            }
                            let size_txt = if total_bytes > 0 {
                                format!("{} / {}", downloader::fmt_bytes(got), downloader::fmt_bytes(total_bytes))
                            } else {
                                downloader::fmt_bytes(got)
                            };
                            ui.label(RichText::new(size_txt).font(font(11.0)).color(MUTED));
                            if running {
                                ui.label(
                                    RichText::new(downloader::eta_text(got, Some(total_bytes).filter(|t| *t > 0), speed))
                                        .font(font(11.0))
                                        .color(MUTED),
                                );
                            }
                        });

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            stat_chip(ui, "成功", job.ok, OK);
                            stat_chip(ui, "跳过", job.skipped, INDIGO);
                            stat_chip(ui, "失败", failed, ERR);
                            if canceled > 0 {
                                stat_chip(ui, "取消", canceled, MUTED);
                            }
                            stat_chip(ui, "总计", total, TEXT);
                        });
                        ui.add_space(6.0);

                        egui::ScrollArea::vertical()
                            .id_salt("joblist")
                            .max_height(268.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                for (i, it) in job.items.iter().enumerate() {
                                    let c = match it.status {
                                        ItemStatus::Pending => FAINT,
                                        ItemStatus::Downloading => CYAN,
                                        ItemStatus::Done => OK,
                                        ItemStatus::Skipped => INDIGO,
                                        ItemStatus::Failed => ERR,
                                        ItemStatus::Canceled => MUTED,
                                    };
                                    let per_pct = match (it.got, it.total) {
                                        (g, Some(t)) if t > 0 => (g as f32 / t as f32).clamp(0.0, 1.0),
                                        _ => 0.0,
                                    };
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
                                        ui.painter().circle_filled(pos2(dot.center().x, dot.center().y), 3.5, c);
                                        let meta = match it.status {
                                            ItemStatus::Done => downloader::fmt_bytes(it.got),
                                            ItemStatus::Skipped => "已存在".to_string(),
                                            ItemStatus::Failed => "失败".to_string(),
                                            ItemStatus::Canceled => "已取消".to_string(),
                                            ItemStatus::Downloading => {
                                                if it.total.unwrap_or(0) > 0 {
                                                    format!("{:.0}%", per_pct * 100.0)
                                                } else {
                                                    downloader::fmt_bytes(it.got)
                                                }
                                            }
                                            ItemStatus::Pending => "等待".to_string(),
                                        };
                                        let meta_w = 62.0;
                                        let name_w = (ui.available_width() - meta_w - 24.0).max(60.0);
                                        let name = fit_text(ui.painter(), &it.name, font(11.5), name_w);
                                        ui.add(
                                            egui::Label::new(RichText::new(name).font(font(11.5)).color(TEXT_SOFT))
                                                .truncate(),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if it.status == ItemStatus::Downloading {
                                                let cb = egui::Button::new(
                                                    RichText::new("取消").font(font(10.0)).color(ERR),
                                                )
                                                .frame(false);
                                                if ui.add(cb).clicked() {
                                                    cancel_one = Some(i);
                                                }
                                            } else {
                                                ui.label(RichText::new(meta).font(font(10.5)).color(MUTED));
                                            }
                                        });
                                    });
                                    // 单条进度条
                                    if it.status == ItemStatus::Downloading {
                                        let (r, _) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), 3.0),
                                            Sense::hover(),
                                        );
                                        ui.painter().rect_filled(r, Rounding::same(2.0), white_a(16));
                                        let w = (r.width() * per_pct).max(2.0);
                                        ui.painter().rect_filled(
                                            Rect::from_min_size(r.min, vec2(w, r.height())),
                                            Rounding::same(2.0),
                                            CYAN,
                                        );
                                    }
                                    if it.status == ItemStatus::Failed {
                                        if let Some(err) = &it.error {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(err).font(font(10.5)).color(rgba(253, 164, 175, 255)),
                                                )
                                                .wrap(),
                                            );
                                        }
                                    }
                                }
                            });

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if running {
                                let b = egui::Button::new(
                                    RichText::new("全部取消").font(font(11.5)).color(ERR),
                                )
                                .fill(with_alpha(ERR, 26))
                                .stroke(Stroke::new(1.0_f32, with_alpha(ERR, 120)))
                                .rounding(Rounding::same(8.0));
                                if ui.add(b).clicked() {
                                    cancel_all = true;
                                }
                            } else {
                                if failed + canceled > 0 {
                                    let b = egui::Button::new(
                                        RichText::new("重试失败项").font(font(11.5)).color(ACCENT_SOFT),
                                    )
                                    .fill(with_alpha(ACCENT, 30))
                                    .stroke(Stroke::new(1.0_f32, with_alpha(ACCENT_SOFT, 110)))
                                    .rounding(Rounding::same(8.0));
                                    if ui.add(b).clicked() {
                                        retry = true;
                                    }
                                }
                                let b = egui::Button::new(
                                    RichText::new("打开本地库").font(font(11.5)).color(TEXT_SOFT),
                                )
                                .fill(white_a(12))
                                .stroke(Stroke::new(1.0_f32, white_a(26)))
                                .rounding(Rounding::same(8.0));
                                if ui.add(b).clicked() {
                                    open_lib = true;
                                }
                            }
                            let b = egui::Button::new(
                                RichText::new("打开文件夹").font(font(11.5)).color(MUTED),
                            )
                            .fill(white_a(12))
                            .stroke(Stroke::new(1.0_f32, white_a(26)))
                            .rounding(Rounding::same(8.0));
                            if ui.add(b).clicked() {
                                reveal = Some(job.out_dir.clone());
                            }
                        });
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&job.out_dir).font(font(10.0)).color(FAINT),
                            )
                            .truncate(),
                        );
                    });
            });

        if let Some(i) = cancel_one {
            if let Some(engine) = self.job.as_ref().and_then(|j| j.engine.clone()) {
                engine.cancel(i);
                self.toast("已取消这一项（.part 会保留，可续传）", ToastKind::Warn);
            }
        }
        if cancel_all {
            if let Some(engine) = self.job.as_ref().and_then(|j| j.engine.clone()) {
                engine.cancel_all();
                self.toast("正在取消全部任务…", ToastKind::Warn);
            }
        }
        if retry {
            self.retry_failed(ctx);
        }
        if open_lib {
            self.show_library = true;
            self.reload_library(Some(ctx));
        }
        if close {
            self.show_job_panel = false;
        }
        if let Some(d) = reveal {
            open_folder(&d);
        }
    }

    // ------------------------------ API Key 弹窗 ------------------------------

    fn ui_key_modal(&mut self, ctx: &egui::Context) {
        if !self.show_key_modal {
            return;
        }
        let screen = ctx.screen_rect();
        let mut backdrop = false;
        egui::Area::new(egui::Id::new("modal_overlay"))
            .order(egui::Order::Middle)
            .fixed_pos(pos2(0.0, 0.0))
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(3, 5, 12, 185));
                if resp.clicked() {
                    backdrop = true;
                }
            });

        let mut close = false;
        let mut save = false;
        let mut clear_pv = false;
        let mut open_pv_dir = false;
        // egui 的 ScrollArea 只有在 Window 有确定高度时才可靠：给它一个固定高度，
        // 内容超出就滚动，底部的「保存 / 取消」始终露在外面。
        let modal_h = (screen.height() - 48.0).clamp(320.0, 960.0);
        egui::Window::new("keys_modal")
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .movable(false)
            .fixed_size(vec2(518.0, modal_h))
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                egui::Frame::none()
                    .fill(rgba(40, 40, 42, 250))
                    .stroke(Stroke::new(1.0_f32, white_a(26)))
                    .rounding(Rounding::same(16.0))
                    .inner_margin(Margin::same(24.0))
                    .shadow(Shadow {
                        offset: vec2(0.0, 20.0),
                        blur: 50.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(180),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(470.0);
                // 小屏幕（比如 1366×768 的笔记本）上内容比窗口高时整块可滚动，不会点不到「保存」
                let body_max_h = (modal_h - 112.0).max(160.0);
                egui::ScrollArea::vertical()
                    .max_height(body_max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                ui.set_width(466.0);
                ui.label(RichText::new("API Key 设置").font(bold(18.0)).color(TEXT));
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Key 只保存在本机配置文件 ~/.wallpaper-dl.json 中，不会上传到任何服务器；也可以用环境变量提供。")
                        .font(font(12.0))
                        .color(MUTED),
                );
                ui.add_space(12.0);
                // ---------------- 代理（懒人式）----------------
                egui::Frame::none()
                    .fill(white_a(8))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::symmetric(12.0, 10.0))
                    .show(ui, |ui| {
                        ui.set_width(442.0);
                        ui.label(
                            RichText::new("代理（Wallhaven / Unsplash / Backiee 等站点需要）")
                                .font(bold(12.0))
                                .color(TEXT_SOFT),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut self.proxy)
                                    .hint_text("http://127.0.0.1:7890")
                                    .desired_width(206.0)
                                    .font(font(12.0)),
                            );
                            if r.changed() {
                                // 地址改了，上次的“可用/不可用”结论就过期了，不能继续显示误导人
                                self.proxy_state = ProxyState::Idle;
                            }
                            let mk = |t: &str| {
                                egui::Button::new(RichText::new(t).font(font(11.0)).color(TEXT_SOFT))
                                    .fill(white_a(14))
                                    .stroke(Stroke::new(1.0_f32, white_a(24)))
                                    .rounding(Rounding::same(7.0))
                                    .min_size(vec2(64.0, 24.0))
                            };
                            if ui.add(mk("自动检测")).clicked() {
                                self.start_proxy_probe(ctx);
                            }
                            if ui.add(mk("测试")).clicked() {
                                self.test_proxy(ctx);
                            }
                            if ui.add(mk("免费代理")).clicked() {
                                self.start_free_proxy(ctx);
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let mut auto = self.auto_proxy;
                            if ui
                                .checkbox(
                                    &mut auto,
                                    RichText::new("直连失败自动改用代理")
                                        .font(font(11.0))
                                        .color(MUTED),
                                )
                                .changed()
                            {
                                self.auto_proxy = auto;
                                self.persist();
                            }
                            ui.add_space(6.0);
                            match &self.proxy_state {
                                ProxyState::Idle => ui.label(
                                    RichText::new("未检测").font(font(10.5)).color(FAINT),
                                ),
                                ProxyState::Checking => ui.label(
                                    RichText::new(if self.free_proxy_busy {
                                        "正在从公开列表筛选免费代理（约 10–25 秒）…"
                                    } else {
                                        "检测中…"
                                    })
                                    .font(font(10.5))
                                    .color(WARN),
                                ),
                                ProxyState::Ok(p) => ui.label(
                                    RichText::new(format!("可用：{p}")).font(font(10.5)).color(OK),
                                ),
                                ProxyState::Bad(m) => ui.label(
                                    RichText::new(m.clone()).font(font(10.5)).color(ERR),
                                ),
                            };
                        });
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new("Clash 常见 7890 · v2rayN 10809 · SS 1080；留空 = 直连；不写协议默认 http://，也支持 socks5://")
                                .font(font(10.5))
                                .color(FAINT),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("「免费代理」：从公开列表自动测速挑公共节点（实验性，约 15–40 秒）。免费公共代理成功率低、容易失效、速度一般，只适合临时抓公开图片，别用来登录账号或付款；长期用建议自备 Clash / v2rayN 后点「自动检测」。")
                                .font(font(10.5))
                                .color(FAINT),
                        );
                    });
                ui.add_space(10.0);
                // ---------------- 预览缓存（动态壁纸「预览播放」留下的文件）----------------
                {
                    let cache_dir = preview_cache::dir_for(&self.resolve_out_dir());
                    self.pv_cache = preview_cache::stat(&cache_dir);
                    let st = self.pv_cache;
                    egui::Frame::none()
                        .fill(white_a(8))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(12.0, 9.0))
                        .show(ui, |ui| {
                            ui.set_width(442.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("预览缓存").font(bold(12.0)).color(TEXT_SOFT));
                                ui.label(
                                    RichText::new(if st.files == 0 {
                                        "空（动态壁纸点「预览播放」才会写入）".to_string()
                                    } else {
                                        format!("{} 个文件 · {}", st.files, human_size(st.bytes))
                                    })
                                    .font(font(11.5))
                                    .color(if st.files == 0 { FAINT } else { TEXT }),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let mk = |t: &str| {
                                        egui::Button::new(RichText::new(t).font(font(11.0)).color(TEXT_SOFT))
                                            .fill(white_a(14))
                                            .stroke(Stroke::new(1.0_f32, white_a(24)))
                                            .rounding(Rounding::same(7.0))
                                            .min_size(vec2(64.0, 24.0))
                                    };
                                    if ui.add(mk("清空")).clicked() {
                                        clear_pv = true;
                                    }
                                    if ui.add(mk("打开文件夹")).clicked() {
                                        open_pv_dir = true;
                                    }
                                });
                            });
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new("放在 下载文件夹/.preview-cache（不占系统临时目录）；3 天未用或超过 600 MB 自动清理；想留的请在预览里点「保留到下载文件夹」")
                                    .font(font(10.5))
                                    .color(FAINT),
                            );
                        });
                }
                ui.add_space(10.0);
                // 每个 Key 一行：输入框 + 申请页 + 在线测试
                const KEY_ROWS: &[(&str, &str, &str, &str, &str)] = &[
                    (
                        "unsplash",
                        "Unsplash Access Key",
                        "粘贴 Access Key",
                        "unsplash.com/developers → New Application → Access Key",
                        "https://unsplash.com/developers",
                    ),
                    (
                        "pexels",
                        "Pexels API Key",
                        "粘贴 API Key",
                        "pexels.com/api → 登录后直接显示你的 Key",
                        "https://www.pexels.com/api/",
                    ),
                    (
                        "pixabay",
                        "Pixabay API Key",
                        "粘贴 API Key",
                        "pixabay.com/api/docs 页面里直接显示你的 Key",
                        "https://pixabay.com/api/docs/",
                    ),
                    (
                        "alphacoders",
                        "Alpha Coders Key（可选）",
                        "可留空",
                        "不填也能看评分榜；alphacoders.com/api 可免费申请",
                        "https://alphacoders.com/api",
                    ),
                    (
                        "wallhaven",
                        "Wallhaven Key（可选）",
                        "可留空",
                        "SFW 内容不需要；wallhaven.cc/settings/account 里申请",
                        "https://wallhaven.cc/settings/account",
                    ),
                ];
                let mut open_link: Option<&'static str> = None;
                let mut start_test = false;
                for (id, label, ph, hint, apply_url) in KEY_ROWS {
                    let env_has = self.env_has(id);
                    let state = *self.key_test.get(*id).unwrap_or(&KeyTest::Idle);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(*label).font(bold(12.0)).color(TEXT_SOFT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let b = egui::Button::new(
                                RichText::new("申请页").font(font(10.5)).color(ACCENT_SOFT),
                            )
                            .frame(false);
                            if ui.add(b).on_hover_text(*hint).clicked() {
                                open_link = Some(apply_url);
                            }
                            match state {
                                KeyTest::Testing => {
                                    ui.label(RichText::new("测试中…").font(font(10.0)).color(WARN));
                                }
                                KeyTest::Ok => {
                                    ui.label(RichText::new("✔ 可用").font(font(10.0)).color(OK));
                                }
                                KeyTest::Fail => {
                                    ui.label(RichText::new("✘ 不可用").font(font(10.0)).color(ERR));
                                }
                                KeyTest::Idle => {}
                            }
                            if env_has {
                                ui.label(
                                    RichText::new("已用环境变量")
                                        .font(font(10.0))
                                        .color(FAINT),
                                );
                            }
                        });
                    });
                    let val = self.keys.get_mut(id);
                    ui.add(
                        egui::TextEdit::singleline(val)
                            .font(font(12.5))
                            .password(true)
                            .desired_width(f32::INFINITY)
                            .hint_text(RichText::new(*ph).color(FAINT))
                            .margin(Margin::symmetric(8.0, 5.0)),
                    );
                    ui.label(RichText::new(*hint).font(font(10.0)).color(FAINT));
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    let b = egui::Button::new(
                        RichText::new("测试全部已填 Key（真实请求一次）")
                            .font(font(11.5))
                            .color(ACCENT_SOFT),
                    )
                    .fill(with_alpha(ACCENT, 26))
                    .stroke(Stroke::new(1.0_f32, with_alpha(ACCENT_SOFT, 100)))
                    .rounding(Rounding::same(8.0));
                    if ui.add(b).clicked() {
                        start_test = true;
                    }
                    ui.label(
                        RichText::new("测完再保存，省得猜 Key 对不对")
                            .font(font(10.0))
                            .color(FAINT),
                    );
                });
                ui.add_space(4.0);
                if let Some(u) = open_link {
                    open_external(u);
                }
                if start_test {
                    // 先落盘，测试请求用的是内存里的 key
                    self.persist();
                    self.start_key_test(ctx);
                }
                    }); // 结束 ScrollArea：内容在这上面滚，「保存 / 取消」固定露在底部

                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let save_btn = egui::Button::new(
                        RichText::new("保存").font(bold(13.5)).color(Color32::WHITE),
                    )
                    .fill(ACCENT)
                    .stroke(Stroke::new(1.0_f32, white_a(45)))
                    .rounding(Rounding::same(11.0))
                    .min_size(vec2(88.0, 38.0));
                    if ui.add(save_btn).clicked() {
                        save = true;
                    }
                    ui.add_space(4.0);
                    let cancel_btn = egui::Button::new(
                        RichText::new("取消").font(font(13.0)).color(MUTED),
                    )
                    .fill(white_a(12))
                    .stroke(Stroke::new(1.0_f32, white_a(26)))
                    .rounding(Rounding::same(11.0))
                    .min_size(vec2(76.0, 38.0));
                    if ui.add(cancel_btn).clicked() {
                        close = true;
                    }
                });
            });

        if open_pv_dir {
            let dir = preview_cache::resolve_dir(&self.resolve_out_dir());
            open_folder(&dir.display().to_string());
        }
        if clear_pv {
            let dir = preview_cache::dir_for(&self.resolve_out_dir());
            let freed = preview_cache::clear(&dir);
            self.pv_cache = preview_cache::stat(&dir);
            // 当前预览的缓存文件如果被删了，把状态里的路径清空，下次点「预览播放」会重新下载
            let cur_key = self.pv_video.as_ref().map(|p| p.key.clone());
            if let Some(k) = cur_key {
                if let Some(p) = self.pv_video_path(&k) {
                    if !p.is_file() {
                        self.forget_pv_path(&k, "预览缓存已清空");
                    }
                }
            }
            if self.pv_cache.files > 0 {
                self.toast(
                    format!(
                        "已释放 {}，还有 {} 个文件正被播放器占用（关掉播放器再清）",
                        human_size(freed),
                        self.pv_cache.files
                    ),
                    ToastKind::Warn,
                );
            } else if freed == 0 {
                self.toast("预览缓存本来就是空的", ToastKind::Ok);
            } else {
                self.toast(format!("已清空预览缓存，释放 {}", human_size(freed)), ToastKind::Ok);
            }
        }
        if save {
            self.persist();
            self.close_and_toast("API Key 已保存", ToastKind::Ok);
            return;
        }
        if close || backdrop {
            self.show_key_modal = false;
        }
    }

    /// 自动探测本机代理：先扫常见客户端端口（Clash / v2rayN / SS 等），
    /// 端口通不算数，必须真的经它访问一次 wallhaven.cc 才算可用 —— 避免「端口开着但其实不通」。
    fn start_proxy_probe(&mut self, ctx: &egui::Context) {
        if self.proxy_rx.is_some() {
            self.toast("正在检测，稍等…", ToastKind::Warn);
            return;
        }
        self.proxy_state = ProxyState::Checking;
        self.free_proxy_busy = false;
        let (tx, rx) = mpsc::channel();
        self.proxy_rx = Some(rx);
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            const PORTS: &[u16] = &[7890, 7897, 10809, 10808, 1080, 8889, 2080, 8080, 7891, 6152];
            let mut found: Option<String> = None;
            'ports: for port in PORTS {
                let addr = format!("127.0.0.1:{port}");
                let Ok(sock) = addr.parse() else { continue };
                if std::net::TcpStream::connect_timeout(&sock, Duration::from_millis(220)).is_err() {
                    continue;
                }
                // 每个开着 TCP 的端口先按 HTTP 代理试，不行再按 SOCKS5 试：
                // Clash 的混合端口 7890 两种都认；纯 SOCKS5 的（比如 Shadowsocks 的 1080）以前会被漏掉
                for scheme in ["http", "socks5"] {
                    let proxy = format!("{scheme}://{addr}");
                    if probe_via_proxy(&proxy).is_ok() {
                        found = Some(proxy);
                        break 'ports;
                    }
                }
            }
            let res = match found {
                Some(p) => Ok(p),
                None => Err("没找到可用代理：先打开 Clash / v2rayN 等客户端，或手动填端口".to_string()),
            };
            let _ = tx.send(res);
            repaint.request_repaint();
        });
        ctx.request_repaint();
    }

    /// 内置免费代理（实验性）：从公开列表拉候选 → 并发测速 → 再用真实目标站点复核 → 填进代理框。
    /// 全程后台线程，结果走和「自动检测 / 测试」同一条 proxy_rx 通道（poll_proxy 统一处理）。
    fn start_free_proxy(&mut self, ctx: &egui::Context) {
        if self.proxy_rx.is_some() {
            self.toast("正在检测/筛选，稍等…", ToastKind::Warn);
            return;
        }
        self.proxy_state = ProxyState::Checking;
        self.free_proxy_busy = true;
        let (tx, rx) = mpsc::channel();
        self.proxy_rx = Some(rx);
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let res = (|| -> Result<String, String> {
                let hits = free_proxy::find_fastest()?;
                for h in &hits {
                    if free_proxy::verify(&h.proxy) {
                        return Ok(h.proxy.clone());
                    }
                }
                Err(format!(
                    "这次筛到 {} 个能连外网的公共节点，但访问 Wallhaven 复核都没通过。公共免费代理成功率本来就很低（不是程序坏了），可以再点几次「免费代理」，或用自己的 Clash / v2rayN 点「自动检测」",
                    hits.len()
                ))
            })();
            let _ = tx.send(res);
            repaint.request_repaint();
        });
        ctx.request_repaint();
    }

    /// 手动测试当前填的代理地址
    fn test_proxy(&mut self, ctx: &egui::Context) {
        if self.proxy_rx.is_some() {
            self.toast("正在测试，稍等…", ToastKind::Warn);
            return;
        }
        let Some(px) = self.effective_proxy() else {
            self.toast("先填代理地址，例如 http://127.0.0.1:7890", ToastKind::Warn);
            return;
        };
        self.proxy_state = ProxyState::Checking;
        self.free_proxy_busy = false;
        let (tx, rx) = mpsc::channel();
        self.proxy_rx = Some(rx);
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let res = match probe_via_proxy(&px) {
                Ok(_) => Ok(px.clone()),
                Err(m) => Err(format!("代理 {px} 用不了：{m}")),
            };
            let _ = tx.send(res);
            repaint.request_repaint();
        });
        ctx.request_repaint();
    }

    /// 在线校验已填写的 Key：每个 Key 真实发一次最小搜索请求
    fn start_key_test(&mut self, ctx: &egui::Context) {
        if self.key_test_rx.is_some() {
            self.toast("正在测试中，稍等…", ToastKind::Warn);
            return;
        }
        let keys = self.keys.to_api();
        let candidates: &[(&str, &str, &str)] = &[
            ("unsplash", "unsplash", "sky"),
            ("pexels", "pexels", "sky"),
            ("pixabay", "pixabay", "sky"),
            ("alphacoders", "abyss", "naruto"),
            ("wallhaven", "wallhaven", "sky"),
        ];
        let mut jobs: Vec<(String, SearchRequest)> = Vec::new();
        for (key_id, source, query) in candidates {
            let filled = match *key_id {
                "unsplash" => !self.keys.unsplash.trim().is_empty(),
                "pexels" => !self.keys.pexels.trim().is_empty(),
                "pixabay" => !self.keys.pixabay.trim().is_empty(),
                "alphacoders" => !self.keys.alphacoders.trim().is_empty(),
                "wallhaven" => !self.keys.wallhaven.trim().is_empty(),
                _ => false,
            };
            if !filled {
                continue;
            }
            jobs.push((
                (*key_id).to_string(),
                SearchRequest {
                    source: (*source).to_string(),
                    query: (*query).to_string(),
                    limit: 1,
                    pages: 1,
                    api_keys: keys.clone(),
                    ..Default::default()
                },
            ));
        }
        if jobs.is_empty() {
            self.toast("还没有填任何 Key（Pexels / Pixabay / Unsplash 都需要）", ToastKind::Warn);
            return;
        }
        for (id, _) in &jobs {
            self.key_test.insert(id.clone(), KeyTest::Testing);
        }
        let (tx, rx) = mpsc::channel();
        self.key_test_rx = Some(rx);
        let repaint = ctx.clone();
        let proxy = self.effective_proxy();
        std::thread::spawn(move || {
            // 测试 Key 也走当前代理：否则 Unsplash / Pexels 的 Key 明明是对的，直连被拦后会被误判成「不可用」
            let client = match http::build_client_with_proxy(proxy.as_deref()) {
                Ok(c) => c,
                Err(_) => {
                    let _ = tx.send(jobs.iter().map(|(id, _)| (id.clone(), false)).collect());
                    repaint.request_repaint();
                    return;
                }
            };
            let mut out = Vec::new();
            for (id, req) in jobs {
                let ok = sources::search_sync(&client, &req)
                    .map(|list| !list.is_empty())
                    .unwrap_or(false);
                out.push((id, ok));
            }
            let _ = tx.send(out);
            repaint.request_repaint();
        });
        ctx.request_repaint();
    }

    fn close_and_toast(&mut self, msg: &str, kind: ToastKind) {
        self.show_key_modal = false;
        self.toast(msg, kind);
    }

    // ------------------------------ Toast ------------------------------

    fn ui_toast(&mut self, ctx: &egui::Context) {
        let Some(t) = &self.toast else { return };
        let color = match t.kind {
            ToastKind::Ok => OK,
            ToastKind::Err => ERR,
            ToastKind::Warn => WARN,
        };
        egui::Area::new(egui::Id::new("toast_area"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_TOP, [0.0, 18.0])
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(rgba(44, 44, 46, 246))
                    .stroke(Stroke::new(1.0_f32, with_alpha(color, 150)))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(Margin::symmetric(18.0, 10.0))
                    .shadow(Shadow {
                        offset: vec2(0.0, 10.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(140),
                    })
                    .show(ui, |ui| {
                        ui.label(RichText::new(&t.text).font(font(13.0)).color(TEXT));
                    });
            });
    }
}

/// 启动桌面 GUI（阻塞直到窗口关闭）。
pub fn run() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(concat!("壁纸工坊 Wallpaper Studio v", env!("CARGO_PKG_VERSION")))
            .with_app_id("wallpaper-dl")
            .with_inner_size([1320.0, 860.0])
            .with_min_inner_size([1080.0, 660.0])
            .with_icon(app_icon()),
        vsync: true,
        ..Default::default()
    };
    eframe::run_native(
        "壁纸工坊",
        options,
        Box::new(|cc| Ok(Box::new(WallpaperApp::new(cc)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_keys() {
        let mut k = SavedKeys::default();
        k.unsplash = "abc".into();
        assert_eq!(k.get("unsplash"), "abc");
        *k.get_mut("pexels") = "xyz".into();
        assert_eq!(k.pexels, "xyz");
        let api = k.to_api();
        assert_eq!(api.unsplash, "abc");
        let mut cfg = SavedConfig::default();
        cfg.source = "unsplash".into();
        cfg.limit = 48;
        cfg.keys = k;
        let text = serde_json::to_string(&cfg).unwrap();
        let back: SavedConfig = serde_json::from_str(&text).unwrap();
        assert_eq!(back.source, "unsplash");
        assert_eq!(back.limit, 48);
        assert_eq!(back.keys.pexels, "xyz");
        // 缺字段也能解析（向后兼容）
        let partial: SavedConfig = serde_json::from_str("{\"source\":\"konachan\"}").unwrap();
        assert_eq!(partial.source, "konachan");
        assert_eq!(partial.limit, 0);
    }

    #[test]
    fn filters_have_sane_defaults() {
        let f = FilterState::for_source("unsplash");
        assert_eq!(f.order, "relevant");
        assert_eq!(f.rating, "safe");
        let f = FilterState::for_source("pixabay");
        assert_eq!(f.order, "popular");
        let f = FilterState::for_source("wallhaven");
        assert_eq!(f.order, "");
    }

    #[test]
    fn color_helpers() {
        let c = mix(Color32::from_rgb(0, 0, 0), Color32::from_rgb(100, 200, 40), 0.5);
        assert_eq!(c.r(), 50);
        assert_eq!(c.g(), 100);
        assert_eq!(c.b(), 20);
        assert_eq!(with_alpha(Color32::WHITE, 0).a(), 0);
        assert_eq!(rgba(1, 2, 3, 4).a(), 4);
    }

    #[test]
    fn hero_text_fits() {
        // 仅 smoke：空宽度返回空串
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let p = ui.painter();
                assert_eq!(fit_text(p, "hello", font(12.0), 0.0), "");
                assert_eq!(fit_text(p, "hello", font(12.0), 500.0), "hello");
            });
        });
    }
}