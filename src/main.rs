use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

use wallpaper_dl::{
    abyss, backiee, bing, booru, desktopography, gui, http, interfacelift, mixkit, pexels, picjumbo,
    picsum, pixabay, simpledesktops, unsplash, wallhaven,
};

#[derive(Parser, Debug)]
#[command(
    name = "wallpaper-dl",
    version,
    about = "壁纸工坊：13 个壁纸源的批量下载器（原生桌面界面 + 命令行）",
    long_about = "壁纸工坊（wallpaper-dl）\n\
                  · 不带任何子命令直接运行：打开原生桌面界面（Rust + egui 直接渲染，不是浏览器套壳）\n\
                  · 带子命令运行：命令行批量下载\n\n\
                  支持的来源：bing（必应每日一图） / mixkit（动态壁纸） / wallhaven / abyss（Wallpaper Abyss）\n\
                  / backiee / unsplash / pexels / pixabay / simpledesktops / desktopography\n\
                  / interfacelift / konachan / yande（Yande.re） / picjumbo（免 Key 图库）\n\
                  / picsum（免 Key，Unsplash 精选）\n\n\
                  已下载过的条目（按 来源+ID 判断）会自动跳过。"
)]
struct Cli {
    #[command(flatten)]
    common: CommonOpts,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Args, Debug, Clone)]
struct CommonOpts {
    /// 壁纸保存目录（不存在会自动创建）
    #[arg(short, long, global = true, default_value = "wallpapers", value_name = "DIR")]
    out: PathBuf,

    /// 最多收集多少张壁纸；0 表示不限制（需配合 --pages）
    #[arg(short = 'n', long, global = true, default_value_t = 20, value_name = "N")]
    limit: usize,

    /// 最多抓取多少个列表页；0 表示自动（抓够 --limit 为止）
    #[arg(short, long, global = true, default_value_t = 0, value_name = "N")]
    pages: usize,

    /// 并发下载线程数
    #[arg(short = 'j', long, global = true, default_value_t = 4, value_name = "N")]
    concurrency: usize,

    /// 只列出将要下载的条目和直链，不实际下载
    #[arg(long, global = true)]
    dry_run: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// 必应每日一图（国内直连、免 Key，默认 UHD 3840×2160）
    Bing(BingArgs),
    /// Mixkit 动态壁纸（免 Key，下载 mp4）
    #[command(alias = "live")]
    Mixkit(MixkitArgs),
    /// Picjumbo 免费图库（免 Key，国内直连，支持关键词）
    Picjumbo(PicjumboArgs),
    /// Picsum 图库（免 Key，国内直连，Unsplash 精选，不支持关键词）
    Picsum(PicsumArgs),
    /// Wallhaven（官方 API：标签/分类/分辨率/颜色筛选最全）
    Wallhaven(WallhavenArgs),
    /// Wallpaper Abyss（Alpha Coders API 4.0）
    #[command(alias = "alphacoders")]
    Abyss(AbyssArgs),
    /// Backiee（解析网页列表页与详情页，无需 API key）
    Backiee(BackieeArgs),
    /// Unsplash（官方 API，需要免费 Access Key）
    Unsplash(UnsplashArgs),
    /// Pexels（官方 API，需要免费 API Key）
    Pexels(PexelsArgs),
    /// Pixabay（官方 API，需要免费 API Key）
    Pixabay(PixabayArgs),
    /// Simple Desktops（网页解析，免 key）
    #[command(alias = "simple")]
    SimpleDesktops(SimpleDesktopsArgs),
    /// Desktopography（网页解析，免 key）
    Desktopography(DesktopographyArgs),
    /// InterfaceLIFT（网页解析，免 key，可选分辨率）
    Interfacelift(InterfaceLiftArgs),
    /// Konachan（Booru JSON API，默认仅 SFW）
    Konachan(KonachanArgs),
    /// Yande.re（Booru JSON API，默认仅 SFW）
    #[command(alias = "yandere")]
    Yande(YandeArgs),
}

#[derive(Args, Debug)]
struct BingArgs {
    /// 市场，如 zh-CN / en-US
    #[arg(long, default_value = "zh-CN")]
    mkt: String,
    /// 只要 1920x1080，不下载 UHD 原图
    #[arg(long)]
    hd: bool,
}

#[derive(Args, Debug)]
struct PicjumboArgs {
    /// 关键词，如 forest / desk / coffee（留空则浏览壁纸分类）
    query: Option<String>,
}

#[derive(Args, Debug)]
struct PicsumArgs;

