//! 轻量 HTML 解析辅助（正则实现，足够应付壁纸站的列表页/详情页，不引入额外依赖）。

use std::sync::OnceLock;

use regex::Regex;

fn tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)<[^>]*>").unwrap())
}

fn anchor_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?is)<a\b([^>]*)>(.*?)</a>"#).unwrap())
}

fn href_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)href\s*=\s*["']([^"']+)["']"#).unwrap())
}

fn og_regexes() -> &'static (Regex, Regex) {
    static RE: OnceLock<(Regex, Regex)> = OnceLock::new();
    RE.get_or_init(|| {
        (
            Regex::new(r#"(?is)<meta[^>]+(?:property|name)\s*=\s*["']og:image["'][^>]*>"#).unwrap(),
            Regex::new(r#"(?i)content\s*=\s*["']([^"']+)["']"#).unwrap(),
        )
    })
}

/// 去掉 HTML 标签并压缩空白。
pub fn strip_tags(html: &str) -> String {
    let s = tag_regex().replace_all(html, " ");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 把相对 URL 解析成绝对 URL（只允许 http/https）。
pub fn absolute_url(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with("javascript:") || href.starts_with('#') || href.starts_with("data:") {
        return None;
    }
    let joined = match url::Url::parse(base) {
        Ok(b) => b.join(href).ok()?.to_string(),
        Err(_) => href.to_string(),
    };
    if joined.starts_with("http://") || joined.starts_with("https://") {
        Some(joined)
    } else {
        None
    }
}

/// 提取 `<meta property="og:image" content="...">`。
pub fn extract_og_image(html: &str) -> Option<String> {
    let (tag_re, content_re) = og_regexes();
    for m in tag_re.find_iter(html) {
        if let Some(c) = content_re.captures(m.as_str()) {
            let u = html_unescape(&c[1]);
            if u.starts_with("http://") || u.starts_with("https://") {
                return Some(u);
            }
        }
    }
    None
}

/// 在列表页中寻找“下一页”链接（rel=next 或文本为 Next / 下一页 / › / »）。
pub fn find_next_href(html: &str, base_url: &str) -> Option<String> {
    for cap in anchor_regex().captures_iter(html) {
        let attrs = &cap[1];
        let inner = strip_tags(&cap[2]).to_ascii_lowercase();
        let rel_next = attrs.to_ascii_lowercase().contains("rel=\"next\"")
            || attrs.to_ascii_lowercase().contains("rel='next'")
            || attrs.to_ascii_lowercase().contains("rel=next");
        let text_next = matches!(
            inner.as_str(),
            "next" | "next page" | "next »" | "next ›" | "下一页" | "下页" | "›" | "»" | ">" | "older posts" | "older"
        );
        if rel_next || text_next {
            if let Some(href) = href_regex().captures(attrs).map(|c| c[1].to_string()) {
                if let Some(abs) = absolute_url(base_url, &href) {
                    if abs != base_url {
                        return Some(abs);
                    }
                }
            }
        }
    }
    None
}

/// 简单的 HTML 实体反转义（常见几个）。
pub fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&#038;", "&")
        .replace("&#38;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// 把任意字符串清洗成适合做文件名/ID 的 slug（ASCII 字母数字与连字符）。
pub fn clean_slug(s: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// 从 URL 或文件名里解析 `1234x567` 形式的分辨率。
pub fn parse_dimensions(s: &str) -> Option<(u32, u32)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)(\d{3,5})\s*[x×]\s*(\d{3,5})").unwrap());
    let c = re.captures(s)?;
    let w: u32 = c[1].parse().ok()?;
    let h: u32 = c[2].parse().ok()?;
    if w >= 200 && h >= 200 {
        Some((w, h))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn og_image_variants() {
        let a = r#"<meta property="og:image" content="https://x.com/a.jpg" />"#;
        assert_eq!(extract_og_image(a).as_deref(), Some("https://x.com/a.jpg"));
        let b = r#"<meta content="https://x.com/b.png" property='og:image'>"#;
        assert_eq!(extract_og_image(b).as_deref(), Some("https://x.com/b.png"));
        assert!(extract_og_image("<html></html>").is_none());
    }

    #[test]
    fn next_page_detection() {
        let html = r#"<ul><li><a href="/browse/?page=3">Next</a></li></ul>"#;
        assert_eq!(
            find_next_href(html, "https://simpledesktops.com/browse/?page=2").as_deref(),
            Some("https://simpledesktops.com/browse/?page=3")
        );
        let html2 = r#"<a rel="next" href="https://example.com/page/2/">Older</a>"#;
        assert_eq!(
            find_next_href(html2, "https://example.com/page/1/").as_deref(),
            Some("https://example.com/page/2/")
        );
        let html3 = r#"<a href="/about">About</a>"#;
        assert!(find_next_href(html3, "https://example.com/").is_none());
    }

    #[test]
    fn dimensions_and_slug() {
        assert_eq!(parse_dimensions("photo_3840x2160.jpg"), Some((3840, 2160)));
        assert_eq!(parse_dimensions("2560×1440"), Some((2560, 1440)));
        assert_eq!(parse_dimensions("no size here"), None);
        assert_eq!(clean_slug("Preikestolen, Norway!", 40), "preikestolen-norway");
    }
}