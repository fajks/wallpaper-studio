# 壁纸工坊 · Wallpaper Studio（wallpaper-dl v0.6.1）

用 **Rust** 写的批量壁纸／动态壁纸下载器：默认打开**原生桌面窗口**（eframe / egui + OpenGL 自绘，没有 WebView、没有本地 HTTP 服务、没有浏览器内核），exe 就是唯一进程；也能用命令行按子命令批量下载。

> 可执行文件在 `bin/`：
> - Windows：`bin/wallpaper-dl-windows-x64.exe`（单文件免安装，需要支持 OpenGL 的显卡驱动）
> - Linux：`bin/wallpaper-dl-linux-x64`

## v0.6.1 改了什么（预览缓存 + 代理真修复 + 小白试用又抓出的 bug）

| 你提的问题 | 改法 | 怎么验证的 |
| --- | --- | --- |
| 预览留下的临时文件之后怎么办 | 新增 `src/preview_cache.rs`：预览 mp4 不再丢系统临时目录，改存 `<下载文件夹>/.preview-cache/`（仍在你的磁盘、不占 C 盘）；**3 天未用或总量超 600 MB 自动清理**，启动时清一次、预览前后各收一次；先写 `.part` 再改名，失败不留半截文件；旧版遗留在系统临时目录的文件启动时一并删除 | 5 个单元测试（文件名稳定/统计清空/按时间清理/按容量最旧优先/目录不存在不报错）+ 实机走通一遍 |
| 预览弹层看不出文件在哪、也没法处置 | 预览成功后显示「缓存文件：完整路径（大小）」，旁边两个按钮：**保留到下载文件夹**（挪成和直接下载同名的正式文件，本地库立刻可见；已有同名文件绝不覆盖）、**删除临时文件**；再次点「预览播放」会直接复用缓存秒开（提示「复用上次缓存的预览」） | 实机：预览播放 → 缓存落到 `.preview-cache/preview-mixkit-2213.mp4`（4.6 MB，经代理下载）→ 点「保留到下载文件夹」→ 文件变成 `mixkit_2213_waterfall-in-forest.mp4`、缓存目录清空、toast 报完整路径 |
| 设置里能看到 / 清理预览缓存吗 | 设置弹层加「预览缓存」卡片：显示「空 / N 个文件 · 大小」+ **打开文件夹** + **清空**（清空后 toast 报释放了多少 MB） | 实机：放假文件 3.0 MB → 卡片显示「1 个文件 · 3.0 MB」→ 点清空 → toast「已清空预览缓存，释放 3.0 MB」，目录清空 |
| 代理怎么用不了（一）：搜索走了代理，缩略图/预览还是直连 | 缩略图线程与大图预览线程原来写死直连、完全不用代理 → 现在都按当前代理建客户端，代理改了自动重建；Mixkit 这类站的封面图也会经代理加载 | 实机：代理设成带日志的本地 `127.0.0.1:7891` → 选 Mixkit → 代理日志出现 `CONNECT assets.mixkit.co:443`，16 张缩略图照常显示；预览播放同样经代理下载到 4.6 MB |
| 代理怎么用不了（二）：填 `127.0.0.1:7890` 提示代理地址无效 | `http.rs` 新增 `normalize_proxy`：不写协议默认 `http://`，`socks5://` / `socks5h://` 保留；reqwest 打开 `socks` 特性（原来 sock5 代理根本不可用）；下载引擎也统一走这个规范化 | 新增单测 `normalize_proxy_adds_default_scheme` + 实机保存 `127.0.0.1:7891` 生效 |
| 代理怎么用不了（三）：「自动检测」找不到可用代理 / 找到也用不了 | 每个本机候选端口依次试 `http` 与 `socks5` 两种协议；判定标准不再是「端口通」而是**真经代理访问 wallhaven / unsplash / backiee 任意一个拿到 HTTP 响应**；保存后若之前搜索失败会自动重搜；「检测连接」「测试 Key」也都走代理（原来写死直连，填了代理也把站点测成红点/误报 Key 不可用） | 实机：自动检测命中 7890 → toast「代理可用，已保存」，输入框自动填好，并自动重搜；通过代理访问 Backiee 正确显示 Cloudflare 403 卡片 |
| 代理怎么用不了（四）：需要代理的站没填代理时提示含糊 | 需要代理的来源有代理就**先走代理**（失败且开了自动回退再试直连）；没填代理时失败文案追加「提示：该站在国内通常需要代理，去设置点自动检测」 | 实机截图：错误卡片标题「连接这个站点超时了」+ 按钮「重试 / 去设置代理 / 换个国内直连的来源 / 去发现页找灵感」 |
| 错误卡片把网络超时说成「要填 API Key」 | 错误分类只匹配正文第一段（`提示：` 之前），新增网络类判断，网络类错误给「去设置代理」按钮 | 实机：Wallhaven 超时不再出现 API Key 引导 |
| 改了代理地址，状态还显示旧的「可用：xxx」 | 输入框一旦改动立刻把检测状态重置为「未检测」 | 实机：改成 7891 后显示「未检测」 |
| 设置弹窗矮屏幕上「保存」按钮点不到 | 弹层固定为屏幕高度（上限 960）+ 内容区纵向滚动，「取消 / 保存」永远露在底部 | 实机 1320×860：内容滚动、底部按钮可见、保存成功 |
| 弹层关掉再打开会整屏变暗、内容被遮罩盖住 | 根因：遮罩 `Area` 与 `Window` 同为 `Order::Middle`，点遮罩关闭后两者的相对层级被 egui 调换；把预览 / 选文件夹 / 设置三个弹窗都提到 `Order::Foreground` | 实机：点遮罩关闭 → 重开，弹层仍亮在最上层（像素级确认底层变暗、弹层未变暗） |
| 预览弹层淡入动画是假的 | 原 `animate_value_with_time` 目标恒为 1.0 永远不产生动画；改成记录打开时刻做 180ms smoothstep 淡入，并主动请求重绘 | 代码检查 + 实机打开弹层正常显示 |
| 点右上角圆圈选多张，前一张被取消 | 勾选圈按「复选框」直觉：点一下加入、再点移出，**永远不影响已选的其他图**；点卡片本体才是不按修饰键的单选；底栏提示写明「点右上角⭕可多选 · Ctrl 多选 / Shift 连选 · 空白处拖动框选」 | 实机：连点三张卡片的⭕ → 3 项已选；点卡片本体+Shift 点另一张 → toast「已选中连续 3 张（共 3 张）」；空白处拖框 → 「框选加入 2 张（共 2 张）」；换来源后 2 项仍在篮子里 |
| 下载结束浮层挡住本地库右上角操作 | 切到「本地库」时若下载已结束自动收起该浮层（还在下载则保留） | 实机：结束 3/3 后进本地库，浮层自动消失、库页按钮全部可见；删除弹窗「保留/永久删除」正常，永久删除后列表变 8 个文件并 toast「已删除 1 个文件」 |
| 克隆仓库后没有字体没法编译 | 新增 `build.rs`：字体缺失时用 `curl`（Windows 用 PowerShell）从 Noto 官方仓库下载并做 SHA-256 校验，失败给出明确地址；字体本体不进仓库 | 实机：移走字体后 `cargo build` 自动下载、哈希与原文件一致 |