#[derive(Args, Debug)]
struct MixkitArgs {
    /// 关键词（为空则按分类浏览）
    #[arg(short, long)]
    query: Option<String>,
    /// 分类 slug：nature / city / abstract / sea / sky / night / sunset / rain / space / forest
    #[arg(long, default_value = "nature")]
    category: String,
    /// 清晰度：720 / 1080
    #[arg(long, default_value = "720")]
    height: u32,
}

#[derive(Args, Debug)]
struct WallhavenArgs {
    /// 搜索关键词，例如 "cyberpunk city"；留空则按最新上传浏览
    #[arg(short, long)]
    query: Option<String>,
    /// 排序：relevance / date_added / views / favorites / toplist / random
    #[arg(long)]
    sorting: Option<String>,
    /// 排序方向：desc / asc
    #[arg(long, default_value = "desc")]
    order: String,
    /// 内容分级：sfw / sketchy / nsfw（sketchy、nsfw 需要 Wallhaven API key）
    #[arg(long, default_value = "sfw")]
    purity: String,
    /// 分类（逗号分隔或多次指定）：general,anime,people
    #[arg(long, value_delimiter = ',', default_value = "general,anime,people")]
    categories: Vec<String>,
    /// 最低分辨率，例如 3840x2160
    #[arg(long, value_name = "WxH")]
    atleast: Option<String>,
    /// 精确分辨率列表（逗号分隔）
    #[arg(long, value_name = "WxH,...")]
    resolutions: Option<String>,
    /// 宽高比列表（逗号分隔），例如 16x9,16x10
    #[arg(long, value_name = "R,...")]
    ratios: Option<String>,
    /// 颜色筛选（6 位十六进制）
    #[arg(long)]
    colors: Option<String>,
    /// toplist 排序的时间范围：1d / 3d / 1w / 1mo / 3mo / 6mo / 1y
    #[arg(long, value_name = "RANGE")]
    top_range: Option<String>,
    /// Wallhaven API key（也可用环境变量 WALLHAVEN_API_KEY；仅 sketchy/nsfw 必需）
    #[arg(long, env = "WALLHAVEN_API_KEY", hide_env_values = true)]
    api_key: Option<String>,
}

#[derive(Args, Debug)]
struct AbyssArgs {
    /// 搜索关键词（需要 Alpha Coders API key）
    #[arg(short, long)]
    query: Option<String>,
    /// 按标签 ID 浏览
    #[arg(long)]
    tag_id: Option<u64>,
    /// 排序：highest_rated / newest
    #[arg(long, default_value = "highest_rated")]
    sort: String,
    /// 分辨率筛选：宽度（需同时提供 --height）
    #[arg(long)]
    width: Option<u32>,
    /// 分辨率筛选：高度（需同时提供 --width）
    #[arg(long)]
    height: Option<u32>,
    /// 分辨率比较方式：min / equal / max
    #[arg(long, default_value = "min")]
    operator: String,
    /// Alpha Coders API key（也可用环境变量 ALPHACODERS_KEY）
    #[arg(long, env = "ALPHACODERS_KEY", hide_env_values = true)]
    api_key: Option<String>,
}

#[derive(Args, Debug)]
struct BackieeArgs {
    /// 搜索关键词，例如 "space"
    #[arg(short, long)]
    query: Option<String>,
    /// 分类 slug，例如 city / nature / space / anime
    #[arg(long)]
    category: Option<String>,
    /// 直接指定列表页地址
    #[arg(long, value_name = "URL")]
    url: Option<String>,
    /// 浏览器 Cookie（Cloudflare 验证拦截时需要，也可用环境变量 BACKIEE_COOKIE）
    #[arg(long, env = "BACKIEE_COOKIE", hide_env_values = true)]
    cookie: Option<String>,
}

#[derive(Args, Debug)]
struct UnsplashArgs {
    /// 搜索关键词；留空浏览最新
    #[arg(short, long)]
    query: Option<String>,
    /// 方向：landscape / portrait / squarish
    #[arg(long, default_value = "")]
    orientation: String,
    /// 排序：relevant / latest（搜索时生效）
    #[arg(long, default_value = "relevant")]
    order_by: String,
    /// 传给 raw 链接的最大宽度（例如 3840）；不填用 full 原始 JPG
    #[arg(long)]
    width: Option<u32>,
    /// Unsplash Access Key（也可用环境变量 UNSPLASH_ACCESS_KEY）
    #[arg(long, env = "UNSPLASH_ACCESS_KEY", hide_env_values = true)]
    api_key: String,
}

