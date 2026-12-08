use std::collections::HashSet;

use chrono::Utc;
use sha2::{Digest, Sha256};
use url::Url;

use crate::model::{Media, NormalizedItem};

#[derive(Debug, Clone)]
pub struct PreparedItem {
    pub item: NormalizedItem,
    pub canonical_url: Option<String>,
    pub dedupe_key: String,
}

/// Turn an adapter's raw item into the shape the store expects: sanitized
/// HTML, plain text, canonical URL, dedupe key, and bounded fields.
pub fn prepare(mut item: NormalizedItem, source_kind: &str) -> PreparedItem {
    item.title = clean_title(&item.title);
    item.author = item
        .author
        .map(|value| collapse_whitespace(&value))
        .filter(|value| !value.is_empty());
    item.author_url = item.author_url.filter(|value| is_http_url(value));
    item.url = item.url.filter(|value| is_http_url(value));
    item.language = item
        .language
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    item.content_warning = item
        .content_warning
        .map(|value| clean_title(&value))
        .filter(|value| !value.is_empty() && value != "(untitled)")
        .map(|value| truncate(value, 1000));

    let base = item
        .url
        .as_deref()
        .filter(|value| is_http_url(value))
        .map(ToOwned::to_owned);
    item.summary_html = item
        .summary_html
        .as_deref()
        .map(|html| sanitize_html(html, base.as_deref()))
        .filter(|html| !html.trim().is_empty());
    item.content_html = item
        .content_html
        .as_deref()
        .map(|html| sanitize_html(html, base.as_deref()))
        .filter(|html| !html.trim().is_empty());

    let fallback_text = item
        .content_html
        .as_deref()
        .or(item.summary_html.as_deref())
        .map(html_to_text);
    let raw_text = item.content_text.clone().or(fallback_text);
    item.content_text = raw_text
        .as_deref()
        .map(|text| truncate(collapse_whitespace_preserving_paragraphs(text), 200_000))
        .filter(|text| !text.is_empty());

    // Some feeds (notably Simon Willison and LWN) provide Markdown as the
    // item body. Feed-rs exposes it as text, so the reader would otherwise
    // show literal `**` and `[links][1]`. Prefer a real HTML summary when the
    // source supplied one, then render Markdown for text-only bodies.
    if item.content_html.is_none() {
        let summary_is_html = item
            .summary_html
            .as_deref()
            .map(|summary| summary.contains('<'))
            .unwrap_or(false);
        if summary_is_html {
            item.content_html = item.summary_html.clone();
        } else if let Some(text) = raw_text.as_deref() {
            item.content_html = Some(markdown_to_html(text, base.as_deref()));
        } else if item.summary_html.is_some() {
            item.content_html = item.summary_html.clone();
        }
    }

    if let Some(html) = item.content_html.as_deref() {
        item.content_text = Some(truncate(
            collapse_whitespace_preserving_paragraphs(&html_to_text(html)),
            200_000,
        ))
        .filter(|text| !text.is_empty());
    }

    if item.media.is_empty() {
        let candidate = item
            .content_html
            .as_deref()
            .and_then(first_image_url)
            .or_else(|| item.summary_html.as_deref().and_then(first_image_url));
        if let Some(url) = candidate {
            item.media.push(Media {
                url,
                preview_url: None,
                kind: "image".to_string(),
                alt: Some(item.title.clone()),
                width: None,
                height: None,
            });
        }
    }

    item.tags = normalize_tags(&item.tags, source_kind);
    item.media = normalize_media(item.media);
    item.raw_json = item.raw_json.map(|raw| truncate(raw, 200_000));

    if let Some(published) = item.published_at {
        item.published_at = Some(published);
    }

    let canonical_url = item.url.as_deref().and_then(canonical_url);
    let dedupe_url = item
        .dedupe_url
        .as_deref()
        .and_then(crate::normalize::canonical_url);
    let dedupe_key = dedupe_key(
        dedupe_url.as_deref().or(canonical_url.as_deref()),
        &item.title,
        item.url.as_deref(),
    );

    if item.external_id.trim().is_empty() {
        item.external_id = dedupe_key.clone();
    }

    cap_item_payload(&mut item, base.as_deref());

    PreparedItem {
        item,
        canonical_url,
        dedupe_key,
    }
}

