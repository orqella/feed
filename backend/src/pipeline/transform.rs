use regex::Regex;
use serde_json::{Value, json};

use super::PipelineError;

/// Fixed transforms referenced by pipeline filters and mappings. There is no
/// expression language: a transform name selects one of these operations.
pub const TRANSFORMS: &[&str] = &[
    "trim",
    "lowercase",
    "uppercase",
    "html_to_text",
    "language_detect",
    "regex_replace",
    "split",
    "join",
    "truncate",
    "youtube_uploads_playlist",
];

pub fn is_known(name: &str) -> bool {
    TRANSFORMS.contains(&name)
}

pub fn apply(name: &str, value: &Value, params: &Value) -> Result<Value, PipelineError> {
    match name {
        "trim" => Ok(Value::String(
            require_string(value, name)?.trim().to_string(),
        )),
        "lowercase" => Ok(Value::String(require_string(value, name)?.to_lowercase())),
        "uppercase" => Ok(Value::String(require_string(value, name)?.to_uppercase())),
        "html_to_text" => Ok(Value::String(crate::normalize::html_to_text(
            require_string(value, name)?,
        ))),
        "language_detect" => {
            let text = require_string(value, name)?;
            let Some(info) = whatlang::detect(text) else {
                return Ok(Value::Null);
            };
            Ok(json!({
                "language": info.lang().code(),
                "confidence": info.confidence(),
                "reliable": info.is_reliable(),
            }))
        }
        "regex_replace" => {
            let pattern = required_param(params, "pattern")?;
            let replacement = required_param(params, "replacement")?;
            let regex = Regex::new(pattern).map_err(|error| {
                PipelineError::Transform(format!("invalid regex_replace pattern: {error}"))
            })?;
            Ok(Value::String(
                regex
                    .replace_all(require_string(value, name)?, replacement)
                    .to_string(),
            ))
        }
        "split" => {
            let separator = separator_param(params)?;
            let text = require_string(value, name)?;
            Ok(Value::Array(
                text.split(separator)
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(|part| Value::String(part.to_string()))
                    .collect(),
            ))
        }
        "join" => {
            let separator = separator_param(params)?;
            let items = value.as_array().ok_or_else(|| {
                PipelineError::Transform(format!("`{name}` requires an array value"))
            })?;
            let mut strings = Vec::with_capacity(items.len());
            for item in items {
                strings.push(scalar_string(item).ok_or_else(|| {
                    PipelineError::Transform(format!("`{name}` only joins scalar values"))
                })?);
            }
            Ok(Value::String(strings.join(separator)))
        }
        "truncate" => {
            let max_chars = params
                .get("max_chars")
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    PipelineError::Transform(
                        "`truncate` requires a max_chars parameter".to_string(),
                    )
                })? as usize;
            let text = require_string(value, name)?;
            Ok(Value::String(text.chars().take(max_chars).collect()))
        }
        "youtube_uploads_playlist" => {
            let channel = require_string(value, name)?;
            let rest = channel
                .strip_prefix("UC")
                .or_else(|| channel.strip_prefix("UU"))
                .ok_or_else(|| {
                    PipelineError::Transform(
                        "`youtube_uploads_playlist` needs a UC... channel id".to_string(),
                    )
                })?;
            Ok(Value::String(format!("UU{rest}")))
        }
        _ => Err(PipelineError::Transform(format!(
            "unknown transform `{name}`"
        ))),
    }
}

fn require_string<'a>(value: &'a Value, name: &str) -> Result<&'a str, PipelineError> {
    value
        .as_str()
        .ok_or_else(|| PipelineError::Transform(format!("`{name}` requires a string value")))
}

fn required_param<'a>(params: &'a Value, key: &str) -> Result<&'a str, PipelineError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| PipelineError::Transform(format!("transform parameter `{key}` is required")))
}

fn optional_param<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(Value::as_str)
}

fn separator_param(params: &Value) -> Result<&str, PipelineError> {
    let separator = optional_param(params, "separator").unwrap_or(",");
    if separator.is_empty() {
        return Err(PipelineError::Transform(
            "separator must not be empty".to_string(),
        ));
    }
    Ok(separator)
}

fn scalar_string(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_transforms_work() {
        assert_eq!(
            apply("trim", &json!("  hello  "), &Value::Null).unwrap(),
            json!("hello")
        );
        assert_eq!(
            apply("uppercase", &json!("rust"), &Value::Null).unwrap(),
            json!("RUST")
        );
        assert_eq!(
            apply(
                "regex_replace",
                &json!("a1b2"),
                &json!({
                    "pattern": "[0-9]",
                    "replacement": "-"
                })
            )
            .unwrap(),
            json!("a-b-")
        );
        assert_eq!(
            apply("truncate", &json!("abcdef"), &json!({ "max_chars": 3 })).unwrap(),
            json!("abc")
        );
    }

    #[test]
    fn split_and_join_work() {
        assert_eq!(
            apply("split", &json!("a, b,,c"), &json!({ "separator": "," })).unwrap(),
            json!(["a", "b", "c"])
        );
        assert_eq!(
            apply(
                "join",
                &json!(["a", 2, true]),
                &json!({ "separator": " | " })
            )
            .unwrap(),
            json!("a | 2 | true")
        );
    }

    #[test]
    fn language_detection_is_data() {
        let detected = apply(
            "language_detect",
            &json!("This is a plain English sentence about software."),
            &Value::Null,
        )
        .expect("detect");
        assert!(detected.get("language").is_some());
        assert!(detected.get("confidence").is_some());
    }

    #[test]
    fn invalid_inputs_fail() {
        assert!(apply("trim", &json!(3), &Value::Null).is_err());
        assert!(apply("unknown", &json!("x"), &Value::Null).is_err());
        assert!(apply("regex_replace", &json!("x"), &json!({ "pattern": "[" })).is_err());
        assert!(apply("split", &json!("x"), &json!({ "separator": "" })).is_err());
        assert!(!is_known("unknown"));
        assert!(is_known("trim"));
    }
}