#[derive(Args, Debug)]
struct PexelsArgs {
    /// 搜索关键词；留空浏览精选（curated）
    #[arg(short, long)]
    query: Option<String>,
    /// 方向：landscape / portrait / square
    #[arg(long, default_value = "")]
    orientation: String,
    /// 尺寸：large / medium / small
    #[arg(long, default_value = "")]
    size: String,
    /// Pexels API Key（也可用环境变量 PEXELS_API_KEY）
    #[arg(long, env = "PEXELS_API_KEY", hide_env_values = true)]
    api_key: String,
}

#[derive(Args, Debug)]
struct PixabayArgs {
    /// 搜索关键词
    #[arg(short, long)]
    query: Option<String>,
    /// 方向：horizontal / vertical
    #[arg(long, default_value = "")]
    orientation: String,
    /// 类型：photo / illustration / vector
    #[arg(long, default_value = "photo")]
    image_type: String,
    /// 最小宽度
    #[arg(long)]
    min_width: Option<u32>,
    /// 最小高度
    #[arg(long)]
    min_height: Option<u32>,
    /// 排序：popular / latest
    #[arg(long, default_value = "popular")]
    order: String,
    /// Pixabay API key（也可用环境变量 PIXABAY_API_KEY）
    #[arg(long, env = "PIXABAY_API_KEY", hide_env_values = true)]
    api_key: String,
}

#[derive(Args, Debug)]
struct SimpleDesktopsArgs {
    /// 自定义列表入口（默认 https://simpledesktops.com/browse/）
    #[arg(long, value_name = "URL")]
    url: Option<String>,
}

#[derive(Args, Debug)]
struct DesktopographyArgs {
    /// 自定义起点 URL（列表页或单个作品详情页）
    #[arg(long, value_name = "URL")]
    url: Option<String>,
}

#[derive(Args, Debug)]
struct InterfaceLiftArgs {
    /// 目标分辨率，如 2560x1600 / 1920x1080 / 3840x2160
    #[arg(long, default_value = "2560x1600")]
    resolution: String,
    /// 排序：date / downloads / rating
    #[arg(long, default_value = "date")]
    sort: String,
    /// 自定义列表入口
    #[arg(long, value_name = "URL")]
    url: Option<String>,
}

#[derive(Args, Debug)]
struct KonachanArgs {
    /// 标签，例如 "landscape sky"；默认追加 rating:safe
    #[arg(short, long)]
    query: Option<String>,
    /// 分级：safe / questionable / explicit / all
    #[arg(long, default_value = "safe")]
    rating: String,
    /// 使用 konachan.net 安全镜像
    #[arg(long)]
    safe: bool,
}

#[derive(Args, Debug)]
struct YandeArgs {
    /// 标签，例如 "scenery original"；默认追加 rating:safe
    #[arg(short, long)]
    query: Option<String>,
    /// 分级：safe / questionable / explicit / all
    #[arg(long, default_value = "safe")]
    rating: String,
}