const MAX_ITEM_PAYLOAD_BYTES: usize = 1024 * 1024;

fn item_payload_bytes(item: &NormalizedItem) -> usize {
    item.title.len()
        + item.summary_html.as_deref().map(str::len).unwrap_or(0)
        + item.content_html.as_deref().map(str::len).unwrap_or(0)
        + item.content_text.as_deref().map(str::len).unwrap_or(0)
        + item.raw_json.as_deref().map(str::len).unwrap_or(0)
        + item
            .media
            .iter()
            .map(|media| media.url.len() + media.alt.as_deref().map(str::len).unwrap_or(0))
            .sum::<usize>()
        + item.tags.iter().map(String::len).sum::<usize>()
}

fn truncate_utf8_bytes(value: &mut Option<String>, max_bytes: usize) {
    let Some(raw) = value.as_deref() else {
        return;
    };
    if raw.len() <= max_bytes {
        return;
    }
    let mut end = 0;
    for (index, character) in raw.char_indices() {
        let next = index + character.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    *value = Some(raw[..end].to_string());
}

/// Keep one item from dominating the database. Droppable raw payloads go
/// first, then the duplicated text body is trimmed, and finally HTML is
/// capped so a single bad feed cannot trigger a large delete cascade.
fn cap_item_payload(item: &mut NormalizedItem, base: Option<&str>) {
    if item_payload_bytes(item) <= MAX_ITEM_PAYLOAD_BYTES {
        return;
    }
    item.raw_json = None;
    if item_payload_bytes(item) <= MAX_ITEM_PAYLOAD_BYTES {
        return;
    }
    truncate_utf8_bytes(&mut item.summary_html, 128 * 1024);
    truncate_utf8_bytes(&mut item.content_text, 256 * 1024);
    truncate_utf8_bytes(&mut item.content_html, 512 * 1024);
    if let Some(html) = item.content_html.take() {
        item.content_html = Some(sanitize_html(&html, base)).filter(|html| !html.trim().is_empty());
    }
    if item_payload_bytes(item) > MAX_ITEM_PAYLOAD_BYTES {
        let others = item_payload_bytes(item)
            .saturating_sub(item.content_html.as_deref().map(str::len).unwrap_or(0));
        let remaining = MAX_ITEM_PAYLOAD_BYTES.saturating_sub(others);
        truncate_utf8_bytes(&mut item.content_html, remaining);
        if let Some(html) = item.content_html.take() {
            item.content_html =
                Some(sanitize_html(&html, base)).filter(|html| !html.trim().is_empty());
        }
    }
}

pub fn canonical_url(raw: &str) -> Option<String> {
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }

    let _ = url.set_scheme("https");
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_fragment(None);

    if url.port() == Some(443) {
        let _ = url.set_port(None);
    }

    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| !is_tracking_param(key))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    pairs.sort();

    if pairs.is_empty() {
        url.set_query(None);
    } else {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        url.set_query(Some(&query));
    }

    if url.path() != "/" {
        let trimmed = url.path().trim_end_matches('/').to_string();
        url.set_path(&trimmed);
    }

    Some(url.to_string())
}

pub fn dedupe_key(canonical: Option<&str>, title: &str, raw_url: Option<&str>) -> String {
    let material = match canonical {
        Some(url) => format!("url|{url}"),
        None => {
            let host = raw_url
                .and_then(|raw| Url::parse(raw).ok())
                .and_then(|url| url.host_str().map(ToOwned::to_owned))
                .unwrap_or_else(|| "unknown".to_string());
            format!("title|{host}|{}", normalize_title(title))
        }
    };
    hex_sha256(material.as_bytes())
}

pub fn markdown_to_html(markdown: &str, base: Option<&str>) -> String {
    let parser = pulldown_cmark::Parser::new_ext(markdown, pulldown_cmark::Options::all());
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, parser);
    sanitize_html(&html, base)
}

