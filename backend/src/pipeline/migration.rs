use serde_json::{Value, json};

use super::templates;

/// Convert an old Hugging Face or AniList source config into a pipeline source
/// config. This is used by the one-time migration tool in the migration phase;
/// it does not run at request time.
pub fn from_legacy(kind: &str, config: &Value) -> Option<Value> {
    let (template_id, params) = match kind {
        "rss" => (
            "rss",
            json!({
                "url": config.get("url").cloned(),
            }),
        ),
        "json" => (
            "json",
            json!({
                "url": config.get("url").cloned(),
                "mapping": config.get("mapping").cloned(),
            }),
        ),
        "lobsters" => (
            "lobsters",
            json!({
                "feed": config.get("feed").cloned().unwrap_or_else(|| json!("hottest")),
                "tag": config.get("tag").cloned(),
            }),
        ),
        "github" => (
            "github",
            json!({
                "repo": config.get("repo").cloned(),
                "feed": config.get("feed").cloned().unwrap_or_else(|| json!("releases")),
                "branch": config.get("branch").cloned().unwrap_or_else(|| json!("main")),
            }),
        ),
        "arxiv" => (
            "arxiv",
            json!({
                "query": config.get("query").cloned(),
                "max_results": config.get("max_results").cloned().unwrap_or_else(|| json!(50)),
            }),
        ),
        "huggingface" => (
            "huggingface",
            json!({
                "mode": config.get("mode").cloned().unwrap_or_else(|| json!("models")),
                "query": config.get("query").cloned(),
                "limit": config.get("limit").cloned().unwrap_or_else(|| json!(50)),
            }),
        ),
        "bluesky" => (
            "bluesky",
            json!({
                "mode": config.get("mode").cloned().unwrap_or_else(|| json!("feed")),
                "feed_uri": config.get("feed_uri").cloned(),
                "actor": config.get("actor").cloned(),
                "filter": config.get("filter").cloned().unwrap_or_else(|| json!("posts_no_replies")),
            }),
        ),
        "mastodon" => (
            "mastodon",
            json!({
                "instance": config.get("instance").cloned(),
                "mode": config.get("mode").cloned().unwrap_or_else(|| json!("tag")),
                "tag": config.get("tag").cloned(),
                "author": config.get("author").cloned(),
                "local": config.get("local").cloned().unwrap_or(Value::Bool(true)),
            }),
        ),
        "lemmy" => (
            "lemmy",
            json!({
                "instance": config.get("instance").cloned(),
                "community": config.get("community").cloned(),
                "sort": config.get("sort").cloned().unwrap_or_else(|| json!("Hot")),
                "include_nsfw": config.get("include_nsfw").cloned().unwrap_or(Value::Bool(false)),
            }),
        ),
        "piefed" => (
            "piefed",
            json!({
                "instance": config.get("instance").cloned(),
                "community": config.get("community").cloned(),
                "topic_id": config.get("topic_id").cloned(),
                "feed_id": config.get("feed_id").cloned(),
                "sort": config.get("sort").cloned().unwrap_or_else(|| json!("Hot")),
                "include_nsfw": config.get("include_nsfw").cloned().unwrap_or(Value::Bool(false)),
            }),
        ),
        "wander" => (
            "wander",
            json!({
                "decks": config.get("decks").cloned().unwrap_or_else(|| json!(["blogs", "curiosities", "tech"])),
                "samples": config.get("samples").cloned().unwrap_or_else(|| json!(2)),
                "language": config.get("language").cloned().unwrap_or_else(|| json!("en")),
            }),
        ),
        "youtube" => (
            "youtube",
            json!({
                "channel": config.get("channel").cloned(),
            }),
        ),
        "twitch" => (
            "twitch",
            json!({
                "channel": config.get("channel").cloned(),
                "content": config.get("content").cloned().unwrap_or_else(|| json!("live")),
            }),
        ),
        "steam" => (
            "steam",
            json!({
                "app_id": config.get("app_id").cloned(),
                "language": config.get("language").cloned().unwrap_or_else(|| json!("all")),
                "feeds": config.get("feeds").cloned(),
            }),
        ),
        "civitai" => (
            "civitai",
            json!({
                "site": config.get("site").cloned().unwrap_or_else(|| json!("civitai.com")),
                "sort": config.get("sort").cloned().unwrap_or_else(|| json!("Most Downloaded")),
                "period": config.get("period").cloned().unwrap_or_else(|| json!("Week")),
                "types": config.get("types").cloned(),
                "query": config.get("query").cloned(),
                "tag": config.get("tag").cloned(),
                "nsfw": config.get("nsfw").cloned().unwrap_or(Value::Bool(false)),
                "limit": config.get("limit").cloned().unwrap_or_else(|| json!(20)),
            }),
        ),
        "hackernews" => (
            "hackernews",
            json!({
                "list": config.get("list").cloned().unwrap_or_else(|| json!("top")),
                "query": config.get("query").cloned(),
            }),
        ),
        "anilist" => (
            "anilist",
            json!({
                "formats": config.get("formats").cloned().unwrap_or_else(|| json!([
                    "TV", "TV_SHORT", "MOVIE", "OVA", "ONA", "SPECIAL"
                ])),
                "country": config.get("country").cloned().unwrap_or_else(|| json!("any")),
                "include_adult": config.get("include_adult").cloned().unwrap_or(Value::Bool(false)),
            }),
        ),
        _ => return None,
    };
    let template = templates::template(template_id)?;
    let pipeline = (template.build)(&params).ok()?;
    Some(json!({
        "pipeline": pipeline,
        "template": template_id,
        "params": params,
        "credential_id": config.get("credential_id").cloned(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::schema::Pipeline;

    fn pipeline_of(config: &Value) -> Pipeline {
        serde_json::from_value(config["pipeline"].clone()).expect("pipeline")
    }

    #[test]
    fn maps_huggingface_modes() {
        let models = from_legacy(
            "huggingface",
            &json!({ "mode": "models", "query": "agents", "limit": 20 }),
        )
        .expect("models");
        assert_eq!(models["template"], "huggingface");
        assert_eq!(models["params"]["mode"], "models");
        pipeline_of(&models).validate().expect("valid");

        let papers = from_legacy(
            "huggingface",
            &json!({ "mode": "daily_papers", "limit": 10 }),
        )
        .expect("papers");
        let pipeline = pipeline_of(&papers);
        pipeline.validate().expect("valid");
        assert!(pipeline.supports_backfill());
    }

    #[test]
    fn maps_feed_and_recipe_kinds() {
        let rss = from_legacy("rss", &json!({"url": "https://example.com/feed.xml"})).expect("rss");
        pipeline_of(&rss).validate().expect("valid rss");

        let lobsters =
            from_legacy("lobsters", &json!({"feed": "newest", "tag": "rust"})).expect("lobsters");
        pipeline_of(&lobsters).validate().expect("valid lobsters");

        let github = from_legacy(
            "github",
            &json!({"repo": "rust-lang/rust", "feed": "commits", "branch": "master"}),
        )
        .expect("github");
        pipeline_of(&github).validate().expect("valid github");

        let arxiv =
            from_legacy("arxiv", &json!({"query": "cat:cs.CL", "max_results": 20})).expect("arxiv");
        pipeline_of(&arxiv).validate().expect("valid arxiv");

        let json = from_legacy(
            "json",
            &json!({"url": "https://example.com/api", "mapping": {"items": "data"}}),
        )
        .expect("json");
        pipeline_of(&json).validate().expect("valid json");
    }

    #[test]
    fn maps_social_and_wander_configs() {
        let bluesky = from_legacy(
            "bluesky",
            &json!({"mode": "feed", "feed_uri": "at://did:plc:abc/app.bsky.feed.generator/hot"}),
        )
        .expect("bluesky");
        pipeline_of(&bluesky).validate().expect("valid bluesky");

        let mastodon = from_legacy(
            "mastodon",
            &json!({"instance": "https://mastodon.social", "mode": "tag", "tag": "rust"}),
        )
        .expect("mastodon");
        pipeline_of(&mastodon).validate().expect("valid mastodon");

        let lemmy =
            from_legacy("lemmy", &json!({"instance": "https://lemmy.world"})).expect("lemmy");
        pipeline_of(&lemmy).validate().expect("valid lemmy");

        let piefed =
            from_legacy("piefed", &json!({"instance": "https://piefed.social"})).expect("piefed");
        pipeline_of(&piefed).validate().expect("valid piefed");

        let wander = from_legacy(
            "wander",
            &json!({"decks": ["blogs", "tech"], "samples": 2, "language": "en"}),
        )
        .expect("wander");
        let pipeline = pipeline_of(&wander);
        pipeline.validate().expect("valid wander");
        assert!(
            pipeline
                .steps
                .iter()
                .any(|step| matches!(step, crate::pipeline::schema::Step::Sample(_)))
        );
    }

    #[test]
    fn maps_youtube_and_twitch_configs() {
        let youtube = from_legacy("youtube", &json!({"channel": "@example"})).expect("youtube");
        assert_eq!(youtube["template"], "youtube");
        pipeline_of(&youtube).validate().expect("valid youtube");

        let twitch = from_legacy(
            "twitch",
            &json!({"credential_id": "cred-1", "channel": "example", "content": "both"}),
        )
        .expect("twitch");
        assert_eq!(twitch["template"], "twitch");
        assert_eq!(twitch["credential_id"], "cred-1");
        pipeline_of(&twitch).validate().expect("valid twitch");
    }

    #[test]
    fn maps_steam_and_civitai_configs() {
        let steam = from_legacy(
            "steam",
            &json!({"app_id": 440, "language": "en", "feeds": "steam_community_announcements"}),
        )
        .expect("steam");
        assert_eq!(steam["template"], "steam");
        let steam_pipeline = pipeline_of(&steam);
        steam_pipeline.validate().expect("valid steam");
        assert!(
            steam_pipeline
                .steps
                .iter()
                .any(|step| matches!(step, crate::pipeline::schema::Step::Fallback(_)))
        );

        let civitai = from_legacy(
            "civitai",
            &json!({"site": "civitai.red", "limit": 10, "nsfw": false}),
        )
        .expect("civitai");
        assert_eq!(civitai["template"], "civitai");
        let civitai_pipeline = pipeline_of(&civitai);
        civitai_pipeline.validate().expect("valid civitai");
        assert_eq!(
            civitai_pipeline.output.content_mode,
            crate::pipeline::schema::ContentMode::Media
        );
    }

    #[test]
    fn maps_hackernews_lists_and_search() {
        let list = from_legacy("hackernews", &json!({ "list": "top" })).expect("list");
        assert_eq!(list["template"], "hackernews");
        assert_eq!(list["params"]["list"], "top");
        pipeline_of(&list).validate().expect("valid list");

        let search = from_legacy("hackernews", &json!({ "query": "rust" })).expect("search");
        let pipeline = pipeline_of(&search);
        pipeline.validate().expect("valid search");
        assert!(pipeline.steps.iter().any(|step| matches!(
            step,
            crate::pipeline::schema::Step::Http(http) if http.url.contains("hn.algolia.com")
        )));
    }

    #[test]
    fn maps_anilist_config_and_rejects_other_kinds() {
        let mapped = from_legacy(
            "anilist",
            &json!({
                "formats": ["TV", "MOVIE"],
                "country": "JP",
                "include_adult": false
            }),
        )
        .expect("anilist");
        assert_eq!(mapped["template"], "anilist");
        assert_eq!(mapped["params"]["country"], "JP");
        pipeline_of(&mapped).validate().expect("valid");
        assert!(from_legacy("unknown-kind", &json!({ "url": "https://example.com" })).is_none());
    }
}