测试口径：`cargo test` = **74 个单元测试 + 2 个集成测试** 全绿；`cargo check --all-targets` 无告警。


## v0.6.0 改了什么（上一版）

| 你提的问题 | 改法 | 怎么验证的 |
| --- | --- | --- |
| 动态壁纸预览不了 | 预览弹层里加「预览播放」：把这段 mp4 下到系统临时目录，下完自动用系统播放器打开；带真实百分比进度，失败会写清原因（403 会提示开代理） | 代码走的是与下载完全相同的 HTTP 客户端；egui 不做视频解码，所以不吹「内嵌播放」 |
| 需要代理的站太多，还要我自己配 | 「设置与 API Key」里加代理区块：填地址、**自动检测**本机常见端口（7890/7897/10809/10808/1080/8889/2080/8080/7891/6152，端口通不算，必须真访问通 wallhaven 才算可用）、**测试**、**直连失败自动改用代理**（默认开） | 搜索线程里先直连、失败再走代理各跑一次；下载引擎也接同一个代理 |
| 筛选词看不懂 | 全部英文标签做中文映射（cyberpunk→赛博朋克、landscape→风景…），请求仍发英文 slug | 单元逻辑 + 界面标签 |
| 来源太多、不知道该看哪类 | 侧栏顶部分类：全部 / 图片 / 动态 / 素材，分组计数跟着变 | 侧栏过滤是纯本地筛选 |
| 免代理的站太少 | 新增 **Picjumbo**（免 Key、国内直连、按中文标签逛分类、原图 5376×3584 级别）与 **Picsum 图库**（免 Key、国内直连、Unsplash 精选、5000×3333 原图）；来源从 13 → 15 | 真实联网：picjumbo 分类下载 8.7 MB / 14 MB 原图，Picsum 下到 5000×3333 的 jpg，**都是原始分辨率，不是缩略图**（用 PIL 读回了尺寸） |

