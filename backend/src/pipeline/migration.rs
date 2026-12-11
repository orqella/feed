use serde_json::{Value, json};

use super::templates;

/// Convert an old Hugging Face or AniList source config into a pipeline source
/// config. This is used by the one-time migration tool in the migration phase;
/// it does not run at request time.
pub fn from_legacy(kind: &str, config: &Value) -> Option<Value> {
    let (template_id, params) = match kind {
        "huggingface" => (
            "huggingface",
            json!({
                "mode": config.get("mode").cloned().unwrap_or_else(|| json!("models")),
                "query": config.get("query").cloned(),
                "limit": config.get("limit").cloned().unwrap_or_else(|| json!(50)),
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
        assert!(from_legacy("rss", &json!({ "url": "https://example.com/feed" })).is_none());
    }
}
