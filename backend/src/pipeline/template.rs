use serde_json::Value;

use super::{PipelineError, path};

/// A parsed `{path}` template. Parsing happens once so a template cannot be
/// re-expanded by a substituted value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Literal(String),
    Variable(String),
}

impl Template {
    pub fn parse(input: &str) -> Result<Self, PipelineError> {
        let mut parts = Vec::new();
        let mut literal = String::new();
        let chars: Vec<char> = input.chars().collect();
        let mut index = 0;

        while index < chars.len() {
            match chars[index] {
                '{' if chars.get(index + 1) == Some(&'{') => {
                    literal.push('{');
                    index += 2;
                }
                '{' => {
                    flush_literal(&mut parts, &mut literal);
                    let Some(end) = chars[index + 1..]
                        .iter()
                        .position(|ch| *ch == '}')
                        .map(|offset| index + 1 + offset)
                    else {
                        return Err(PipelineError::Template(
                            "unmatched `{` in template".to_string(),
                        ));
                    };
                    let path: String = chars[index + 1..end].iter().collect();
                    let path = path.trim();
                    if path.is_empty() {
                        return Err(PipelineError::Template(
                            "empty variable in template".to_string(),
                        ));
                    }
                    parts.push(Part::Variable(path.to_string()));
                    index = end + 1;
                }
                '}' if chars.get(index + 1) == Some(&'}') => {
                    literal.push('}');
                    index += 2;
                }
                '}' => {
                    return Err(PipelineError::Template(
                        "unmatched `}` in template".to_string(),
                    ));
                }
                ch => {
                    literal.push(ch);
                    index += 1;
                }
            }
        }
        flush_literal(&mut parts, &mut literal);
        Ok(Self { parts })
    }

    /// The variable path when the template is exactly one placeholder. This is
    /// used for typed JSON substitution.
    pub fn single_variable(&self) -> Option<&str> {
        match self.parts.as_slice() {
            [Part::Variable(path)] => Some(path),
            _ => None,
        }
    }

    pub fn render_string(&self, vars: &Value) -> Result<String, PipelineError> {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Literal(value) => out.push_str(value),
                Part::Variable(path) => {
                    let value = path::resolve(vars, path).ok_or_else(|| {
                        PipelineError::Template(format!("variable `{path}` was not found"))
                    })?;
                    out.push_str(&value_to_string(value, path)?);
                }
            }
        }
        Ok(out)
    }

    /// Render a JSON value. A template that is exactly one placeholder returns
    /// the referenced value with its type intact; a mixed string returns a
    /// string.
    pub fn render_json(&self, vars: &Value) -> Result<Value, PipelineError> {
        if let Some(path) = self.single_variable() {
            return path::resolve(vars, path).cloned().ok_or_else(|| {
                PipelineError::Template(format!("variable `{path}` was not found"))
            });
        }
        Ok(Value::String(self.render_string(vars)?))
    }

    /// Render a string, returning `None` for an empty result. This preserves
    /// the old JSON mapping behavior for optional URL/title templates.
    pub fn render_optional_string(&self, vars: &Value) -> Result<Option<String>, PipelineError> {
        let rendered = self.render_string(vars)?;
        Ok((!rendered.is_empty()).then_some(rendered))
    }
}

fn flush_literal(parts: &mut Vec<Part>, literal: &mut String) {
    if !literal.is_empty() {
        parts.push(Part::Literal(std::mem::take(literal)));
    }
}

fn value_to_string(value: &Value, path: &str) -> Result<String, PipelineError> {
    match value {
        Value::String(value) => Ok(value.clone()),
        Value::Number(value) => Ok(value.to_string()),
        Value::Bool(value) => Ok(value.to_string()),
        Value::Null => Ok(String::new()),
        Value::Array(_) | Value::Object(_) => Err(PipelineError::Template(format!(
            "variable `{path}` is not a scalar"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vars() -> Value {
        json!({
            "config": { "params": { "name": "Ada", "count": 3, "flag": true } },
            "page": { "cursor": "abc" }
        })
    }

    #[test]
    fn renders_literals_variables_and_escaped_braces() {
        let template = Template::parse("Hello {config.params.name}, {{literal}} {page.cursor}")
            .expect("template");
        assert_eq!(
            template.render_string(&vars()).expect("render"),
            "Hello Ada, {literal} abc"
        );
    }

    #[test]
    fn renders_typed_json_for_a_single_placeholder() {
        let template = Template::parse("{config.params.count}").expect("template");
        assert_eq!(template.render_json(&vars()).expect("render"), json!(3));
        let template = Template::parse("count={config.params.count}").expect("template");
        assert_eq!(
            template.render_json(&vars()).expect("render"),
            json!("count=3")
        );
    }

    #[test]
    fn missing_variables_fail_instead_of_rendering_empty_text() {
        let template = Template::parse("{config.params.missing}").expect("template");
        assert!(template.render_string(&vars()).is_err());
    }

    #[test]
    fn arrays_and_objects_are_not_scalar_strings() {
        let template = Template::parse("{config.params}").expect("template");
        assert!(template.render_string(&vars()).is_err());
        assert_eq!(
            template.render_json(&vars()).expect("typed"),
            vars()["config"]["params"]
        );
    }

    #[test]
    fn empty_and_optional_results() {
        let template = Template::parse("").expect("template");
        assert_eq!(template.render_string(&Value::Null).expect("render"), "");
        assert_eq!(
            template
                .render_optional_string(&Value::Null)
                .expect("render"),
            None
        );
    }

    #[test]
    fn rejects_unmatched_braces_and_empty_variables() {
        assert!(Template::parse("hello {").is_err());
        assert!(Template::parse("hello }").is_err());
        assert!(Template::parse("{}").is_err());
    }
}
