use async_trait::async_trait;
use chrono::{DateTime, Utc};
use feed_rs::model::Entry;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, checking_url, host_of,
    require_text,
};
use crate::model::{Media, NormalizedItem};

pub struct RssAdapter;

#[async_trait]
impl Adapter for RssAdapter {
    fn kind(&self) -> &'static str {
        "rss"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let url = require_text(config, "url")?;
        checking_url(&url)?;
        let host = host_of(&url)?;
        Ok(ValidatedConfig {
            config: config.clone(),
            host,
            name: None,
            labels: vec!["rss".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let url = require_text(ctx.config, "url")?;
        checking_url(&url)?;

        let mut headers = Vec::new();
        if let Some(etag) = ctx.etag {
            headers.push(("If-None-Match", etag));
        }
        if let Some(last_modified) = ctx.last_modified {
            headers.push(("If-Modified-Since", last_modified));
        }

        let response = ctx.client.get(&url, &headers, 10 * 1024 * 1024).await?;
        if response.is_not_modified() {
            return Ok(FetchResult {
                next_cursor: None,
                not_modified: true,
                etag: response.etag,
                last_modified: response.last_modified,
                ..FetchResult::default()
            });
        }
        if !response.is_success() {
            return Err(AdapterError::from(crate::http_client::HttpError::Status {
                status: response.status,
                retry_after: response.retry_after,
            }));
        }

        let feed = feed_rs::parser::parse(&response.body[..])
            .map_err(|error| AdapterError::Parse(error.to_string()))?;
        let mut warnings = Vec::new();
        if feed.title.is_none() {
            warnings.push("feed has no title".to_string());
        }

        let items = feed
            .entries
            .into_iter()
            .take(ctx.max_items)
            .filter_map(|entry| map_entry(entry, &url))
            .collect();

        Ok(FetchResult {
            items,
            next_backfill: None,
            next_cursor: None,
            etag: response.etag,
            last_modified: response.last_modified,
            not_modified: false,
            warnings,
        })
    }

    fn default_interval_seconds(&self) -> u64 {
        1800
    }

    fn min_interval_seconds(&self) -> u64 {
        600
    }
}

pub(crate) fn map_entry(entry: Entry, feed_url: &str) -> Option<NormalizedItem> {
    let id = entry.id.trim().to_string();
    let title = entry
        .title
        .map(|title| title.content)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| "(untitled)".to_string());

    let url = entry
        .links
        .iter()
        .find(|link| {
            link.rel.as_deref() == Some("alternate")
                && link
                    .media_type
                    .as_deref()
                    .map(|value| value.contains("html"))
                    .unwrap_or(true)
        })
        .or_else(|| {
            entry.links.iter().find(|link| {
                !matches!(link.rel.as_deref(), Some("enclosure") | Some("self"))
                    && link
                        .media_type
                        .as_deref()
                        .map(|value| !value.starts_with("image/"))
                        .unwrap_or(true)
            })
        })
        .map(|link| link.href.clone())
        .or_else(|| {
            if url::Url::parse(&id).is_ok() {
                Some(id.clone())
            } else {
                None
            }
        });

    let published_at = entry
        .published
        .or(entry.updated)
        .map(|value| value.timestamp().as_second())
        .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0));

    let author = entry
        .authors
        .first()
        .and_then(|person| person.name.clone())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty());
    let author_url = None;

    let content_html = entry.content.as_ref().and_then(|content| {
        content.body.as_ref().and_then(|body| {
            let content_type = content.content_type.as_ref();
            if content_type.contains("html") || content_type.is_empty() {
                Some(body.clone())
            } else {
                None
            }
        })
    });
    let content_text = entry.content.as_ref().and_then(|content| {
        content.body.as_ref().and_then(|body| {
            let content_type = content.content_type.as_ref();
            if content_type.contains("html") || content_type.is_empty() {
                None
            } else {
                Some(body.clone())
            }
        })
    });
    let summary_html = entry.summary.map(|summary| summary.content);

    let mut tags: Vec<String> = entry
        .categories
        .into_iter()
        .map(|category| category.term)
        .filter(|term| !term.trim().is_empty())
        .collect();
    tags.push("rss".to_string());

    let mut media: Vec<Media> = entry
        .links
        .iter()
        .filter(|link| {
            link.media_type
                .as_deref()
                .map(|value| value.starts_with("image/"))
                .unwrap_or(false)
        })
        .map(|link| Media {
            url: link.href.clone(),
            preview_url: None,
            kind: "image".to_string(),
            alt: link.title.clone(),
            width: None,
            height: None,
        })
        .collect();

    for object in &entry.media {
        for thumbnail in &object.thumbnails {
            media.push(Media {
                url: thumbnail.image.uri.clone(),
                preview_url: None,
                kind: "image".to_string(),
                alt: thumbnail.image.title.clone(),
                width: thumbnail.image.width,
                height: thumbnail.image.height,
            });
        }
        for content in &object.content {
            let Some(url) = content.url.as_ref() else {
                continue;
            };
            let content_type = content
                .content_type
                .as_ref()
                .map(|value| value.as_ref())
                .unwrap_or("");
            if content_type.starts_with("image/") {
                media.push(Media {
                    url: url.to_string(),
                    preview_url: None,
                    kind: "image".to_string(),
                    alt: object.title.as_ref().map(|title| title.content.clone()),
                    width: content.width,
                    height: content.height,
                });
            }
        }
    }

    let external_id = if id.is_empty() {
        url.clone()
            .unwrap_or_else(|| format!("{feed_url}#{}", title))
    } else {
        id
    };

    Some(NormalizedItem {
        external_id,
        url,
        title,
        author,
        author_url,
        published_at,
        summary_html,
        content_warning: None,
        sensitive_media: false,
        content_html,
        content_text,
        language: entry.language,
        tags,
        media,
        score: None,
        comments_count: None,
        dedupe_url: None,
        raw_json: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_an_atom_entry() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <feed xmlns="http://www.w3.org/2005/Atom">
          <title>Example</title>
          <entry>
            <id>tag:example.com,2026:1</id>
            <title>An entry</title>
            <link href="https://example.com/post" rel="alternate" type="text/html"/>
            <published>2026-12-07T12:00:00Z</published>
            <author><name>Alice</name></author>
            <summary>Short summary</summary>
            <content type="html">&lt;p&gt;Body&lt;/p&gt;</content>
            <category term="rust"/>
          </entry>
        </feed>"#;
        let feed = feed_rs::parser::parse(xml.as_bytes()).expect("valid atom");
        let entry = feed.entries.into_iter().next().expect("entry");
        let item = map_entry(entry, "https://example.com/feed").expect("mapped");
        assert_eq!(item.external_id, "tag:example.com,2026:1");
        assert_eq!(item.title, "An entry");
        assert_eq!(item.url.as_deref(), Some("https://example.com/post"));
        assert_eq!(item.author.as_deref(), Some("Alice"));
        assert!(item.content_html.as_deref().unwrap_or("").contains("Body"));
        assert!(item.tags.contains(&"rust".to_string()));
        assert!(item.published_at.is_some());
    }
}
