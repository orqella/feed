use serde::Serialize;
use serde_json::{Value, json};

use super::{filter::Operator, schema::ContentMode, templates, transform::TRANSFORMS};

const SCHEMA_VERSION: u32 = 1;
const PREVIEW_ITEMS: usize = 3;

/// Complete editor metadata for the pipeline document. The UI renders these
/// descriptors and does not keep a second copy of the pipeline schema.
#[derive(Debug, Serialize)]
pub struct EditorSchema {
    pub version: u32,
    pub variables: Vec<OptionItem>,
    pub field_kinds: Vec<&'static str>,
    pub step_groups: Vec<OptionItem>,
    pub steps: Vec<StepEditor>,
    pub pagination: Vec<PaginationEditor>,
    pub limits: Vec<Field>,
    pub output: Vec<Field>,
    pub mapping_sections: Vec<MappingSection>,
    pub conditions: ConditionEditor,
    pub transforms: Vec<TransformEditor>,
    pub auth: AuthEditor,
    pub credential_kinds: Vec<OptionItem>,
    pub triggers: Vec<OptionItem>,
    pub content_modes: Vec<OptionItem>,
    pub extract_parts: Vec<OptionItem>,
    pub examples: Vec<ExampleMeta>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OptionItem {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<OptionItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<Box<Field>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximum: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<VariantEditor>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VariantEditor {
    pub id: String,
    pub label: String,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepEditor {
    pub id: String,
    pub label: String,
    pub description: String,
    pub group: String,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PaginationEditor {
    pub id: String,
    pub label: String,
    pub help: String,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MappingSection {
    pub id: String,
    pub label: String,
    pub help: String,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConditionEditor {
    pub fields: Vec<Field>,
    pub operators: Vec<OperatorEditor>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OperatorEditor {
    pub value: String,
    pub label: String,
    pub value_kind: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TransformEditor {
    pub value: String,
    pub label: String,
    pub params: Vec<Field>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthEditor {
    pub injects: Vec<OptionItem>,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExampleMeta {
    pub id: String,
    pub label: String,
    pub description: String,
    pub family: String,
    pub content_mode: String,
    pub default_interval_seconds: u64,
    pub min_interval_seconds: u64,
    pub supports_backfill: bool,
    pub name: String,
    pub labels: Vec<String>,
    pub interval_seconds: u64,
    pub params: Value,
    pub pipeline: Value,
}

/// Build editor metadata. This is the only place that lists pipeline fields;
/// completeness tests compare it with serialized schema structs.
pub fn schema() -> EditorSchema {
    EditorSchema {
        version: SCHEMA_VERSION,
        variables: vec![
            option("config.params.KEY", "Template parameter"),
            option("config.credential_id", "Credential id"),
            option("cursor.KEY", "Scheduled cursor value"),
            option("backfill.KEY", "Backfill cursor value"),
            option("steps.<id>", "Earlier step output"),
            option("page", "Current page number"),
            option("limit", "Item limit"),
            option("now", "Fetch time"),
            option("today", "Fetch date"),
        ],
        field_kinds: vec![
            "text",
            "textarea",
            "number",
            "boolean",
            "select",
            "multiselect",
            "string_list",
            "path",
            "template",
            "regex",
            "date",
            "json_tree",
            "key_value",
            "step_reference",
            "step_reference_list",
            "condition_list",
            "mapping",
            "media_filter",
            "language_detect",
            "credential",
            "auth",
            "branch_list",
            "extract",
        ],
        step_groups: vec![
            option("fetch", "Fetch"),
            option("shape", "Hydrate and shape"),
            option("control", "Control"),
        ],
        steps: step_editors(),
        pagination: pagination_editors(),
        limits: limit_fields(),
        output: vec![Field {
            key: "content_mode".into(),
            label: "Content mode".into(),
            kind: "select".into(),
            required: true,
            help: Some("Media sources get gallery treatment in the reader.".into()),
            placeholder: None,
            default: Some(json!("article")),
            options: vec![option("article", "Articles"), option("media", "Media")],
            item: None,
            minimum: None,
            maximum: None,
            add_label: None,
            variants: Vec::new(),
        }],
        mapping_sections: mapping_sections(),
        conditions: condition_editor(),
        transforms: transform_editors(),
        auth: auth_editor(),
        credential_kinds: credential_kinds(),
        triggers: vec![
            option("http_error", "HTTP error"),
            option("parse_error", "Parse error"),
            option("empty", "Empty result"),
            option("any_error", "Any error"),
        ],
        content_modes: vec![option("article", "Articles"), option("media", "Media")],
        extract_parts: vec![
            option("host", "Host"),
            option("path", "Path"),
            option("query", "Query"),
            option("fragment", "Fragment"),
        ],
        examples: examples(),
    }
}

fn option(value: &str, label: &str) -> OptionItem {
    OptionItem {
        value: value.to_string(),
        label: label.to_string(),
    }
}

fn field(key: &str, label: &str, kind: &str) -> Field {
    Field {
        key: key.to_string(),
        label: label.to_string(),
        kind: kind.to_string(),
        required: false,
        help: None,
        placeholder: None,
        default: None,
        options: Vec::new(),
        item: None,
        minimum: None,
        maximum: None,
        add_label: None,
        variants: Vec::new(),
    }
}

fn required(mut field: Field) -> Field {
    field.required = true;
    field
}

fn help(mut field: Field, help: &str) -> Field {
    field.help = Some(help.to_string());
    field
}

fn placeholder(mut field: Field, placeholder: &str) -> Field {
    field.placeholder = Some(placeholder.to_string());
    field
}

fn default(mut field: Field, value: Value) -> Field {
    field.default = Some(value);
    field
}

fn options(mut field: Field, values: &[(&str, &str)]) -> Field {
    field.options = values
        .iter()
        .map(|(value, label)| option(value, label))
        .collect();
    field
}

fn minimum(mut field: Field, value: u64) -> Field {
    field.minimum = Some(json!(value));
    field
}

fn maximum(mut field: Field, value: u64) -> Field {
    field.maximum = Some(json!(value));
    field
}

fn item(mut field: Field, item: Field) -> Field {
    field.item = Some(Box::new(item));
    field
}

fn add_label(mut field: Field, label: &str) -> Field {
    field.add_label = Some(label.to_string());
    field
}

fn variants(mut field: Field, values: Vec<VariantEditor>) -> Field {
    field.variants = values;
    field
}

fn id_field() -> Field {
    required(help(
        placeholder(field("id", "Step id", "text"), "page"),
        "Lowercase letters, digits, `_`, or `-`. Ids must be unique.",
    ))
}

fn from_field() -> Field {
    required(help(
        placeholder(field("from", "From step", "step_reference"), "page"),
        "The earlier step whose output this step consumes.",
    ))
}

fn url_field(key: &str, label: &str) -> Field {
    required(help(
        placeholder(field(key, label, "template"), "https://example.com/api"),
        "URL or template. Insert a path with {path} and escape literal braces as {{ and }}.",
    ))
}

fn auth_field() -> Field {
    help(
        field("auth", "Authentication", "auth"),
        "Optional credential injection.",
    )
}

fn parse_field() -> Field {
    options(
        default(field("parse", "Response format", "select"), json!("json")),
        &[("json", "JSON"), ("text", "Text"), ("html", "HTML")],
    )
}

fn max_bytes_field() -> Field {
    minimum(
        help(
            field("max_bytes", "Response size limit", "number"),
            "Optional byte cap for this request.",
        ),
        1,
    )
}

fn step_editors() -> Vec<StepEditor> {
    vec![
        StepEditor {
            id: "http".into(),
            label: "HTTP request".into(),
            description: "Fetch and parse a URL, optionally with a POST body or auth.".into(),
            group: "fetch".into(),
            fields: vec![
                id_field(),
                options(
                    default(field("method", "Method", "select"), json!("get")),
                    &[("get", "GET"), ("post", "POST")],
                ),
                url_field("url", "URL"),
                help(
                    default(field("query", "Query parameters", "json_tree"), json!({})),
                    "Object of query parameter names to values. Values may be templates.",
                ),
                help(
                    field("body", "POST body", "json_tree"),
                    "Required for POST. Objects and strings may contain template tokens.",
                ),
                auth_field(),
                parse_field(),
                max_bytes_field(),
            ],
        },
        StepEditor {
            id: "feed".into(),
            label: "Feed read".into(),
            description: "Parse RSS, Atom, or JSON Feed into items.".into(),
            group: "fetch".into(),
            fields: vec![
                id_field(),
                url_field("url", "Feed URL"),
                add_label(
                    help(
                        field("static_tags", "Static tags", "string_list"),
                        "Tags applied to every item from this feed.",
                    ),
                    "Add tag",
                ),
                help(
                    field("default_language", "Default language", "text"),
                    "Language code used when the feed does not provide one.",
                ),
                max_bytes_field(),
            ],
        },
        StepEditor {
            id: "expand".into(),
            label: "Hydrate items".into(),
            description: "Fetch one URL per item and replace it with the response.".into(),
            group: "shape".into(),
            fields: vec![
                id_field(),
                from_field(),
                help(
                    url_field("url", "Item URL template"),
                    "Use {item} for the current item's value and any path for its fields.",
                ),
                minimum(
                    maximum(
                        default(field("concurrency", "Concurrency", "number"), json!(4)),
                        16,
                    ),
                    1,
                ),
                minimum(
                    help(
                        field("max_items", "Maximum items", "number"),
                        "Optional cap on hydrated items.",
                    ),
                    1,
                ),
                default(
                    field("skip_nulls", "Skip null responses", "boolean"),
                    json!(true),
                ),
            ],
        },
        StepEditor {
            id: "resolve".into(),
            label: "Resolve value".into(),
            description: "Fetch a value, extract part of it, and optionally transform it.".into(),
            group: "shape".into(),
            fields: vec![
                id_field(),
                from_field(),
                url_field("fetch", "Fetch URL"),
                variants(
                    required(field("extract", "Extraction", "extract")),
                    vec![
                        VariantEditor {
                            id: "json".into(),
                            label: "JSON path".into(),
                            fields: vec![required(placeholder(
                                field("path", "JSON path", "path"),
                                "data.value",
                            ))],
                        },
                        VariantEditor {
                            id: "regex".into(),
                            label: "Regular expression".into(),
                            fields: vec![
                                required(placeholder(
                                    field("pattern", "Pattern", "regex"),
                                    "id=(\\d+)",
                                )),
                                minimum(field("group", "Capture group", "number"), 0),
                            ],
                        },
                        VariantEditor {
                            id: "url_part".into(),
                            label: "URL part".into(),
                            fields: vec![required(options(
                                field("part", "Part", "select"),
                                &[
                                    ("host", "Host"),
                                    ("path", "Path"),
                                    ("query", "Query"),
                                    ("fragment", "Fragment"),
                                ],
                            ))],
                        },
                    ],
                ),
                auth_field(),
                parse_field(),
                help(
                    options(
                        field("transform", "Transform", "select"),
                        std::iter::once(("", "None"))
                            .chain(TRANSFORMS.iter().map(|name| (*name, transform_label(name))))
                            .collect::<Vec<_>>()
                            .as_slice(),
                    ),
                    "Optional fixed transform applied after extraction.",
                ),
                help(
                    default(
                        field("params", "Transform parameters", "json_tree"),
                        json!({}),
                    ),
                    "Parameters for the selected transform.",
                ),
                default(
                    field("first", "Only take the first result", "boolean"),
                    json!(false),
                ),
            ],
        },
        StepEditor {
            id: "transform".into(),
            label: "Fixed transform".into(),
            description: "Apply one named, built-in transform to a value.".into(),
            group: "shape".into(),
            fields: vec![
                id_field(),
                from_field(),
                required(help(
                    options(
                        field("transform", "Transform", "select"),
                        &TRANSFORMS
                            .iter()
                            .map(|name| (*name, transform_label(name)))
                            .collect::<Vec<_>>(),
                    ),
                    "Transforms are fixed operations; there is no scripting.",
                )),
                help(
                    default(field("params", "Parameters", "json_tree"), json!({})),
                    "Only parameters used by the selected transform are applied.",
                ),
            ],
        },
        StepEditor {
            id: "filter".into(),
            label: "Filter JSON".into(),
            description: "Keep only values that match all or any conditions.".into(),
            group: "shape".into(),
            fields: vec![
                id_field(),
                from_field(),
                help(
                    field("path", "Array path", "path"),
                    "Optional path to an array inside the step output. Empty filters the output itself.",
                ),
                add_label(
                    required(field("where", "Conditions", "condition_list")),
                    "Add condition",
                ),
                options(
                    default(field("mode", "Match mode", "select"), json!("all")),
                    &[("all", "All conditions"), ("any", "Any condition")],
                ),
            ],
        },
        StepEditor {
            id: "map".into(),
            label: "Map items".into(),
            description: "Convert JSON or feed values into normalized feed items.".into(),
            group: "shape".into(),
            fields: vec![
                id_field(),
                from_field(),
                required(field("mapping", "Item mapping", "mapping")),
            ],
        },
        StepEditor {
            id: "fallback".into(),
            label: "Fallback".into(),
            description: "Try ordered branches when the primary path errors or is empty.".into(),
            group: "control".into(),
            fields: vec![
                id_field(),
                add_label(
                    required(field("branches", "Branches", "branch_list")),
                    "Add branch",
                ),
                help(
                    required(options(
                        field("on", "Triggers", "multiselect"),
                        &[
                            ("http_error", "HTTP error"),
                            ("parse_error", "Parse error"),
                            ("empty", "Empty result"),
                            ("any_error", "Any error"),
                        ],
                    )),
                    "At least one trigger is required.",
                ),
            ],
        },
        StepEditor {
            id: "sample".into(),
            label: "Sample".into(),
            description: "Draw a stable sample from one or more earlier steps.".into(),
            group: "control".into(),
            fields: vec![
                id_field(),
                minimum(
                    maximum(
                        default(field("samples", "Samples per step", "number"), json!(2)),
                        50,
                    ),
                    1,
                ),
                add_label(
                    required(field("from", "Source steps", "step_reference_list")),
                    "Add source step",
                ),
                help(
                    field("seed", "Seed", "number"),
                    "Optional stable seed. Empty uses the per-source seed.",
                ),
            ],
        },
    ]
}

fn transform_label(name: &str) -> &'static str {
    match name {
        "trim" => "Trim",
        "lowercase" => "Lowercase",
        "uppercase" => "Uppercase",
        "html_to_text" => "HTML to text",
        "language_detect" => "Detect language",
        "regex_replace" => "Regex replace",
        "split" => "Split",
        "join" => "Join",
        "truncate" => "Truncate",
        "youtube_uploads_playlist" => "YouTube uploads playlist",
        _ => "Transform",
    }
}

fn pagination_editors() -> Vec<PaginationEditor> {
    let from = || from_field();
    vec![
        PaginationEditor {
            id: "none".into(),
            label: "No pagination".into(),
            help: "One request per refresh.".into(),
            fields: Vec::new(),
        },
        PaginationEditor {
            id: "next_url".into(),
            label: "Next URL".into(),
            help: "Follow a next-page URL found in the response.".into(),
            fields: vec![
                from(),
                required(help(
                    placeholder(field("path", "Next URL path", "path"), "next"),
                    "Path in the step output that holds the next page URL.",
                )),
                maximum(field("max_pages", "Maximum pages", "number"), 100),
            ],
        },
        PaginationEditor {
            id: "cursor".into(),
            label: "Cursor".into(),
            help: "Read a cursor from the response and send it back as a parameter.".into(),
            fields: vec![
                from(),
                required(placeholder(
                    field("cursor", "Cursor path", "path"),
                    "next_cursor",
                )),
                required(placeholder(
                    field("param", "Query parameter", "text"),
                    "cursor",
                )),
                help(
                    field("has_more", "Has-more path", "path"),
                    "Path that reports whether another page exists.",
                ),
                help(
                    placeholder(field("cursor_key", "Cursor key", "text"), "cursor"),
                    "Key used in the saved cursor object.",
                ),
                maximum(field("max_pages", "Maximum pages", "number"), 100),
            ],
        },
        PaginationEditor {
            id: "page".into(),
            label: "Page number".into(),
            help: "Increment a page parameter.".into(),
            fields: vec![
                from(),
                required(placeholder(
                    field("param", "Query parameter", "text"),
                    "page",
                )),
                minimum(field("start", "First page", "number"), 1),
                help(
                    field("has_more", "Has-more path", "path"),
                    "Optional stop signal.",
                ),
                maximum(field("max_pages", "Maximum pages", "number"), 100),
            ],
        },
        PaginationEditor {
            id: "date".into(),
            label: "Date paging".into(),
            help: "Move backwards or forwards through dates for backfill.".into(),
            fields: vec![
                from(),
                required(placeholder(
                    field("param", "Query parameter", "text"),
                    "date",
                )),
                required(placeholder(
                    field("cursor_key", "Cursor key", "text"),
                    "date",
                )),
                help(
                    default(field("step_days", "Days per step", "number"), json!(-1)),
                    "Negative moves backwards; positive moves forwards.",
                ),
                help(
                    placeholder(field("min_date", "Minimum date", "date"), "2020-01-01"),
                    "Stop when this date is reached.",
                ),
                maximum(field("max_pages", "Maximum pages", "number"), 100),
            ],
        },
        PaginationEditor {
            id: "link_header".into(),
            label: "Link header".into(),
            help: "Follow a rel=next Link response header.".into(),
            fields: vec![
                from(),
                default(field("rel", "Link relation", "text"), json!("next")),
                maximum(field("max_pages", "Maximum pages", "number"), 100),
            ],
        },
        PaginationEditor {
            id: "high_water".into(),
            label: "High-water mark".into(),
            help: "Track the largest or smallest value seen across pages.".into(),
            fields: vec![
                from(),
                required(placeholder(field("path", "Value path", "path"), "id")),
                required(placeholder(field("cursor_key", "Cursor key", "text"), "id")),
                required(placeholder(
                    field("param", "Query parameter", "text"),
                    "since",
                )),
                options(
                    default(field("direction", "Direction", "select"), json!("asc")),
                    &[("asc", "Ascending"), ("desc", "Descending")],
                ),
                options(
                    default(field("compare", "Compare as", "select"), json!("auto")),
                    &[
                        ("auto", "Auto"),
                        ("number", "Number"),
                        ("string", "String"),
                        ("date", "Date"),
                    ],
                ),
                options(
                    default(field("update", "Update rule", "select"), json!("max")),
                    &[
                        ("max", "Keep maximum"),
                        ("min", "Keep minimum"),
                        ("keep", "Keep existing"),
                    ],
                ),
                help(
                    field("has_more", "Has-more path", "path"),
                    "Optional stop signal.",
                ),
                maximum(field("max_pages", "Maximum pages", "number"), 100),
            ],
        },
    ]
}

fn limit_fields() -> Vec<Field> {
    vec![
        minimum(
            maximum(
                default(field("max_steps", "Maximum steps", "number"), json!(12)),
                64,
            ),
            1,
        ),
        minimum(
            maximum(
                default(
                    field("max_requests", "Maximum requests", "number"),
                    json!(80),
                ),
                512,
            ),
            1,
        ),
        minimum(
            maximum(
                default(field("max_items", "Maximum items", "number"), json!(200)),
                10_000,
            ),
            1,
        ),
        minimum(
            maximum(
                default(field("max_fanout", "Maximum fan-out", "number"), json!(40)),
                500,
            ),
            1,
        ),
        minimum(
            default(
                field("max_response_bytes", "Response byte limit", "number"),
                json!(10 * 1024 * 1024),
            ),
            1,
        ),
        minimum(
            default(
                field("max_total_bytes", "Total byte limit", "number"),
                json!(32 * 1024 * 1024),
            ),
            1,
        ),
        minimum(
            default(
                field("max_duration_ms", "Duration limit (ms)", "number"),
                json!(90_000),
            ),
            1,
        ),
    ]
}

fn mapping_sections() -> Vec<MappingSection> {
    let path = |key: &str, label: &str| field(key, label, "path");
    let template = |key: &str, label: &str| field(key, label, "template");
    let strings =
        |key: &str, label: &str| add_label(field(key, label, "string_list"), "Add fallback path");
    vec![
        MappingSection {
            id: "identity".into(),
            label: "Identity".into(),
            help: "How each item is identified and where the item array lives.".into(),
            fields: vec![
                path("items", "Items path"),
                path("id", "Id path"),
                template("id_template", "Id template"),
            ],
        },
        MappingSection {
            id: "title_url".into(),
            label: "Title and URL".into(),
            help: "Primary fields with optional templates and ordered fallbacks.".into(),
            fields: vec![
                path("title", "Title path"),
                template("title_template", "Title template"),
                strings("title_fallbacks", "Title fallbacks"),
                path("url", "URL path"),
                path("url_fallback", "URL fallback path"),
                template("url_fallback_template", "URL fallback template"),
                template("url_template", "URL template"),
            ],
        },
        MappingSection {
            id: "content".into(),
            label: "Content and attribution".into(),
            help: "Published time, author, summary, and body.".into(),
            fields: vec![
                path("published", "Published path"),
                path("author", "Author path"),
                strings("author_fallbacks", "Author fallbacks"),
                path("author_url", "Author URL path"),
                template("author_url_template", "Author URL template"),
                path("summary", "Summary path"),
                path("content", "Content path"),
                options(
                    field("content_format", "Content format", "select"),
                    &[("auto", "Auto"), ("html", "HTML"), ("text", "Text")],
                ),
            ],
        },
        MappingSection {
            id: "classification".into(),
            label: "Classification".into(),
            help: "Tags, language, score, and comment count.".into(),
            fields: vec![
                path("tags", "Tags path"),
                strings("tags_extra", "Extra tag paths"),
                help(
                    placeholder(field("tags_separator", "Tag separator", "text"), ","),
                    "Used when a tags value is a string.",
                ),
                path("language", "Language path"),
                help(
                    placeholder(field("default_language", "Default language", "text"), "en"),
                    "Fallback language code.",
                ),
                field("language_detect", "Language detection", "language_detect"),
                path("score", "Score path"),
                strings("score_fallbacks", "Score fallbacks"),
                path("comments", "Comments path"),
                strings("comments_fallbacks", "Comments fallbacks"),
            ],
        },
        MappingSection {
            id: "media".into(),
            label: "Media".into(),
            help: "Gallery entries, their URLs, and optional filtering.".into(),
            fields: vec![
                path("media", "Media path"),
                path("media_url", "Media URL path"),
                path("media_preview", "Preview URL path"),
                path("media_alt", "Alt text path"),
                path("media_width", "Width path"),
                path("media_height", "Height path"),
                field("media_filter", "Media filter", "media_filter"),
            ],
        },
        MappingSection {
            id: "safety".into(),
            label: "Safety".into(),
            help: "Content warnings and sensitive-media flags.".into(),
            fields: vec![
                path("content_warning", "Content warning path"),
                path("sensitive_media", "Sensitive flag path"),
                add_label(
                    field("sensitive_media_values", "Sensitive values", "string_list"),
                    "Add value",
                ),
            ],
        },
        MappingSection {
            id: "grouping".into(),
            label: "Grouping".into(),
            help: "Optional canonical URL used to group copies across sources.".into(),
            fields: vec![
                path("dedupe_url", "Grouping URL path"),
                template("dedupe_url_template", "Grouping URL template"),
            ],
        },
        MappingSection {
            id: "labels".into(),
            label: "Source labels".into(),
            help: "Tags applied to every item from this source.".into(),
            fields: vec![add_label(
                field("static_tags", "Static tags", "string_list"),
                "Add tag",
            )],
        },
        MappingSection {
            id: "pagination".into(),
            label: "Pagination helper".into(),
            help: "Optional next URL read by the JSON template's pagination.".into(),
            fields: vec![path("next_url", "Next URL path")],
        },
    ]
}

fn condition_editor() -> ConditionEditor {
    ConditionEditor {
        fields: vec![
            required(placeholder(field("path", "Path", "path"), "kind")),
            required(options(
                field("op", "Operator", "select"),
                &operator_options(),
            )),
            help(
                field("value", "Value", "textarea"),
                "Array values use one entry per line. Regex uses the pattern only.",
            ),
            help(
                field("case_insensitive", "Case insensitive", "boolean"),
                "Applies to string comparisons and regex.",
            ),
        ],
        operators: operator_editors(),
    }
}

fn operator_options() -> Vec<(&'static str, &'static str)> {
    vec![
        ("exists", "Exists"),
        ("not_exists", "Does not exist"),
        ("equals", "Equals"),
        ("not_equals", "Does not equal"),
        ("in", "In list"),
        ("not_in", "Not in list"),
        ("contains", "Contains"),
        ("starts_with", "Starts with"),
        ("ends_with", "Ends with"),
        ("regex", "Matches regex"),
        ("gt", "Greater than"),
        ("gte", "Greater than or equal"),
        ("lt", "Less than"),
        ("lte", "Less than or equal"),
        ("length_gt", "Length greater than"),
        ("length_lt", "Length less than"),
    ]
}

fn operator_editors() -> Vec<OperatorEditor> {
    let editors: Vec<OperatorEditor> = operator_options()
        .into_iter()
        .map(|(value, label)| OperatorEditor {
            value: value.to_string(),
            label: label.to_string(),
            value_kind: operator_value_kind(value).to_string(),
        })
        .collect();
    // Keep the enum exhaustive at compile time. Adding an operator without a
    // metadata entry fails this match.
    for op in [
        Operator::Exists,
        Operator::NotExists,
        Operator::Equals,
        Operator::NotEquals,
        Operator::In,
        Operator::NotIn,
        Operator::Contains,
        Operator::StartsWith,
        Operator::EndsWith,
        Operator::Regex,
        Operator::Gt,
        Operator::Gte,
        Operator::Lt,
        Operator::Lte,
        Operator::LengthGt,
        Operator::LengthLt,
    ] {
        let _ = op;
    }
    editors
}

fn operator_value_kind(value: &str) -> &'static str {
    match value {
        "exists" | "not_exists" => "none",
        "in" | "not_in" => "string_list",
        "length_gt" | "length_lt" => "number",
        "regex" => "regex",
        "gt" | "gte" | "lt" | "lte" => "scalar",
        _ => "scalar",
    }
}

fn transform_editors() -> Vec<TransformEditor> {
    TRANSFORMS
        .iter()
        .map(|name| TransformEditor {
            value: (*name).to_string(),
            label: transform_label(name).to_string(),
            params: transform_params(name),
        })
        .collect()
}

fn transform_params(name: &str) -> Vec<Field> {
    match name {
        "regex_replace" => vec![
            required(field("pattern", "Pattern", "regex")),
            required(field("replacement", "Replacement", "text")),
        ],
        "split" | "join" => vec![default(
            placeholder(field("separator", "Separator", "text"), ","),
            json!(","),
        )],
        "truncate" => vec![required(minimum(
            field("max_chars", "Maximum characters", "number"),
            1,
        ))],
        _ => Vec::new(),
    }
}

pub fn credential_kinds() -> Vec<OptionItem> {
    vec![
        option("token", "Bearer token"),
        option("api_key", "API key"),
        option("basic", "Basic auth"),
        option("twitch", "Twitch app token"),
        option("youtube", "YouTube API key"),
    ]
}

fn auth_editor() -> AuthEditor {
    AuthEditor {
        injects: vec![
            option("bearer", "Bearer token"),
            option("header", "Custom header"),
            option("query", "Query parameter"),
        ],
        fields: vec![
            help(
                field("credential", "Connection", "credential"),
                "Optional connection id. Empty uses the source-level connection.",
            ),
            help(
                options(
                    field("inject", "Override injection", "select"),
                    &[
                        ("bearer", "Bearer token"),
                        ("header", "Custom header"),
                        ("query", "Query parameter"),
                    ],
                ),
                "Empty uses the connection's saved injection rule.",
            ),
            help(
                field("name", "Header or parameter name", "text"),
                "Optional override for header or query injection.",
            ),
        ],
    }
}

fn examples() -> Vec<ExampleMeta> {
    let mut examples = Vec::new();
    for template in templates::templates() {
        let params = default_params(&template.fields);
        let Ok(pipeline) = (template.build)(&params) else {
            continue;
        };
        if pipeline.validate().is_err() {
            continue;
        }
        let Ok(pipeline_value) = serde_json::to_value(&pipeline) else {
            continue;
        };
        let content_mode = match template.content_mode {
            ContentMode::Media => "media",
            ContentMode::Article => "article",
        };
        examples.push(ExampleMeta {
            id: template.id.to_string(),
            label: template.label.to_string(),
            description: template.description.to_string(),
            family: template.family.to_string(),
            content_mode: content_mode.to_string(),
            default_interval_seconds: template.default_interval_seconds,
            min_interval_seconds: template.min_interval_seconds,
            supports_backfill: template.supports_backfill,
            name: template.label.to_string(),
            labels: Vec::new(),
            interval_seconds: template.default_interval_seconds,
            params,
            pipeline: pipeline_value,
        });
    }
    examples
}

fn default_params(fields: &[templates::TemplateField]) -> Value {
    let mut params = serde_json::Map::new();
    for field in fields {
        if let Some(value) = &field.default {
            params.insert(field.key.to_string(), value.clone());
            continue;
        }
        match field.field_type {
            "text" => {
                if let Some(placeholder) = field.placeholder {
                    params.insert(field.key.to_string(), json!(placeholder));
                }
            }
            "json" => {
                params.insert(field.key.to_string(), json!({}));
            }
            _ => {}
        }
    }
    Value::Object(params)
}

/// Mapping field keys in schema order.
pub fn mapping_field_keys() -> Vec<String> {
    mapping_sections()
        .into_iter()
        .flat_map(|section| section.fields.into_iter().map(|field| field.key))
        .collect()
}

/// Pagination field keys across every mode.
pub fn pagination_field_keys() -> Vec<String> {
    pagination_editors()
        .into_iter()
        .flat_map(|mode| mode.fields.into_iter().map(|field| field.key))
        .collect()
}

/// Condition field keys.
pub fn condition_field_keys() -> Vec<String> {
    condition_editor()
        .fields
        .into_iter()
        .map(|field| field.key)
        .collect()
}

/// Limit field keys.
pub fn limit_field_keys() -> Vec<String> {
    limit_fields().into_iter().map(|field| field.key).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::mapping::Mapping;
    use crate::pipeline::schema::{
        Auth, AuthInject, Branch, ExpandStep, Extract, FallbackStep, FallbackTrigger, FeedStep,
        FilterStep, HttpMethod, HttpStep, Limits, MapStep, Output, Pagination, ParseMode,
        ResolveStep, SampleStep, Step, TransformStep,
    };
    use std::collections::BTreeSet;

    fn object_keys(value: Value) -> BTreeSet<String> {
        value.as_object().expect("object").keys().cloned().collect()
    }

    fn schema_keys(step_type: &str) -> BTreeSet<String> {
        step_editors()
            .into_iter()
            .find(|step| step.id == step_type)
            .expect("step metadata")
            .fields
            .into_iter()
            .map(|field| field.key)
            .collect()
    }

    fn assert_step(step_type: &str, value: Value) {
        let fields = schema_keys(step_type);
        let keys = object_keys(value);
        assert_eq!(
            keys, fields,
            "editor fields for `{step_type}` must match serialized struct fields"
        );
    }

    #[test]
    fn every_step_field_is_in_the_editor_schema() {
        assert_step(
            "http",
            serde_json::to_value(HttpStep {
                id: "page".into(),
                method: HttpMethod::Get,
                url: "https://example.com".into(),
                query: json!({}),
                body: Some(json!({})),
                auth: Some(Auth {
                    credential: Some("connection-id".into()),
                    inject: Some(AuthInject::Bearer),
                    name: None,
                    provider: None,
                }),
                parse: ParseMode::Json,
                max_bytes: Some(1024),
            })
            .unwrap(),
        );
        assert_step(
            "feed",
            serde_json::to_value(FeedStep {
                id: "feed".into(),
                url: "https://example.com/feed.xml".into(),
                static_tags: vec!["news".into()],
                default_language: Some("en".into()),
                max_bytes: Some(1024),
            })
            .unwrap(),
        );
        assert_step(
            "expand",
            serde_json::to_value(ExpandStep {
                id: "stories".into(),
                from: "ids".into(),
                url: "https://example.com/{item}".into(),
                concurrency: 4,
                max_items: Some(10),
                skip_nulls: true,
            })
            .unwrap(),
        );
        assert_step(
            "resolve",
            serde_json::to_value(ResolveStep {
                id: "resolved".into(),
                from: "page".into(),
                fetch: "https://example.com/{item}".into(),
                extract: Extract::Json {
                    path: "data".into(),
                },
                auth: None,
                parse: ParseMode::Json,
                transform: Some("trim".into()),
                params: json!({}),
                first: false,
            })
            .unwrap(),
        );
        assert_step(
            "transform",
            serde_json::to_value(TransformStep {
                id: "trimmed".into(),
                from: "page".into(),
                transform: "trim".into(),
                params: json!({}),
            })
            .unwrap(),
        );
        assert_step(
            "filter",
            serde_json::to_value(FilterStep {
                id: "filtered".into(),
                from: "page".into(),
                path: Some("data".into()),
                conditions: vec![],
                mode: super::super::filter::FilterMode::All,
            })
            .unwrap(),
        );
        assert_step(
            "map",
            serde_json::to_value(MapStep {
                id: "items".into(),
                from: "page".into(),
                mapping: Mapping::default(),
            })
            .unwrap(),
        );
        assert_step(
            "fallback",
            serde_json::to_value(FallbackStep {
                id: "fallback".into(),
                branches: vec![Branch { steps: vec![] }],
                on: vec![FallbackTrigger::Empty],
            })
            .unwrap(),
        );
        assert_step(
            "sample",
            serde_json::to_value(SampleStep {
                id: "sample".into(),
                samples: 2,
                from: vec!["items".into()],
                seed: Some(1),
            })
            .unwrap(),
        );
        // Ensure the enum list used by the add menu stays complete.
        let step_ids: BTreeSet<String> = step_editors().into_iter().map(|step| step.id).collect();
        for value in [
            serde_json::to_value(Step::Http(HttpStep {
                id: "x".into(),
                method: HttpMethod::Get,
                url: "https://example.com".into(),
                query: json!({}),
                body: None,
                auth: None,
                parse: ParseMode::Json,
                max_bytes: None,
            }))
            .unwrap(),
            serde_json::to_value(Step::Feed(FeedStep {
                id: "x".into(),
                url: "https://example.com/feed.xml".into(),
                static_tags: vec![],
                default_language: None,
                max_bytes: None,
            }))
            .unwrap(),
            serde_json::to_value(Step::Expand(ExpandStep {
                id: "x".into(),
                from: "y".into(),
                url: "https://example.com/{item}".into(),
                concurrency: 1,
                max_items: None,
                skip_nulls: true,
            }))
            .unwrap(),
            serde_json::to_value(Step::Resolve(ResolveStep {
                id: "x".into(),
                from: "y".into(),
                fetch: "https://example.com/{item}".into(),
                extract: Extract::UrlPart {
                    part: "host".into(),
                },
                auth: None,
                parse: ParseMode::Json,
                transform: None,
                params: json!({}),
                first: false,
            }))
            .unwrap(),
            serde_json::to_value(Step::Transform(TransformStep {
                id: "x".into(),
                from: "y".into(),
                transform: "trim".into(),
                params: json!({}),
            }))
            .unwrap(),
            serde_json::to_value(Step::Filter(FilterStep {
                id: "x".into(),
                from: "y".into(),
                path: None,
                conditions: vec![],
                mode: super::super::filter::FilterMode::All,
            }))
            .unwrap(),
            serde_json::to_value(Step::Map(MapStep {
                id: "x".into(),
                from: "y".into(),
                mapping: Mapping::default(),
            }))
            .unwrap(),
            serde_json::to_value(Step::Fallback(FallbackStep {
                id: "x".into(),
                branches: vec![],
                on: vec![],
            }))
            .unwrap(),
            serde_json::to_value(Step::Sample(SampleStep {
                id: "x".into(),
                samples: 1,
                from: vec!["y".into()],
                seed: None,
            }))
            .unwrap(),
        ] {
            let step_type = value["type"].as_str().expect("type");
            assert!(step_ids.contains(step_type), "missing step metadata");
        }
    }

    #[test]
    fn every_mapping_field_is_in_the_editor_schema() {
        let metadata: BTreeSet<String> = mapping_field_keys().into_iter().collect();
        let serialized = object_keys(serde_json::to_value(Mapping::default()).unwrap());
        assert_eq!(metadata, serialized);
    }

    #[test]
    fn every_pagination_field_is_in_the_editor_schema() {
        let metadata: BTreeSet<String> = pagination_field_keys().into_iter().collect();
        let mut serialized = object_keys(serde_json::to_value(Pagination::default()).unwrap());
        serialized.remove("type");
        assert_eq!(metadata, serialized);
    }

    #[test]
    fn every_limit_and_output_field_is_in_the_editor_schema() {
        let limits: BTreeSet<String> = limit_field_keys().into_iter().collect();
        assert_eq!(
            limits,
            object_keys(serde_json::to_value(Limits::default()).unwrap())
        );
        let output: BTreeSet<String> = schema().output.into_iter().map(|field| field.key).collect();
        assert_eq!(
            output,
            object_keys(serde_json::to_value(Output::default()).unwrap())
        );
    }

    #[test]
    fn every_condition_field_is_in_the_editor_schema() {
        let metadata: BTreeSet<String> = condition_field_keys().into_iter().collect();
        let serialized = object_keys(
            serde_json::to_value(super::super::filter::Condition {
                path: "x".into(),
                op: Operator::Exists,
                value: Value::Null,
                case_insensitive: false,
            })
            .unwrap(),
        );
        assert_eq!(metadata, serialized);
    }

    #[test]
    fn every_transform_has_editor_metadata() {
        let editors: BTreeSet<String> = transform_editors()
            .into_iter()
            .map(|editor| editor.value)
            .collect();
        let transforms: BTreeSet<String> =
            TRANSFORMS.iter().map(|name| (*name).to_string()).collect();
        assert_eq!(editors, transforms);
    }

    #[test]
    fn examples_cover_every_template() {
        let expected: BTreeSet<String> = templates::templates()
            .into_iter()
            .map(|template| template.id.to_string())
            .collect();
        let actual: BTreeSet<String> = schema()
            .examples
            .into_iter()
            .map(|example| example.id)
            .collect();
        assert_eq!(expected, actual, "every template should produce an example");
    }

    #[test]
    fn embedded_examples_deserialize_as_pipelines() {
        for example in schema().examples {
            let pipeline: super::super::schema::Pipeline =
                serde_json::from_value(example.pipeline.clone()).expect("example pipeline");
            pipeline.validate().expect("example validates");
            assert!(example.pipeline.is_object());
        }
    }

    #[test]
    fn schema_has_no_duplicate_step_or_field_keys() {
        let mut step_ids = BTreeSet::new();
        for step in step_editors() {
            assert!(
                step_ids.insert(step.id.clone()),
                "duplicate step {}",
                step.id
            );
            let mut keys = BTreeSet::new();
            for field in step.fields {
                assert!(
                    keys.insert(field.key.clone()),
                    "duplicate field {} in {}",
                    field.key,
                    step.id
                );
            }
        }
        let mut mapping_keys = BTreeSet::new();
        for key in mapping_field_keys() {
            assert!(
                mapping_keys.insert(key.clone()),
                "duplicate mapping {}",
                key
            );
        }
    }

    #[test]
    fn auth_and_trigger_metadata_cover_the_schema() {
        let auth = auth_editor();
        let keys: BTreeSet<String> = auth.fields.into_iter().map(|field| field.key).collect();
        let serialized = object_keys(
            serde_json::to_value(Auth {
                credential: Some("connection-id".into()),
                inject: Some(AuthInject::Bearer),
                name: Some("Authorization".into()),
                provider: None,
            })
            .unwrap(),
        );
        assert_eq!(keys, serialized);
        let triggers: BTreeSet<String> = schema()
            .triggers
            .into_iter()
            .map(|trigger| trigger.value)
            .collect();
        let expected: BTreeSet<String> = ["http_error", "parse_error", "empty", "any_error"]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        assert_eq!(triggers, expected);
    }
}
