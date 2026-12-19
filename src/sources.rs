//! 统一的搜索调度：Web UI 的 `/api/search` 与内部调用都走这里。

use std::env;

use anyhow::{bail, Result};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

use crate::common::DownloadTask;
use crate::{
    abyss, backiee, bing, booru, desktopography, interfacelift, mixkit, pexels, picjumbo, picsum,
    pixabay, simpledesktops, unsplash, wallhaven,
};

/// Web UI / API 传入的各站点 API Key（不填则回退到环境变量）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiKeys {
    #[serde(default)]
    pub unsplash: String,
    #[serde(default)]
    pub pexels: String,
    #[serde(default)]
    pub pixabay: String,
    #[serde(default)]
    pub alphacoders: String,
    #[serde(default)]
    pub wallhaven: String,
}

/// 统一的搜索请求体。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchRequest {
    pub source: String,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub limit: usize,
    #[serde(default)]
    pub pages: usize,
    /// unsplash / pexels: landscape|portrait|square(squarish) ；pixabay: horizontal|vertical
    #[serde(default)]
    pub orientation: String,
    /// pexels: large|medium|small
    #[serde(default)]
    pub size: String,
    /// unsplash: latest|relevant ；pixabay: latest|popular ；abyss: newest|highest_rated ；interfacelift: date|downloads|rating
    #[serde(default)]
    pub order: String,
    /// pixabay: photo|illustration|vector
    #[serde(default)]
    pub image_type: String,
    #[serde(default)]
    pub min_width: Option<u32>,
    #[serde(default)]
    pub min_height: Option<u32>,
    /// unsplash: 传给 raw 链接的最大宽度
    #[serde(default)]
    pub width: Option<u32>,
    /// booru: safe|questionable|explicit|all
    #[serde(default)]
    pub rating: String,
    /// konachan: 使用 konachan.net 安全镜像
    #[serde(default)]
    pub safe: bool,
    /// interfacelift: 目标分辨率
    #[serde(default)]
    pub resolution: String,
    /// desktopography / simpledesktops / interfacelift / backiee: 自定义列表入口
    #[serde(default)]
    pub url: String,
    /// backiee: 浏览器 Cookie
    #[serde(default)]
    pub cookie: String,
    #[serde(default)]
    pub api_keys: ApiKeys,
}

