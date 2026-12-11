use crate::{
    model::SourceRow,
    pipeline::{schema::Step, templates},
};

#[derive(Debug, Clone)]
pub struct ImportedFeed {
    pub name: String,
    pub url: String,
    pub labels: Vec<String>,
}

pub fn import(content: &str) -> Result<Vec<ImportedFeed>, String> {
    let document = roxmltree::Document::parse(content).map_err(|error| error.to_string())?;
    let mut feeds = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for node in document
        .descendants()
        .filter(|node| node.has_tag_name("outline"))
    {
        let Some(url) = node
            .attribute("xmlUrl")
            .map(str::trim)
            .filter(|url| !url.is_empty())
        else {
            continue;
        };
        let parsed =
            url::Url::parse(url).map_err(|error| format!("invalid feed URL {url}: {error}"))?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(format!("unsupported feed URL: {url}"));
        }
        if !seen.insert(url.to_string()) {
            continue;
        }

        let name = node
            .attribute("title")
            .or_else(|| node.attribute("text"))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                parsed
                    .host_str()
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| "RSS feed".to_string())
            });

        let labels = node
            .ancestors()
            .filter(|ancestor| ancestor.is_element() && ancestor.has_tag_name("outline"))
            .filter_map(|ancestor| {
                ancestor
                    .attribute("text")
                    .or_else(|| ancestor.attribute("title"))
            })
            .map(str::trim)
            .filter(|value| !value.is_empty() && *value != name)
            .map(ToOwned::to_owned)
            .take(3)
            .collect();

        feeds.push(ImportedFeed {
            name,
            url: url.to_string(),
            labels,
        });
    }

    if feeds.is_empty() {
        return Err("no RSS outlines with xmlUrl were found".to_string());
    }
    Ok(feeds)
}

pub fn export(sources: &[SourceRow]) -> String {
    let mut body = String::new();
    for source in sources {
        if source.template.as_deref() != Some("rss") && source.kind != "rss" {
            continue;
        }
        let Some(url) = feed_url(source) else {
            continue;
        };
        body.push_str(&format!(
            "    <outline type=\"rss\" text=\"{}\" title=\"{}\" xmlUrl=\"{}\" />\n",
            escape(&source.name),
            escape(&source.name),
            escape(&url)
        ));
    }

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <opml version=\"2.0\">\n\
           <head>\n\
             <title>Feed subscriptions</title>\n\
           </head>\n\
           <body>\n{body}  </body>\n\
         </opml>\n"
    )
}

fn feed_url(source: &SourceRow) -> Option<String> {
    let pipeline = templates::pipeline_from_config(&source.config())?;
    pipeline.steps.iter().find_map(|step| match step {
        Step::Feed(step) => Some(step.url.clone()),
        Step::Http(step) if !step.url.contains('{') => Some(step.url.clone()),
        _ => None,
    })
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_nested_outlines() {
        let feeds = import(
            r#"<opml version="2.0"><body>
                <outline text="Tech">
                  <outline text="Example" xmlUrl="https://example.com/feed.xml" />
                </outline>
              </body></opml>"#,
        )
        .unwrap();
        assert_eq!(feeds.len(), 1);
        assert_eq!(feeds[0].name, "Example");
        assert_eq!(feeds[0].labels, vec!["Tech"]);
    }

    #[test]
    fn rejects_non_http_urls() {
        assert!(
            import(r#"<opml><body><outline xmlUrl="file:///etc/passwd" /></body></opml>"#).is_err()
        );
    }
}
