use crate::normalize::{html_to_text, sanitize_html};

#[derive(Debug, Clone)]
pub struct ExtractedArticle {
    pub title: Option<String>,
    pub content_html: String,
    pub content_text: String,
    pub truncated: bool,
}

/// A small, dependency-free readability pass. It prefers `<article>`/`<main>`,
/// removes obvious page chrome, then reuses the same HTML allow-list as feed
/// bodies. It is intentionally conservative: if there is not enough prose,
/// callers get `None` and can offer the original page instead.
pub fn extract(html: &str, base_url: &str, truncated: bool) -> Option<ExtractedArticle> {
    let title = extract_tag(html, "title")
        .map(|value| html_to_text(&value))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let cleaned = strip_blocks(
        html,
        &["script", "style", "noscript", "svg", "form", "iframe"],
    );
    let cleaned = strip_comments(&cleaned);
    let candidate = extract_tag(&cleaned, "article")
        .filter(|value| prose_length(value) >= 200)
        .or_else(|| extract_tag(&cleaned, "main").filter(|value| prose_length(value) >= 200))
        .or_else(|| extract_tag(&cleaned, "body"))
        .unwrap_or(cleaned);
    let candidate = strip_blocks(&candidate, &["nav", "aside", "footer"]);
    let content_html = sanitize_html(&candidate, Some(base_url));
    let content_text = html_to_text(&content_html).trim().to_string();
    if content_text.split_whitespace().count() < 40 {
        return None;
    }
    Some(ExtractedArticle {
        title,
        content_html,
        content_text,
        truncated,
    })
}

fn strip_comments(input: &str) -> String {
    let mut out = input.to_string();
    while let Some(start) = out.find("<!--") {
        let Some(end) = out[start..].find("-->") else {
            break;
        };
        out.replace_range(start..start + end + 3, "");
    }
    out
}

fn strip_blocks(input: &str, names: &[&str]) -> String {
    let lower = input.to_ascii_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for name in names {
        let open = format!("<{name}");
        let close = format!("</{name}>");
        let mut cursor = 0usize;
        while let Some(relative_start) = lower[cursor..].find(&open) {
            let start = cursor + relative_start;
            let Some(relative_end) = lower[start..].find(&close) else {
                break;
            };
            let end = start + relative_end + close.len();
            ranges.push((start, end));
            cursor = end;
        }
    }
    if ranges.is_empty() {
        return input.to_string();
    }
    ranges.sort_unstable();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    for (start, end) in ranges {
        if start > cursor {
            out.push_str(&input[cursor..start]);
        }
        cursor = cursor.max(end);
    }
    out.push_str(&input[cursor..]);
    out
}

fn extract_tag(input: &str, name: &str) -> Option<String> {
    let lower = input.to_ascii_lowercase();
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let start = lower.find(&open)?;
    let open_end = lower[start..].find('>')? + start + 1;
    let end = lower[open_end..].find(&close)? + open_end;
    Some(input[open_end..end].to_string())
}

fn prose_length(value: &str) -> usize {
    html_to_text(value).split_whitespace().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_the_article_and_drops_page_chrome() {
        let html = r#"
            <html><head><title>A useful post</title><script>alert("bad")</script></head>
            <body><nav>Home About</nav><article><h1>Heading</h1>
            <p>Hello <a href="/more">the link</a> with enough prose to keep this article readable.
            This second sentence adds a little more context and a few more words so the prose
            threshold is comfortably crossed for the extractor test fixture. A final sentence
            makes the sample a little longer and verifies that ordinary paragraphs survive
            the allow-list while surrounding navigation and footer text do not.</p>
            <script>also bad</script></article><footer>Copyright</footer></body></html>
        "#;
        let article = extract(html, "https://example.com/post", false).expect("article");
        assert_eq!(article.title.as_deref(), Some("A useful post"));
        assert!(article.content_html.contains("Heading"));
        assert!(
            article
                .content_html
                .contains("href=\"https://example.com/more\"")
        );
        assert!(!article.content_html.contains("Home About"));
        assert!(!article.content_html.contains("Copyright"));
        assert!(!article.content_html.contains("alert"));
        assert!(!article.truncated);
    }

    #[test]
    fn rejects_thin_pages() {
        assert!(
            extract(
                "<html><body><p>Short</p></body></html>",
                "https://example.com",
                false
            )
            .is_none()
        );
    }
}