## v0.5.0 改了什么（上一版）

| 问题 | 改法 | 验证方式 |
| --- | --- | --- |
| 下载进度条半天不动、没有速度/剩余时间/取消 | 新写 `src/downloader.rs`：流式写 `*.part`、按字节算进度、180ms 节流上报速度与 ETA、逐项「取消」和「全部取消」、「重试失败项」、`Range` 断点续传 | 实测 8 张必应 4K 图 28.0 MB，面板显示 8/8、逐条体积、结束摘要 |
| 只能下载，下载完没法管理 | 新增「本地库」：缩略图、大小、时间、排序、全选、预览、复制路径、定位文件、删除（二次确认）、清理 `.part` 残留 | 实测 8 个文件全部列出、缩略图加载、删除弹窗与「保留/永久删除」 |
| 批量下载不能选 | 点卡片勾选、`Shift` 选一段、`Ctrl` 单选切换、**空白处按住鼠标拉框**（橡皮筋框选） | 实测框选一次加入 8 张，底栏「8 项已选」 |
| 换个页面/换个来源选择就没了 | 选择篮（`basket`）按任务存，换页、换来源、重新搜索都不清空，底栏显示「来自 N 个来源」 | 代码层面统一改到 `basket`，翻页不清空 |
| 没有动态壁纸 | 新增 Mixkit 视频源（免 Key）：720p / 1080p 可选、卡片紫色「动」胶囊、预览里写明「动态壁纸 · 下载后可用播放器或 Wallpaper Engine 打开」 | 实测 16 条 720p 视频列表；下载 42.7 MB 与 178.5 MB 两个 mp4 成功 |
| 不知道 Key 去哪申请、填了不知道对不对 | Key 面板每行都有「申请页」直链 + 一句该点哪里；「测试全部已填 Key」会真的各发一次最小请求验证 | 面板已实测打开；测试请求会回吐成功/失败状态 |
| 需要梯子的站太多 | 新增**必应每日一图**（国内直连、免 Key、UHD 3840×2160）与 **Mixkit**（免 Key），直连分组从 3 个变 5 个 | 必应 8 张全部下载成功（3.4–3.8 MB/张） |
| 下载失败静默删文件、错误看不懂 | 失败保留 `.part` 可续传；超时/DNS/TLS/连接重置翻译成中文人话 | 5 个下载器单测（含「取消后 .part 仍在」的本地假服务器测试） |
| 纯中文标题生成不出文件名 | 用 `fnv1a` 短哈希兜底：`wallhaven_abc123_t-1a2b3c.jpg` | 单元测试覆盖 |
| 点「删除」被整行点击吞掉 | 行点击区域让给右侧按钮（`body_rect` 不含操作区） | 实测点「删除」弹出确认框 |

另外修掉的两处：本地库空文件夹时每一帧都重扫磁盘（空状态提示永远不显示）；在本地库/设置页点左侧来源没有任何反应（现在一律回到发现页并加载该站内容）。

## 支持的 15 个来源（左侧栏按国内网络经验分组，可点「检测连接」实测）

| 来源 | 子命令 | 常见网络分组 | Key |
| --- | --- | --- | --- |
| 必应每日一图（Bing） | `bing` | 国内一般直连 | 不需要（免 Key，UHD 3840×2160） |
| Picjumbo（素材/图库） | `picjumbo [分类]` | 国内一般直连 | 不需要（免 Key，按分类浏览，原图 5000px 级） |
| Picsum 图库（Unsplash 精选） | `picsum` | 国内一般直连 | 不需要（免 Key，不支持关键词，原图 5000×3333） |
| Mixkit 动态壁纸 | `mixkit` / `live` | 国内一般直连 | 不需要（mp4，可选 720p/1080p） |
| Wallpaper Abyss（Alpha Coders） | `abyss` | 国内一般直连 | 可选（不填只看评分前 30） |
| Pexels | `pexels` | 国内一般直连 | 需要（免费） |
| Pixabay | `pixabay` | 国内一般直连 | 需要（免费） |
| Wallhaven | `wallhaven` | 通常需要代理 | 可选（Sketchy/NSFW 才需要） |
| Backiee | `backiee` | 通常需要代理（Cloudflare 会拦非浏览器请求） | 不需要（网页解析） |
| Unsplash | `unsplash` | 通常需要代理 | 需要（免费） |
| Simple Desktops | `simple-desktops` | 通常需要代理 | 不需要 |
| Desktopography | `desktopography` | 通常需要代理 | 不需要 |
| InterfaceLIFT | `interfacelift` | 通常需要代理 | 不需要（可选目标分辨率） |
| Konachan | `konachan` | 通常需要代理 | 不需要（Booru JSON，默认 SFW） |
| Yande.re | `yande` | 通常需要代理 | 不需要（Booru JSON，默认 SFW） |

