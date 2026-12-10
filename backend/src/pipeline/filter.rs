use std::cmp::Ordering;

use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{PipelineError, path};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterMode {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operator {
    Exists,
    NotExists,
    Equals,
    NotEquals,
    In,
    NotIn,
    Contains,
    StartsWith,
    EndsWith,
    Regex,
    Gt,
    Gte,
    Lt,
    Lte,
    LengthGt,
    LengthLt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Condition {
    pub path: String,
    pub op: Operator,
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub case_insensitive: bool,
}

impl Condition {
    pub fn validate(&self) -> Result<(), PipelineError> {
        if self.path.trim().is_empty() {
            return Err(PipelineError::Filter(
                "filter path must not be empty".to_string(),
            ));
        }
        match self.op {
            Operator::Exists | Operator::NotExists => {}
            Operator::In | Operator::NotIn => {
                if !self.value.is_array() {
                    return Err(PipelineError::Filter(format!(
                        "`{}` requires an array value",
                        operator_name(self.op)
                    )));
                }
            }
            Operator::Regex => {
                let pattern = self.value.as_str().ok_or_else(|| {
                    PipelineError::Filter("`regex` requires a string value".to_string())
                })?;
                RegexBuilder::new(pattern)
                    .case_insensitive(self.case_insensitive)
                    .build()
                    .map_err(|error| {
                        PipelineError::Filter(format!("invalid filter regex: {error}"))
                    })?;
            }
            Operator::LengthGt | Operator::LengthLt => {
                if self.value.as_u64().is_none() {
                    return Err(PipelineError::Filter(format!(
                        "`{}` requires a non-negative integer value",
                        operator_name(self.op)
                    )));
                }
            }
            _ => {
                if self.value.is_null() && self.op == Operator::Equals {
                    // Comparing to null is valid; other operators reject it
                    // below only when they need a concrete scalar.
                }
            }
        }
        Ok(())
    }

    pub fn matches(&self, item: &Value) -> bool {
        let Some(field) = path::resolve(item, &self.path) else {
            return matches!(self.op, Operator::NotExists);
        };
        match self.op {
            Operator::Exists => true,
            Operator::NotExists => false,
            Operator::Equals => equal(field, &self.value, self.case_insensitive),
            Operator::NotEquals => !equal(field, &self.value, self.case_insensitive),
            Operator::In => self.value.as_array().is_some_and(|values| {
                values
                    .iter()
                    .any(|value| equal(field, value, self.case_insensitive))
            }),
            Operator::NotIn => self.value.as_array().is_none_or(|values| {
                !values
                    .iter()
                    .any(|value| equal(field, value, self.case_insensitive))
            }),
            Operator::Contains => contains(field, &self.value, self.case_insensitive),
            Operator::StartsWith => string_pair(field, &self.value, self.case_insensitive)
                .is_some_and(|(field, needle)| field.starts_with(&needle)),
            Operator::EndsWith => string_pair(field, &self.value, self.case_insensitive)
                .is_some_and(|(field, needle)| field.ends_with(&needle)),
            Operator::Regex => {
                let Some(field) = field.as_str() else {
                    return false;
                };
                let Some(pattern) = self.value.as_str() else {
                    return false;
                };
                RegexBuilder::new(pattern)
                    .case_insensitive(self.case_insensitive)
                    .build()
                    .is_ok_and(|regex| regex.is_match(field))
            }
            Operator::Gt => compare(field, &self.value, self.case_insensitive)
                .is_some_and(|ordering| ordering == Ordering::Greater),
            Operator::Gte => compare(field, &self.value, self.case_insensitive)
                .is_some_and(|ordering| ordering != Ordering::Less),
            Operator::Lt => compare(field, &self.value, self.case_insensitive)
                .is_some_and(|ordering| ordering == Ordering::Less),
            Operator::Lte => compare(field, &self.value, self.case_insensitive)
                .is_some_and(|ordering| ordering != Ordering::Greater),
            Operator::LengthGt => self
                .value
                .as_u64()
                .is_some_and(|limit| length(field).is_some_and(|length| length > limit as usize)),
            Operator::LengthLt => self
                .value
                .as_u64()
                .is_some_and(|limit| length(field).is_some_and(|length| length < limit as usize)),
        }
    }
}

pub fn validate_conditions(
    conditions: &[Condition],
    mode: FilterMode,
) -> Result<(), PipelineError> {
    if conditions.is_empty() {
        return Err(PipelineError::Filter(
            "filter needs at least one condition".to_string(),
        ));
    }
    for condition in conditions {
        condition.validate()?;
    }
    let _ = mode;
    Ok(())
}

pub fn matches(item: &Value, conditions: &[Condition], mode: FilterMode) -> bool {
    match mode {
        FilterMode::All => conditions.iter().all(|condition| condition.matches(item)),
        FilterMode::Any => conditions.iter().any(|condition| condition.matches(item)),
    }
}

pub fn filter(items: &[Value], conditions: &[Condition], mode: FilterMode) -> Vec<Value> {
    items
        .iter()
        .filter(|item| matches(item, conditions, mode))
        .cloned()
        .collect()
}

fn equal(left: &Value, right: &Value, case_insensitive: bool) -> bool {
    match (left, right) {
        (Value::String(left), Value::String(right)) => {
            if case_insensitive {
                left.eq_ignore_ascii_case(right)
            } else {
                left == right
            }
        }
        _ => left == right,
    }
}

fn contains(field: &Value, needle: &Value, case_insensitive: bool) -> bool {
    match field {
        Value::String(field) => needle.as_str().is_some_and(|needle| {
            if case_insensitive {
                field.to_lowercase().contains(&needle.to_lowercase())
            } else {
                field.contains(needle)
            }
        }),
        Value::Array(items) => items
            .iter()
            .any(|item| equal(item, needle, case_insensitive)),
        _ => false,
    }
}

fn string_pair(field: &Value, value: &Value, case_insensitive: bool) -> Option<(String, String)> {
    let field = field.as_str()?.to_string();
    let value = value.as_str()?.to_string();
    if case_insensitive {
        Some((field.to_lowercase(), value.to_lowercase()))
    } else {
        Some((field, value))
    }
}

fn compare(left: &Value, right: &Value, case_insensitive: bool) -> Option<Ordering> {
    if let (Some(left), Some(right)) = (left.as_f64(), right.as_f64()) {
        return left.partial_cmp(&right);
    }
    match (left.as_str(), right.as_str()) {
        (Some(left), Some(right)) if case_insensitive => {
            Some(left.to_lowercase().cmp(&right.to_lowercase()))
        }
        (Some(left), Some(right)) => Some(left.cmp(right)),
        _ => None,
    }
}

fn length(value: &Value) -> Option<usize> {
    match value {
        Value::String(value) => Some(value.chars().count()),
        Value::Array(value) => Some(value.len()),
        Value::Object(value) => Some(value.len()),
        _ => None,
    }
}

fn operator_name(op: Operator) -> &'static str {
    match op {
        Operator::Exists => "exists",
        Operator::NotExists => "not_exists",
        Operator::Equals => "equals",
        Operator::NotEquals => "not_equals",
        Operator::In => "in",
        Operator::NotIn => "not_in",
        Operator::Contains => "contains",
        Operator::StartsWith => "starts_with",
        Operator::EndsWith => "ends_with",
        Operator::Regex => "regex",
        Operator::Gt => "gt",
        Operator::Gte => "gte",
        Operator::Lt => "lt",
        Operator::Lte => "lte",
        Operator::LengthGt => "length_gt",
        Operator::LengthLt => "length_lt",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn condition(path: &str, op: Operator, value: Value) -> Condition {
        Condition {
            path: path.to_string(),
            op,
            value,
            case_insensitive: false,
        }
    }

    #[test]
    fn filters_missing_null_false_and_zero() {
        let item = json!({ "present": null, "active": false, "count": 0 });
        assert!(condition("present", Operator::Exists, json!(null)).matches(&item));
        assert!(!condition("missing", Operator::Exists, json!(null)).matches(&item));
        assert!(condition("missing", Operator::NotExists, json!(null)).matches(&item));
        assert!(condition("active", Operator::Equals, json!(false)).matches(&item));
        assert!(condition("count", Operator::Equals, json!(0)).matches(&item));
        assert!(condition("present", Operator::Equals, json!(null)).matches(&item));
    }

    #[test]
    fn filters_strings_arrays_and_case() {
        let item = json!({ "tags": ["Rust", "News"], "title": "Hello World" });
        assert!(
            condition("tags", Operator::Contains, json!("rust"))
                .matches(&json!({ "tags": ["rust"] }))
        );
        assert!(
            Condition {
                case_insensitive: true,
                ..condition("tags", Operator::Contains, json!("rust"))
            }
            .matches(&item)
        );
        assert!(
            Condition {
                case_insensitive: true,
                ..condition("title", Operator::StartsWith, json!("hello"))
            }
            .matches(&item)
        );
        assert!(condition("title", Operator::Regex, json!("^Hello")).matches(&item));
    }

    #[test]
    fn filters_numbers_and_lengths() {
        let item = json!({ "score": 10, "tags": ["a", "b"] });
        assert!(condition("score", Operator::Gt, json!(9)).matches(&item));
        assert!(condition("score", Operator::Gte, json!(10)).matches(&item));
        assert!(condition("score", Operator::Lt, json!(11)).matches(&item));
        assert!(condition("tags", Operator::LengthGt, json!(1)).matches(&item));
        assert!(condition("tags", Operator::LengthLt, json!(3)).matches(&item));
    }

    #[test]
    fn all_any_and_validation() {
        let items = vec![
            json!({ "kind": "story", "deleted": false }),
            json!({ "kind": "comment", "deleted": false }),
            json!({ "kind": "story", "deleted": true }),
        ];
        let conditions = vec![
            condition("kind", Operator::In, json!(["story", "job"])),
            condition("deleted", Operator::Equals, json!(false)),
        ];
        assert_eq!(filter(&items, &conditions, FilterMode::All).len(), 1);
        assert_eq!(filter(&items, &conditions, FilterMode::Any).len(), 3);

        let bad = condition("kind", Operator::In, json!("story"));
        assert!(bad.validate().is_err());
        assert!(validate_conditions(&[], FilterMode::All).is_err());
    }

    #[test]
    fn missing_fields_fail_negative_conditions() {
        let item = json!({ "kind": "story" });
        assert!(!condition("missing", Operator::NotEquals, json!("x")).matches(&item));
        assert!(!condition("missing", Operator::NotIn, json!(["x"])).matches(&item));
    }
}
