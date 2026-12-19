//! 壁纸批量下载器（壁纸工坊）：十多个壁纸/素材源的统一收集、下载逻辑。
//! 桌面 GUI 位于 [`gui`] 模块（eframe/egui 原生渲染，不依赖浏览器或 WebView）。
//! 下载引擎在 [`downloader`]，可取消 / 续传 / 上报速度与剩余时间。

pub mod abyss;
pub mod backiee;
pub mod bing;
pub mod booru;
pub mod common;
pub mod desktopography;
pub mod downloader;
pub mod extensions;
pub mod free_proxy;
pub mod gui;
pub mod html;
pub mod http;
pub mod interfacelift;
pub mod mixkit;
pub mod pexels;
pub mod picjumbo;
pub mod picsum;
pub mod pixabay;
pub mod preview_cache;
pub mod simpledesktops;
pub mod sources;
pub mod unsplash;
pub mod wallhaven;