> 需求里的 “shturl.c” 查证后无 DNS 记录、也不是壁纸站，按 **Yande.re** 处理。

> 明确**没接**的站（都试过，失败原因写在这里，避免你以为是漏了）：彼岸图网 `pic.netbian.com`（405 + JS 反爬挑战）、致美化 `zhutix.com`（原图入口需 Referer，详情页只有 800×450 banner）、`api.zzzmh.cn` 与 `wallspic.com`（本机 TLS 握手失败）、MotionBGs（Cloudflare htmx）、MoeWalls（mp4 藏在加密 `data-url` + admin-ajax，未逆向成功）。

## 界面速览

苹果 / macOS 深色观感（#161617 底、#1C1C1E 面板、#2C2C2E 卡片、#0A84FF 强调蓝），全部 OpenGL 自绘：

- **左栏**：发现 / 下载任务（带已选数量）/ 本地库 / 设置与 API Key；来源按「国内一般直连 / 通常需要代理」分组，每项带徽标、Key 标记、视频标「动」、以及实测状态点（绿=可连通，黄=有响应但拒绝匿名，红=超时）
- **发现页**：当前站点热门、随机灵感、按主题排列的灵感标签（点标签自动切站并搜索）
- **结果区**：精选轮播（6 秒自动换，「下载这张 / 选中 / 查看原页」）+ 卡片网格；卡片右上角常驻选择圆圈，悬停浮出「预览」和单张下载
- **框选**：在空白处按住鼠标拖一个矩形，碰到谁就选谁；`Shift` 点选一段、`Ctrl` 单选切换
- **底部 Dock**：下载路径（可直接编辑、内置文件夹选择器）+ 已选数量 + 清空 + 并发（2/4/6/8）+「下载所选」
- **右上角任务面板**：总进度、已传/总量、实时速度、剩余时间、已用时；逐条进度 + 单条取消；「全部取消 / 重试失败项 / 打开本地库 / 打开文件夹」
- **本地库**：排序（最新/最大/名称）、全选、逐条预览/复制路径/定位/删除、清理 `.part`、打开文件夹
- **Key 面板**：5 行密码框 + 申请页直链 + 真实测试
- 快捷键：`/` 聚焦搜索、`Ctrl+Enter` 搜索、`Ctrl+A` 全选当前结果、`Esc` 依次关闭弹层

配置在 `~/.wallpaper-dl.json`（Windows：`C:\Users\<你>\.wallpaper-dl.json`），记住上次来源、数量、保存目录、并发、Key。默认下载到 `Pictures/wallpaper-dl`，**可在底栏改成任意目录（比如 D/E 盘）**。

## 命令行

全局参数 `-o/--out`、`-n/--limit`、`-p/--pages`、`-j/--concurrency`、`--dry-run` 通用。

```bash
# 必应每日一图：8 天，UHD 原图，免 Key 国内直连
wallpaper-dl bing -n 8 -o bing

# Mixkit 动态壁纸：720p
wallpaper-dl mixkit --category nature -n 8 -o live

# Wallhaven：4K 以上赛博朋克城市
wallpaper-dl wallhaven -q "cyberpunk city" --atleast 3840x2160 -n 20 -o wallhaven

# 需要免费 Key 的三个
wallpaper-dl unsplash -q "mountain night" --orientation landscape -n 30 -o unsplash --api-key KEY
wallpaper-dl pexels   -q "forest" -n 30 -o pexels --api-key KEY
wallpaper-dl pixabay  -q "sunset" --min-width 3840 -n 30 -o pixabay --api-key KEY

# 网页解析、免 Key
wallpaper-dl abyss -n 24 -o abyss
wallpaper-dl interfacelift --resolution 2560x1600 --sort downloads -n 20 -o interfacelift
wallpaper-dl konachan -q "landscape sky" -n 20 -o konachan
```

