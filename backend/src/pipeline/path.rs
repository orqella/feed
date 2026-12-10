use serde_json::Value;

/// Resolve a pipeline path against a JSON value.
///
/// A path beginning with `/` is treated as a JSON Pointer. Otherwise it is a
/// dotted path. Numeric segments select array indices when the current value is
/// an array. A backslash escapes a literal dot or backslash in a dotted path.
pub fn resolve<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let path = path.trim();
    if path.is_empty() {
        return Some(root);
    }
    if path.starts_with('/') {
        return root.pointer(path);
    }

    let parts = split_dotted(path)?;
    let mut current = root;
    for part in parts {
        if part.is_empty() {
            return None;
        }
        current = match current {
            Value::Object(map) => map.get(&part)?,
            Value::Array(items) => items.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

/// Resolve a path and return its string representation. Strings are returned
/// as-is; numbers and booleans use their JSON spelling. Arrays, objects, and
/// null do not have a scalar string form.
pub fn resolve_string(root: &Value, path: &str) -> Option<String> {
    resolve(root, path).and_then(scalar_string)
}

pub fn scalar_string(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

/// Resolve a step/config reference such as `config.params.url` or
/// `page.data.items`. The first segment is returned unchanged so callers can
/// decide whether it names a special namespace or a step.
pub fn first_segment(path: &str) -> Option<&str> {
    let path = path.trim();
    if path.is_empty() || path.starts_with('/') {
        return None;
    }
    let end = path.find('.').unwrap_or(path.len());
    Some(&path[..end])
}

fn split_dotted(path: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in path.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '.' => {
                parts.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if escaped {
        return None;
    }
    parts.push(current);
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_dotted_paths_objects_and_arrays() {
        let value = json!({
            "data": {
                "items": [
                    { "id": 7, "user": { "name": "Ada" } },
                    { "id": 8 }
                ],
                "empty": null,
                "active": false,
                "count": 0
            }
        });

        assert_eq!(
            resolve(&value, "data.items.0.user.name")
                .and_then(scalar_string)
                .as_deref(),
            Some("Ada")
        );
        assert_eq!(
            resolve(&value, "data.items.1.id")
                .and_then(scalar_string)
                .as_deref(),
            Some("8")
        );
        assert!(resolve(&value, "data.empty").is_some());
        assert!(resolve(&value, "data.missing").is_none());
        assert!(resolve(&value, "data.items.9").is_none());
    }

    #[test]
    fn resolves_json_pointers_and_escaped_keys() {
        let value = json!({
            "data": { "items": [{ "id": 3 }] },
            "a.b": { "c": 4 },
            "a/b": 5
        });

        assert_eq!(
            resolve(&value, "/data/items/0/id")
                .and_then(scalar_string)
                .as_deref(),
            Some("3")
        );
        assert_eq!(
            resolve(&value, r"a\.b.c")
                .and_then(scalar_string)
                .as_deref(),
            Some("4")
        );
        assert_eq!(
            resolve(&value, "/a~1b").and_then(scalar_string).as_deref(),
            Some("5")
        );
    }

    #[test]
    fn empty_path_is_the_root() {
        let value = json!({ "ok": true });
        assert_eq!(resolve(&value, "").expect("root"), &value);
        assert_eq!(resolve(&value, "   ").expect("root"), &value);
    }

    #[test]
    fn first_segment_is_stable() {
        assert_eq!(first_segment("config.params.url"), Some("config"));
        assert_eq!(first_segment("page.data"), Some("page"));
        assert_eq!(first_segment("/data/items"), None);
        assert_eq!(first_segment(""), None);
    }
}