pub fn sanitize_html(html: &str, base: Option<&str>) -> String {
    let mut builder = ammonia::Builder::default();
    builder
        .link_rel(Some("noopener noreferrer nofollow"))
        .add_tags(&["figure", "figcaption", "picture", "source"])
        .add_tag_attributes("img", &["srcset", "sizes", "loading"])
        .add_tag_attributes("source", &["srcset", "sizes", "type", "media"])
        .set_tag_attribute_value("a", "target", "_blank")
        .url_schemes(HashSet::from(["http", "https", "mailto"]));

    match base.and_then(|value| Url::parse(value).ok()) {
        Some(base_url) => {
            builder.url_relative(ammonia::UrlRelative::RewriteWithBase(base_url));
        }
        None => {
            builder.url_relative(ammonia::UrlRelative::Deny);
        }
    }

    builder.clean(html).to_string()
}

pub fn html_to_text(html: &str) -> String {
    html2text::config::plain_no_decorate()
        .no_link_wrapping()
        .string_from_read(html.as_bytes(), 120)
        .unwrap_or_else(|_| html.to_string())
}

pub fn clean_title(raw: &str) -> String {
    let text = html_to_text(raw);
    let collapsed = collapse_whitespace(&text);
    if collapsed.is_empty() {
        "(untitled)".to_string()
    } else {
        truncate(collapsed, 500)
    }
}

pub fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn collapse_whitespace_preserving_paragraphs(value: &str) -> String {
    let mut lines = Vec::new();
    for block in value.split("\n\n") {
        let collapsed = collapse_whitespace(block);
        if !collapsed.is_empty() {
            lines.push(collapsed);
        }
    }
    lines.join("\n\n")
}

pub fn truncate(value: impl Into<String>, max_chars: usize) -> String {
    let value = value.into();
    if value.chars().count() <= max_chars {
        value
    } else {
        value.chars().take(max_chars).collect()
    }
}

pub fn snippet(value: &str, max_chars: usize) -> String {
    // html2text renders links as `[text]` in plain mode. Snippets are a
    // display-only summary, so drop those delimiters rather than leaking
    // Markdown-ish punctuation into the list.
    let collapsed = collapse_whitespace(value).replace(['[', ']'], "");
    truncate(collapsed, max_chars)
}

fn normalize_tags(tags: &[String], source_kind: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for tag in tags
        .iter()
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty())
    {
        let key = tag.to_lowercase();
        if seen.insert(key) {
            out.push(truncate(tag, 80));
        }
        if out.len() >= 32 {
            break;
        }
    }
    let kind = source_kind.to_lowercase();
    if !kind.is_empty() && seen.insert(kind.clone()) {
        out.push(kind);
    }
    out
}

pub fn first_image_url(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut offset = 0usize;
    while let Some(position) = lower[offset..].find("<img") {
        let start = offset + position + 4;
        let rest = &lower[start..];
        let Some(src_position) = rest.find("src=") else {
            offset = start;
            continue;
        };
        let after = &html[start + src_position + 4..];
        let trimmed = after.trim_start();
        let quote = trimmed.chars().next()?;
        if quote != '"' && quote != '\'' {
            offset = start;
            continue;
        }
        let value = &trimmed[1..];
        let Some(end) = value.find(quote) else {
            offset = start;
            continue;
        };
        let candidate = value[..end].trim();
        if is_http_url(candidate) {
            return Some(candidate.to_string());
        }
        offset = start;
    }
    None
}

fn normalize_media(media: Vec<Media>) -> Vec<Media> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for mut entry in media {
        if entry.url.len() > 4096
            || !is_public_media_url(&entry.url)
            || !seen.insert(entry.url.clone())
        {
            continue;
        }
        entry.preview_url = entry.preview_url.filter(|value| {
            value.len() <= 4096 && is_public_media_url(value) && value != &entry.url
        });
        entry.kind = if entry.kind.trim().is_empty() {
            "image".to_string()
        } else {
            entry.kind.trim().to_lowercase()
        };
        entry.alt = entry
            .alt
            .map(|value| truncate(collapse_whitespace(&value), 300));
        out.push(entry);
        if out.len() >= 8 {
            break;
        }
    }
    out
}