通用行为：并行下载、失败重试（3 次，指数退避）、`.part` 完成后原子改名、按「来源 + 站点 ID」去重、校验响应类型（被拦返回的 HTML 不会被当成图片存下来）、`--dry-run` 只列链接。

## 构建

```bash
cargo build --release          # Linux/macOS: target/release/wallpaper-dl；Windows: target\release\wallpaper-dl.exe
cargo test                     # 74 个单元测试 + 2 个集成测试
```

内嵌 Noto Sans SC（SIL OFL 1.1，`assets/fonts/`），中文界面不依赖系统字体。字体文件较大没有放进仓库，`build.rs` 会在首次 `cargo build` / `cargo run` 时自动下载到 `assets/fonts/` 并校验 SHA-256（需要联网；也可以按报错里给的地址手动下载放进去）。

## 继续加渠道（素材 / 音频 / 视频…）

「界面外壳」和「下载源」是分开的，加渠道不用动 UI，约定都在 `src/extensions.rs`（带中文注释）：

```rust
pub enum MediaKind { Image, Material, Audio, Video }   // 渠道类型
pub enum CnAccess { Direct, Proxy }                    // 国内网络分组

pub trait BatchSource: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn media_kind(&self) -> MediaKind;
    fn search(&self, req: &SearchRequest) -> Result<Vec<DownloadTask>>;
}
```

步骤：① 新建模块实现 `BatchSource`（把结果塞进 `DownloadTask`，填直链 / 扩展名 / 标题 / referer，就能直接复用现有下载队列、断点续传、去重）；② 在 `BatchRegistry::with_builtin_sources()` 里 `register(...)`，并在 GUI 的 `SOURCES` 加一项（`media: MediaKind::Video` 会自动打「动」标）；③ 需要新筛选条件就在 `FilterState` / `SearchRequest` 加字段，再在 `ui_filter_panel` 加控件。

内置视频源已经有适配器 `BuiltinVideoSource`（Mixkit 就是用它挂上去的），加音频/素材站照这个抄即可。

## 说明与限制

- 桌面界面与 CLI 共用同一套 Rust 模块；Key 只存本机 `~/.wallpaper-dl.json`，不上传任何服务器。
- 站点结构随时可能变；Unsplash / Pexels / Pixabay 必须用自己申请的免费 Key。
- 网络连通性取决于你的线路：分组只是常见经验，点「检测连接」测你本机的真实可达性（只探测根域名，不代表 API 一定返回数据）。
- Backiee 被 Cloudflare 拦截时会返回 403，这是站点侧防护，不是程序 bug；有浏览器 Cookie 时可 `--cookie "cf_clearance=..."`。
- 动态壁纸：可「预览播放」（下到 `<下载文件夹>/.preview-cache/` 再交给系统播放器，3 天未用或超 600 MB 自动清理；预览完可「保留到下载文件夹」或「删除临时文件」）与下载 mp4；**不负责替换桌面**，想真当壁纸请交给 Wallpaper Engine 或系统播放器。egui 不做视频解码，硬塞解码器会让安装包大几十 MB，所以没做内嵌播放。
- 代理：程序只连你填的本地代理端口（http / socks5 均可，只填 `127.0.0.1:7890` 也行，不写协议默认 `http://`），不自带任何翻墙节点；「自动检测」只扫本机常见端口，端口通不算、必须真经代理访问通 wallhaven / unsplash / backiee 之一才算可用。搜索、缩略图、大图预览、视频预览、下载、连通检测、Key 测试全部走同一个代理设置。
- Picjumbo 的站内搜索（`/?s=`）会 302 到 `/search/<词>`，而那条路径被 Cloudflare 403，所以这个来源走的是**分类页**（森林/山景/城市/咖啡…），标签是中文的。
- 免 Key 但走原站的边界：Pexels / Pixabay / Unsplash 的网页被 Cloudflare 硬拦（实测 403/401），免 Key 抓网页拿不到图，只能申请免费 Key——这不是程序偷懒，是站点侧策略。
- 云主机验证范围：必应、Mixkit 两个免 Key 源的真实联网下载；其余源只能验证解析逻辑（单测）与你的本机连通性，不保证在你的网络上一定成功。