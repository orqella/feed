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
    item.language = item
        .language
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    let base = item.url.as_deref().filter(|value| is_http_url(value));
    item.summary_html = item
        .summary_html
        .as_deref()
        .map(|html| sanitize_html(html, base))
        .filter(|html| !html.trim().is_empty());
    item.content_html = item
        .content_html
        .as_deref()
        .map(|html| sanitize_html(html, base))
        .filter(|html| !html.trim().is_empty());

    let fallback_text = item
        .content_html
        .as_deref()
        .or(item.summary_html.as_deref())
        .map(html_to_text);
    item.content_text = item
        .content_text
        .or(fallback_text)
        .map(|text| truncate(collapse_whitespace_preserving_paragraphs(&text), 200_000))
        .filter(|text| !text.is_empty());

    item.tags = normalize_tags(&item.tags, source_kind);
    item.media = normalize_media(item.media);
    item.raw_json = item.raw_json.map(|raw| truncate(raw, 200_000));

    if let Some(published) = item.published_at {
        item.published_at = Some(published);
    }

    let canonical_url = item.url.as_deref().and_then(canonical_url);
    let dedupe_key = dedupe_key(canonical_url.as_deref(), &item.title, item.url.as_deref());

    if item.external_id.trim().is_empty() {
        item.external_id = dedupe_key.clone();
    }

    PreparedItem {
        item,
        canonical_url,
        dedupe_key,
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
    html2text::from_read(html.as_bytes(), 120).unwrap_or_else(|_| html.to_string())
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

fn collapse_whitespace_preserving_paragraphs(value: &str) -> String {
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
    let collapsed = collapse_whitespace(value);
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

fn normalize_media(media: Vec<Media>) -> Vec<Media> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for mut entry in media {
        if !is_http_url(&entry.url) || !seen.insert(entry.url.clone()) {
            continue;
        }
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
        .map(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .unwrap_or(false)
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
}