fn normalize_title(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_tracking_param(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.starts_with("utm_")
        || matches!(
            key.as_str(),
            "fbclid"
                | "gclid"
                | "dclid"
                | "msclkid"
                | "mc_cid"
                | "mc_eid"
                | "igshid"
                | "ref_src"
                | "ref_url"
                | "si"
        )
}

fn is_http_url(value: &str) -> bool {
    Url::parse(value)
        .map(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .unwrap_or(false)
}

/// Remote media is loaded by the browser, not through the SSRF-safe client,
/// so reject obvious loopback/private hosts before they reach the UI.
pub(crate) fn is_public_media_url(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") || url.username() != "" || url.password().is_some()
    {
        return false;
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) => !crate::http_client::is_blocked_ip(std::net::IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => !crate::http_client::is_blocked_ip(std::net::IpAddr::V6(ip)),
        Some(url::Host::Domain(domain)) => {
            let host = domain.trim_end_matches('.').to_ascii_lowercase();
            host != "localhost"
                && !host.ends_with(".localhost")
                && !host.ends_with(".local")
                && !host.ends_with(".internal")
                && !host.ends_with(".home.arpa")
        }
        None => false,
    }
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caps_a_single_item_payload() {
        let prepared = prepare(
            crate::model::NormalizedItem {
                external_id: "huge".to_string(),
                url: Some("https://example.com/huge".to_string()),
                dedupe_url: None,
                title: "Huge item".to_string(),
                author: None,
                author_url: None,
                published_at: None,
                summary_html: Some(format!("<p>{}</p>", "s".repeat(300_000))),
                content_warning: None,
                sensitive_media: false,
                content_html: Some(format!("<p>{}</p>", "h".repeat(2_000_000))),
                content_text: Some("t".repeat(900_000)),
                language: Some("en".to_string()),
                tags: Vec::new(),
                media: Vec::new(),
                score: None,
                comments_count: None,
                raw_json: Some("r".repeat(900_000)),
            },
            "rss",
        );
        assert!(item_payload_bytes(&prepared.item) <= MAX_ITEM_PAYLOAD_BYTES);
        assert!(prepared.item.raw_json.is_none());
    }

    #[test]
    fn canonical_url_removes_tracking_and_sorts_query() {
        let value = canonical_url("http://Example.com/post/?utm_source=x&b=2&a=1#section").unwrap();
        assert_eq!(value, "https://example.com/post?a=1&b=2");
    }

    #[test]
    fn sanitizer_removes_scripts_and_rewrites_links() {
        let cleaned = sanitize_html(
            "<p>Hello <script>alert(1)</script><a href=\"/x\">link</a></p>",
            Some("https://example.com/post"),
        );
        assert!(!cleaned.contains("script"));
        assert!(cleaned.contains("https://example.com/x"));
        assert!(cleaned.contains("noopener"));
    }

    #[test]
    fn renders_markdown_with_links_and_emphasis() {
        let html = markdown_to_html(
            "## Heading\n\nThis is **bold** and [a link][1].\n\n[1]: https://example.com",
            Some("https://example.com/post"),
        );
        assert!(html.contains("<h2>Heading</h2>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("href=\"https://example.com\""));
    }

    #[test]
    fn markdown_body_becomes_content_html() {
        let prepared = prepare(
            crate::model::NormalizedItem {
                external_id: "one".to_string(),
                url: Some("https://example.com/post".to_string()),
                title: "Markdown".to_string(),
                author: None,
                author_url: None,
                published_at: None,
                summary_html: None,
                content_warning: None,
                sensitive_media: false,
                content_html: None,
                content_text: Some("A **bold** move".to_string()),
                language: None,
                tags: Vec::new(),
                media: Vec::new(),
                score: None,
                comments_count: None,
                dedupe_url: None,
                raw_json: None,
            },
            "rss",
        );
        assert!(
            prepared
                .item
                .content_html
                .as_deref()
                .unwrap_or("")
                .contains("<strong>bold</strong>")
        );
        assert!(
            !prepared
                .item
                .content_text
                .as_deref()
                .unwrap_or("")
                .contains("**")
        );
    }

    #[test]
    fn html_text_does_not_keep_markdown_emphasis() {
        let text = html_to_text(
            "<p>See <strong>bold</strong> and <a href=\"https://example.com\">the link</a>.</p>",
        );
        assert!(!text.contains("**"));
        assert!(text.contains("bold"));
        assert!(text.contains("the link"));
    }

    #[test]
    fn snippets_drop_reference_link_brackets() {
        assert_eq!(snippet("See [the link].", 40), "See the link.");
    }

    #[test]
    fn dedupe_key_prefers_canonical_url() {
        assert_eq!(
            dedupe_key(
                Some("https://example.com/a"),
                "Title",
                Some("https://example.com/a")
            ),
            dedupe_key(Some("https://example.com/a"), "Different", None)
        );
    }

    #[test]
    fn prepare_uses_an_explicit_dedupe_url() {
        let paper = prepare(
            crate::model::NormalizedItem {
                external_id: "2601.00001".to_string(),
                url: Some("https://huggingface.co/papers/2601.00001".to_string()),
                dedupe_url: Some("https://arxiv.org/abs/2601.00001".to_string()),
                title: "A paper".to_string(),
                author: None,
                author_url: None,
                published_at: None,
                summary_html: None,
                content_warning: None,
                sensitive_media: false,
                content_html: None,
                content_text: None,
                language: None,
                tags: Vec::new(),
                media: Vec::new(),
                score: None,
                comments_count: None,
                raw_json: None,
            },
            "huggingface",
        );
        let arxiv = prepare(
            crate::model::NormalizedItem {
                external_id: "http://arxiv.org/abs/2601.00001v2".to_string(),
                url: Some("http://arxiv.org/abs/2601.00001v2".to_string()),
                dedupe_url: Some("https://arxiv.org/abs/2601.00001".to_string()),
                title: "A paper".to_string(),
                author: None,
                author_url: None,
                published_at: None,
                summary_html: None,
                content_warning: None,
                sensitive_media: false,
                content_html: None,
                content_text: None,
                language: None,
                tags: Vec::new(),
                media: Vec::new(),
                score: None,
                comments_count: None,
                raw_json: None,
            },
            "arxiv",
        );
        assert_eq!(paper.dedupe_key, arxiv.dedupe_key);
        assert_eq!(
            paper.canonical_url.as_deref(),
            Some("https://huggingface.co/papers/2601.00001")
        );
    }
    #[test]
    fn prepare_drops_non_http_links() {
        let prepared = prepare(
            crate::model::NormalizedItem {
                external_id: "bad-url".to_string(),
                url: Some("javascript:alert(1)".to_string()),
                dedupe_url: None,
                title: "Bad URL".to_string(),
                author: None,
                author_url: Some("javascript:alert(2)".to_string()),
                published_at: None,
                summary_html: None,
                content_warning: None,
                sensitive_media: false,
                content_html: None,
                content_text: Some("Body".to_string()),
                language: None,
                tags: Vec::new(),
                media: Vec::new(),
                score: None,
                comments_count: None,
                raw_json: None,
            },
            "rss",
        );
        assert!(prepared.item.url.is_none());
        assert!(prepared.item.author_url.is_none());
    }

    #[test]
    fn media_keeps_public_images_and_drops_local_hosts() {
        let media = |url: &str| crate::model::Media {
            url: url.to_string(),
            preview_url: None,
            kind: "image".to_string(),
            alt: None,
            width: None,
            height: None,
        };
        let kept = normalize_media(vec![
            media("https://cdn.example.com/photo.jpg"),
            media("http://127.0.0.1/private.png"),
            media("http://[::1]/private.png"),
            media("http://localhost/private.png"),
            media("http://service.internal/private.png"),
            media("javascript:alert(1)"),
        ]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].url, "https://cdn.example.com/photo.jpg");
    }
}