fn nonempty(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn env_or(value: &str, env_key: &str) -> String {
    let v = value.trim();
    if !v.is_empty() {
        v.to_string()
    } else {
        env::var(env_key).unwrap_or_default()
    }
}

/// 同步执行一次搜索/收集。不会下载，只返回任务元数据。
pub fn search_sync(client: &Client, req: &SearchRequest) -> Result<Vec<DownloadTask>> {
    let source = req.source.trim().to_ascii_lowercase();
    let limit = req.limit.clamp(1, 200);
    let pages = req.pages.min(20);
    let query = nonempty(&req.query);

    match source.as_str() {
        "wallhaven" => {
            let opts = wallhaven::WallhavenOpts {
                query: query.clone(),
                sorting: None,
                order: "desc".into(),
                purity: "sfw".into(),
                categories: vec!["general".into(), "anime".into(), "people".into()],
                atleast: None,
                resolutions: None,
                ratios: None,
                colors: None,
                top_range: None,
                api_key: nonempty(&env_or(&req.api_keys.wallhaven, "WALLHAVEN_API_KEY")),
                limit,
                pages,
            };
            wallhaven::collect(client, &opts)
        }
        "abyss" | "alphacoders" | "wallpaperabyss" => {
            let sort = match req.order.trim().to_ascii_lowercase().as_str() {
                "newest" | "latest" => "newest",
                _ => "highest_rated",
            };
            let opts = abyss::AbyssOpts {
                query: query.clone(),
                tag_id: None,
                sort: sort.to_string(),
                width: None,
                height: None,
                operator: "min".into(),
                api_key: nonempty(&env_or(&req.api_keys.alphacoders, "ALPHACODERS_KEY")),
                limit,
                pages,
            };
            abyss::collect(client, &opts)
        }
        "backiee" => {
            let opts = backiee::BackieeOpts {
                query: query.clone(),
                category: None,
                url: nonempty(&req.url),
                cookie: nonempty(&env_or(&req.cookie, "BACKIEE_COOKIE")),
                limit,
                pages,
            };
            backiee::collect(client, &opts)
        }
        "unsplash" => {
            let per_page = limit.min(30);
            let opts = unsplash::UnsplashOpts {
                query: query.clone(),
                orientation: req.orientation.clone(),
                order_by: if req.order.trim().eq_ignore_ascii_case("latest") {
                    "latest".into()
                } else {
                    "relevant".into()
                },
                width: req.width,
                per_page,
                pages,
                limit,
                api_key: env_or(&req.api_keys.unsplash, "UNSPLASH_ACCESS_KEY"),
            };
            unsplash::collect(client, &opts)
        }
        "pexels" => {
            let per_page = limit.min(80);
            let opts = pexels::PexelsOpts {
                query: query.clone(),
                orientation: req.orientation.clone(),
                size: req.size.clone(),
                per_page,
                pages,
                limit,
                api_key: env_or(&req.api_keys.pexels, "PEXELS_API_KEY"),
            };
            pexels::collect(client, &opts)
        }
        "pixabay" => {
            let image_type = match req.image_type.trim().to_ascii_lowercase().as_str() {
                "illustration" | "vector" => req.image_type.trim().to_ascii_lowercase(),
                _ => "photo".into(),
            };
            let opts = pixabay::PixabayOpts {
                query: query.clone(),
                orientation: req.orientation.clone(),
                image_type,
                min_width: req.min_width,
                min_height: req.min_height,
                order: if req.order.trim().eq_ignore_ascii_case("latest") {
                    "latest".into()
                } else {
                    "popular".into()
                },
                pages,
                limit,
                api_key: env_or(&req.api_keys.pixabay, "PIXABAY_API_KEY"),
            };
            pixabay::collect(client, &opts)
        }
        // Picjumbo：免 Key、国内直连的免费图库（WordPress 站点，HTML 解析）
        "picjumbo" => {
            let opts = picjumbo::PicjumboOpts { query: query.clone(), limit, pages };
            picjumbo::collect(client, &opts)
        }
        // Picsum：免 Key、国内直连，官方 JSON 接口（Unsplash 精选，不支持关键词）
        "picsum" | "lorempicsum" => picsum::collect(client, limit, pages),
        "simpledesktops" | "simple" => {
            let opts = simpledesktops::SimpleDesktopsOpts {
                url: nonempty(&req.url),
                pages,
                limit,
            };
            simpledesktops::collect(client, &opts)
        }
        "desktopography" => {
            let opts = desktopography::DesktopographyOpts {
                url: nonempty(&req.url),
                pages,
                limit,
            };
            desktopography::collect(client, &opts)
        }
        "interfacelift" => {
            let resolution = nonempty(&req.resolution).unwrap_or_else(|| "2560x1600".into());
            let sort = match req.order.trim().to_ascii_lowercase().as_str() {
                "downloads" | "download" | "popular" => "downloads",
                "rating" | "ratings" => "rating",
                _ => "date",
            };
            let opts = interfacelift::InterfaceLiftOpts {
                resolution,
                sort: sort.to_string(),
                url: nonempty(&req.url),
                pages,
                limit,
            };
            interfacelift::collect(client, &opts)
        }
        // 必应每日一图：免 Key、国内可直连（每日一张 UHD 风景）
        "bing" => {
            let opts = bing::BingOpts {
                mkt: if req.order.trim().is_empty() {
                    "zh-CN".into()
                } else {
                    req.order.trim().to_string()
                },
                pages: if pages == 0 { 1 } else { pages },
                limit,
                // 让“分辨率”筛选复用：选 1080 就下 1920x1080，其余按 UHD
                uhd: !req.resolution.contains("1920"),
            };
            bing::collect(client, &opts)
        }
        // Mixkit 免费视频素材（动态壁纸），免 Key
        "mixkit" | "live" => {
            let height = match req.size.trim() {
                "720" => 720,
                "360" => 360,
                _ => 1080,
            };
            let opts = mixkit::MixkitOpts {
                query: req.query.trim().to_string(),
                category: if req.image_type.trim().is_empty() {
                    "nature".into()
                } else {
                    req.image_type.trim().to_string()
                },
                pages: if pages == 0 { 1 } else { pages },
                limit,
                height,
            };
            mixkit::collect(client, &opts)
        }
        "konachan" => {
            let opts = booru::BooruOpts {
                source: "konachan".into(),
                host: if req.safe {
                    booru::KONACHAN_SAFE_HOST.to_string()
                } else {
                    booru::KONACHAN_HOST.to_string()
                },
                query: query.clone(),
                rating: nonempty(&req.rating).unwrap_or_else(|| "safe".into()),
                pages,
                limit,
            };
            booru::collect(client, &opts)
        }
        "yande" | "yandere" | "yande.re" => {
            let opts = booru::BooruOpts {
                source: "yande".into(),
                host: booru::YANDE_HOST.to_string(),
                query: query.clone(),
                rating: nonempty(&req.rating).unwrap_or_else(|| "safe".into()),
                pages,
                limit,
            };
            booru::collect(client, &opts)
        }
        other => bail!(
            "未知来源：{other}。支持的来源：wallhaven, abyss, backiee, unsplash, pexels, pixabay, simpledesktops, desktopography, interfacelift, konachan, yande, bing, mixkit"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_source() {
        let client = crate::http::build_client().unwrap();
        let req = SearchRequest {
            source: "nope".into(),
            limit: 5,
            ..Default::default()
        };
        let err = search_sync(&client, &req).unwrap_err();
        assert!(err.to_string().contains("未知来源"));
    }

    #[test]
    fn unsplash_missing_key_hint() {
        let client = crate::http::build_client().unwrap();
        // 只测试为空时直接报错（如果本机环境变量恰好设置了 key，则跳过断言）
        if env::var("UNSPLASH_ACCESS_KEY").is_err() {
            let req = SearchRequest {
                source: "unsplash".into(),
                query: "sky".into(),
                limit: 5,
                ..Default::default()
            };
            let err = search_sync(&client, &req).unwrap_err();
            assert!(err.to_string().contains("Access Key"));
        }
    }
}