#[cfg(target_os = "windows")]
fn hide_console_if_alone() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(lpdw_process_list: *mut u32, dw_process_count: u32) -> u32;
        fn GetConsoleWindow() -> *mut core::ffi::c_void;
        fn ShowWindow(hwnd: *mut core::ffi::c_void, n_cmd_show: i32) -> i32;
    }
    unsafe {
        let mut pids = [0u32; 4];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), 4);
        // 控制台只属于本进程（通常是从资源管理器双击启动）：隐藏控制台窗口
        if count == 1 {
            let hwnd = GetConsoleWindow();
            if !hwnd.is_null() {
                ShowWindow(hwnd, 0);
            }
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let common = cli.common.clone();

    let result: Result<()> = (|| {
        let Some(cmd) = cli.command else {
            #[cfg(target_os = "windows")]
            hide_console_if_alone();
            gui::run().map_err(|e| anyhow::anyhow!("启动桌面界面失败：{e}"))?;
            return Ok(());
        };
        let client = http::build_client()?;
        match cmd {
            Commands::Wallhaven(a) => {
                let opts = wallhaven::WallhavenOpts {
                    query: a.query,
                    sorting: a.sorting,
                    order: a.order,
                    purity: a.purity,
                    categories: a.categories,
                    atleast: a.atleast,
                    resolutions: a.resolutions,
                    ratios: a.ratios,
                    colors: a.colors,
                    top_range: a.top_range,
                    api_key: a.api_key,
                    limit: common.limit,
                    pages: common.pages,
                };
                wallhaven::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Abyss(a) => {
                let opts = abyss::AbyssOpts {
                    query: a.query,
                    tag_id: a.tag_id,
                    sort: a.sort,
                    width: a.width,
                    height: a.height,
                    operator: a.operator,
                    api_key: a.api_key,
                    limit: common.limit,
                    pages: common.pages,
                };
                abyss::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Backiee(a) => {
                let opts = backiee::BackieeOpts {
                    query: a.query,
                    category: a.category,
                    url: a.url,
                    cookie: a.cookie,
                    limit: common.limit,
                    pages: common.pages,
                };
                backiee::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Unsplash(a) => {
                let opts = unsplash::UnsplashOpts {
                    query: a.query,
                    orientation: a.orientation,
                    order_by: a.order_by,
                    width: a.width,
                    per_page: common.limit.clamp(1, 30),
                    pages: common.pages,
                    limit: common.limit,
                    api_key: a.api_key,
                };
                unsplash::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Pexels(a) => {
                let opts = pexels::PexelsOpts {
                    query: a.query,
                    orientation: a.orientation,
                    size: a.size,
                    per_page: common.limit.clamp(1, 80),
                    pages: common.pages,
                    limit: common.limit,
                    api_key: a.api_key,
                };
                pexels::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Pixabay(a) => {
                let opts = pixabay::PixabayOpts {
                    query: a.query,
                    orientation: a.orientation,
                    image_type: a.image_type,
                    min_width: a.min_width,
                    min_height: a.min_height,
                    order: a.order,
                    pages: common.pages,
                    limit: common.limit,
                    api_key: a.api_key,
                };
                pixabay::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Bing(a) => {
                let opts = bing::BingOpts {
                    mkt: a.mkt,
                    pages: common.pages.max(1),
                    limit: common.limit,
                    uhd: !a.hd,
                };
                bing::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Picjumbo(a) => {
                let opts = picjumbo::PicjumboOpts {
                    query: a.query.and_then(|q| {
                        let t = q.trim().to_string();
                        if t.is_empty() { None } else { Some(t) }
                    }),
                    limit: common.limit,
                    pages: common.pages.max(1),
                };
                let tasks = picjumbo::collect(&client, &opts)?;
                println!("Picjumbo：收集到 {} 张（原图直链）", tasks.len());
                http::download_all(&client, tasks, &common.out, common.concurrency, common.dry_run)
                    .map(|_| ())
            }
            Commands::Picsum(_) => {
                let tasks = picsum::collect(&client, common.limit, common.pages.max(1))?;
                println!("Picsum：收集到 {} 张（Unsplash 精选）", tasks.len());
                http::download_all(&client, tasks, &common.out, common.concurrency, common.dry_run)
                    .map(|_| ())
            }
            Commands::Mixkit(a) => {
                let opts = mixkit::MixkitOpts {
                    query: a.query.unwrap_or_default(),
                    category: a.category,
                    pages: common.pages.max(1),
                    limit: common.limit,
                    height: a.height,
                };
                mixkit::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::SimpleDesktops(a) => {
                let opts = simpledesktops::SimpleDesktopsOpts {
                    url: a.url,
                    pages: common.pages,
                    limit: common.limit,
                };
                simpledesktops::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Desktopography(a) => {
                let opts = desktopography::DesktopographyOpts {
                    url: a.url,
                    pages: common.pages,
                    limit: common.limit,
                };
                desktopography::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Interfacelift(a) => {
                let opts = interfacelift::InterfaceLiftOpts {
                    resolution: a.resolution,
                    sort: a.sort,
                    url: a.url,
                    pages: common.pages,
                    limit: common.limit,
                };
                interfacelift::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Konachan(a) => {
                let opts = booru::BooruOpts {
                    source: "konachan".into(),
                    host: if a.safe { booru::KONACHAN_SAFE_HOST } else { booru::KONACHAN_HOST }.to_string(),
                    query: a.query,
                    rating: a.rating,
                    pages: common.pages,
                    limit: common.limit,
                };
                booru::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
            Commands::Yande(a) => {
                let opts = booru::BooruOpts {
                    source: "yande".into(),
                    host: booru::YANDE_HOST.to_string(),
                    query: a.query,
                    rating: a.rating,
                    pages: common.pages,
                    limit: common.limit,
                };
                booru::run(&client, &opts, &common.out, common.concurrency, common.dry_run)
            }
        }
    })();

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("错误：{e:#}");
            ExitCode::FAILURE
        }
    }
}