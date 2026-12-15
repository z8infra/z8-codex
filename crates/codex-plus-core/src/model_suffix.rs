//! model_list 后缀语法解析与 catalog JSON 构建。
//!
//! 后缀语法：`deepseek-v4-pro[1M]` 表示 slug=deepseek-v4-pro、context_window=1000000。
//! 单位 K/k=1000、M/m=1000000；纯数字也接受。后缀在生成 catalog 时剥离。

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCatalogEntry {
    pub slug: String,
    pub display_name: String,
    /// 来自后缀的窗口值；None 表示该条目无后缀（回落顶层默认）。
    pub suffix_window: Option<u64>,
    /// 显式自动压缩百分比，以百万分之一百分比为单位（90% = 90_000_000）。
    /// None 表示不覆盖 Codex 默认的自动压缩行为。
    pub auto_compact_percent: Option<u32>,
}

/// 解析单个模型条目的后缀，返回 (slug, 可选窗口)。
/// 括号内非合法窗口 token 时，整串作为 slug 且 window=None（不剥离括号）。
pub fn parse_model_suffix(raw: &str) -> (String, Option<u64>) {
    let raw = raw.trim();
    if let Some(close) = raw.rfind(']') {
        // 仅当 ] 是最后一个字符时才视为后缀
        if close == raw.len() - 1 {
            if let Some(open) = raw[..close].rfind('[') {
                let inner = raw[open + 1..close].trim();
                let slug = raw[..open].trim();
                if !slug.is_empty() {
                    if let Some(window) = parse_window_token(inner) {
                        return (slug.to_string(), Some(window));
                    }
                }
            }
        }
    }
    (raw.to_string(), None)
}

/// 一次性迁移：把旧格式 `slug[suffix]` 的 model_list 拆成无后缀列表和窗口 map。
pub fn migrate_model_list_with_suffixes(model_list: &str) -> (String, HashMap<String, String>) {
    let mut clean_lines = Vec::new();
    let mut windows = HashMap::new();
    for raw in model_list
        .split(['\r', '\n', ','])
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let (slug, window) = parse_model_suffix(raw);
        clean_lines.push(slug.clone());
        if let Some(window) = window {
            windows.insert(slug, window.to_string());
        }
    }
    (clean_lines.join("\n"), windows)
}

/// 解析括号内的窗口 token，如 "1M" / "200K" / "1000000"。非法或 0 返回 None。
pub(crate) fn parse_window_token(token: &str) -> Option<u64> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let (num_part, multiplier) = match token.chars().last() {
        Some('K' | 'k') => (&token[..token.len() - 1], 1_000u64),
        Some('M' | 'm') => (&token[..token.len() - 1], 1_000_000u64),
        Some(_) => (token, 1u64),
        None => return None,
    };
    num_part
        .trim()
        .parse::<u64>()
        .ok()
        .and_then(|value| value.checked_mul(multiplier))
        .filter(|value| *value > 0)
}

/// 解析自动压缩百分比 token，如 "90"、"84.329412%"。
/// 返回百万分之一百分比，供 Rust 与前端使用同一套精度和舍入规则。
pub(crate) fn parse_compact_percent(token: &str) -> Option<u32> {
    let token = token.trim();
    let token = token.strip_suffix('%').unwrap_or(token).trim();
    if token.ends_with('%') {
        return None;
    }
    let (whole, fraction) = token.split_once('.').unwrap_or((token, ""));
    if fraction.len() > 6 || whole.is_empty() || !whole.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if !fraction.is_empty() && !fraction.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let whole = whole.parse::<u32>().ok()?;
    let mut fraction_value = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u32>().ok()?
    };
    for _ in fraction.len()..6 {
        fraction_value = fraction_value.checked_mul(10)?;
    }
    let scaled = whole.checked_mul(1_000_000)?.checked_add(fraction_value)?;
    (scaled > 0 && scaled <= 100_000_000).then_some(scaled)
}

/// 收集 profile 的全部模型条目（当前 model + model_list），去重并从 `model_windows` map 读取窗口。
/// 返回顺序：当前 model 在前。用于生成 catalog，包含全部模型以避免
/// #1064 单模型副作用（catalog 只剩当前 model）。
///
/// 当前 model 若不带后缀，但在 `model_windows` 中存在同名条目，
/// 则采纳该窗口（让当前 model 的窗口也能生效）。
pub fn collect_catalog_entries(
    model_list: &str,
    model_windows: &HashMap<String, String>,
    model_auto_compact: &HashMap<String, String>,
    current_model: &str,
) -> Vec<ModelCatalogEntry> {
    // 兼容尚未迁移的后缀语法；显式后缀优先于独立窗口配置。
    let mut seen = HashSet::new();
    let mut list_entries: Vec<ModelCatalogEntry> = Vec::new();
    for raw in model_list
        .split(['\r', '\n', ','])
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let (slug, suffix_window) = parse_model_suffix(raw);
        if slug.is_empty() {
            continue;
        }
        if !seen.insert(slug.clone()) {
            continue;
        }
        let suffix_window = suffix_window.or_else(|| {
            model_windows
                .get(&slug)
                .and_then(|token| parse_window_token(token))
        });
        let auto_compact_percent = model_auto_compact
            .get(&slug)
            .and_then(|token| parse_compact_percent(token));
        list_entries.push(ModelCatalogEntry {
            display_name: slug.clone(),
            slug,
            suffix_window,
            auto_compact_percent,
        });
    }

    // 处理当前 model，放到最前面。
    let current_model = current_model.trim();
    let mut entries = Vec::new();
    if !current_model.is_empty() {
        let (slug, suffix_window) = parse_model_suffix(current_model);
        if !slug.is_empty() {
            let suffix_window = suffix_window
                .or_else(|| {
                    list_entries
                        .iter()
                        .find(|entry| entry.slug == slug)
                        .and_then(|entry| entry.suffix_window)
                })
                .or_else(|| {
                    model_windows
                        .get(&slug)
                        .and_then(|token| parse_window_token(token))
                });
            let auto_compact_percent = model_auto_compact
                .get(&slug)
                .and_then(|token| parse_compact_percent(token));
            entries.push(ModelCatalogEntry {
                display_name: slug.clone(),
                slug: slug.clone(),
                suffix_window,
                auto_compact_percent,
            });
            // 从 list_entries 中移除同 slug 条目，避免重复。
            list_entries.retain(|entry| entry.slug != slug);
        }
    }

    entries.append(&mut list_entries);
    entries
}

/// 内置 codex bundled catalog 模板（assets/codex-models.json），用于 clone entry
/// 保证字段齐全，避免 codex 因缺字段忽略条目。
const BUNDLED_TEMPLATE_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/codex-models.json"
));

const GPT56_METADATA_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/gpt56-model-metadata-compat.json"
));

const DEEPSEEK_METADATA_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/deepseek-model-metadata.json"
));

const ASTRA_METADATA_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/astra-model-metadata-compat.json"
));

const GPT6_SOL_LUNA_METADATA_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/gpt6-sol-luna-model-metadata-compat.json"
));

const GPT61_SOL_METADATA_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/gpt61-sol-model-metadata-compat.json"
));

pub fn requires_bundled_metadata_catalog(slug: &str) -> bool {
    compatibility_metadata_entry(slug).is_some()
}

pub fn model_ui_metadata(slug: &str) -> Option<Value> {
    let metadata = compatibility_metadata_entry(slug)?;
    ui_metadata_from_entry(slug, &metadata)
}

pub(crate) fn ui_metadata_from_entry(slug: &str, metadata: &Value) -> Option<Value> {
    let levels = metadata
        .get("supported_reasoning_levels")?
        .as_array()?
        .iter()
        .filter_map(|level| {
            let effort = level.get("effort")?.as_str()?.trim();
            if effort.is_empty() {
                return None;
            }
            Some(json!({
                "reasoningEffort": effort,
                "description": level
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
            }))
        })
        .collect::<Vec<_>>();
    Some(json!({
        "displayName": metadata
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or(slug),
        "description": metadata
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("Custom model"),
        "defaultReasoningEffort": metadata
            .get("default_reasoning_level")
            .and_then(Value::as_str)
            .unwrap_or("medium"),
        "supportedReasoningEfforts": levels,
        "additionalSpeedTiers": metadata
            .get("additional_speed_tiers")
            .cloned()
            .unwrap_or_else(|| json!([])),
        "serviceTiers": metadata
            .get("service_tiers")
            .cloned()
            .unwrap_or_else(|| json!([]))
    }))
}

/// 构建 codex model_catalog_json 内容。
///
/// 采用 cc-switch 的 template-clone 思路：取 codex 自带 bundled entry 做模板，
/// 再覆盖 slug / display_name / description / context_window / max_context_window /
/// effective_context_window_percent / priority / auto_compact_token_limit 等字段。
/// 无后缀条目用 fallback_window；fallback 也无时回落 272000（codex 默认）。
/// auto_compact_token_limit 仅在条目带显式百分比时写入；否则留 null，保持 Codex 默认行为。
pub fn build_model_catalog_json(
    entries: &[ModelCatalogEntry],
    fallback_window: Option<u64>,
) -> String {
    build_model_catalog_json_with_capabilities(entries, fallback_window, None, None, false, None)
}

/// 使用指定模板（或内置 bundled 模板）构建 catalog。
/// `template` 为单个 model entry 的 JSON Value；为 None 时使用内置模板的第一条。
pub fn build_model_catalog_json_with_template(
    entries: &[ModelCatalogEntry],
    fallback_window: Option<u64>,
    template: Option<&Value>,
) -> String {
    build_model_catalog_json_with_capabilities(
        entries,
        fallback_window,
        template,
        None,
        false,
        None,
    )
}

/// 使用显式 provider capability 构建 catalog。
/// `use_responses_lite_override` 仅由明确知道 provider wire capability 的调用方传入；
/// 通用 builder 默认保留模板中的原始 Lite 行为。
pub(crate) fn build_model_catalog_json_with_capabilities(
    entries: &[ModelCatalogEntry],
    fallback_window: Option<u64>,
    template: Option<&Value>,
    use_responses_lite_override: Option<bool>,
    deepseek_metadata: bool,
    discovered: Option<&std::collections::BTreeMap<String, Value>>,
) -> String {
    let models: Vec<Value> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let (mut model, has_model_metadata) = if deepseek_metadata {
                deepseek_model_template_entry(&entry.slug)
                    .unwrap_or_else(|| model_template_entry(&entry.slug))
            } else {
                template
                    .cloned()
                    .map(|template| (template, false))
                    .unwrap_or_else(|| model_template_entry(&entry.slug))
            };
            if !has_model_metadata {
                model["display_name"] = json!(entry.display_name);
                model["description"] = json!(entry.display_name);
            }
            // Apply discovered defaults before explicit windows, compression
            // settings and user metadata. Revalidate persisted settings too.
            if let Some(hints) =
                discovered.and_then(|map| map.get(&entry.slug.to_ascii_lowercase()))
            {
                for (key, value) in crate::model_catalog::z8_model_hints(hints) {
                    model[key] = value;
                }
            }
            let metadata_window = model.get("context_window").and_then(Value::as_u64);
            let metadata_max_window = model.get("max_context_window").and_then(Value::as_u64);
            let context_window = entry
                .suffix_window
                .or(fallback_window)
                .or(metadata_window)
                .unwrap_or(272_000);
            // 用户显式配置窗口（后缀 / 每模型窗口 / profile 全局）时两字段同值；
            // 未显式配置时保留官方模板的 max_context_window 上限——gpt-5.6 / gpt-6
            // 官方为 272000/872000，压平成同值会把 codex 侧 872K 能力上限写低（#2191）。
            let max_context_window = entry
                .suffix_window
                .or(fallback_window)
                .map(|window| window)
                .unwrap_or_else(|| metadata_max_window.unwrap_or(context_window));
            model["slug"] = json!(entry.slug);
            model["context_window"] = json!(context_window);
            model["max_context_window"] = json!(max_context_window);
            // 通用自定义模型显示完整窗口；DeepSeek Responses 保留官方目录的 95%。
            if !deepseek_metadata {
                model["effective_context_window_percent"] = json!(100);
            }
            if let Some(compact_percent) = entry.auto_compact_percent {
                let compact_limit = ((context_window as u128 * compact_percent as u128
                    + 50_000_000)
                    / 100_000_000) as u64;
                model["auto_compact_token_limit"] = json!(compact_limit.max(1));
            } else {
                model["auto_compact_token_limit"] = Value::Null;
            }
            model["priority"] = json!(1000 + index);
            model["visibility"] = json!("list");
            // Custom Responses relay catalogs must advertise the v2 multi-agent
            // contract so Codex exposes the sub-agent tools.
            if use_responses_lite_override.is_some() {
                model["multi_agent_version"] = json!("v2");
            }
            if !deepseek_metadata {
                model["supported_in_api"] = json!(true);
            }
            if let Some(use_responses_lite) = use_responses_lite_override {
                model["use_responses_lite"] = json!(use_responses_lite);
            }
            if !has_model_metadata {
                model["additional_speed_tiers"] = json!([]);
                model["service_tiers"] = json!([]);
            }
            model["availability_nux"] = Value::Null;
            model["upgrade"] = Value::Null;
            ensure_required_catalog_fields(&mut model);
            model
        })
        .collect();
    serde_json::to_string_pretty(&json!({ "models": models })).unwrap_or_default()
}

// Runtime caches and Codex builds disagree on which fields are required.
// Mirror the model's own template after resolving its identity (#2492, #3342).
pub(crate) fn ensure_required_catalog_fields(model: &mut Value) {
    if !model.is_object() {
        return;
    }
    if !model["base_instructions"].is_string() {
        model["base_instructions"] = model["model_messages"]["instructions_template"]
            .as_str()
            .unwrap_or_default()
            .into();
    }
    if !model["supports_reasoning_summaries"].is_boolean() {
        model["supports_reasoning_summaries"] = json!(false);
    }
}

fn deepseek_model_template_entry(slug: &str) -> Option<(Value, bool)> {
    let compatibility = catalog_metadata_entry(DEEPSEEK_METADATA_JSON, slug)?;
    let mut template = first_bundled_template_entry().unwrap_or_else(|| json!({}));
    if let (Some(target), Some(source)) = (template.as_object_mut(), compatibility.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    Some((template, true))
}

fn model_template_entry(slug: &str) -> (Value, bool) {
    let (template, has_model_metadata) = runtime_or_bundled_template_entry(slug);
    if let Some(template) = template {
        return (template, has_model_metadata);
    }
    // Never advertise an unrelated GPT-5 identity for a newly discovered
    // GPT-6.x model. Keep the generic capabilities until an exact match exists.
    let mut fallback = first_bundled_template_entry().unwrap_or_else(|| json!({}));
    retarget_model_identity(&mut fallback, slug);
    (fallback, false)
}

/// Resolve model fields from the official runtime cache before the bundled fallback.
/// The cache is read-only and may be missing or malformed on API-only installations.
fn runtime_or_bundled_template_entry(slug: &str) -> (Option<Value>, bool) {
    if let Some(compatibility) = compatibility_metadata_entry(slug) {
        let base = runtime_models_cache_entry(slug)
            .or_else(|| bundled_template_entry(slug))
            .unwrap_or_else(|| first_bundled_template_entry().unwrap_or_else(|| json!({})));
        let mut template = base;
        if let (Some(target), Some(source)) = (template.as_object_mut(), compatibility.as_object())
        {
            for (key, value) in source {
                target.insert(key.clone(), value.clone());
            }
        }
        retarget_model_identity(&mut template, slug);
        return (Some(template), true);
    }
    if let Some(mut entry) = runtime_models_cache_entry(slug) {
        retarget_model_identity(&mut entry, slug);
        return (Some(entry), true);
    }
    if let Some(mut entry) = bundled_template_entry(slug) {
        retarget_model_identity(&mut entry, slug);
        return (Some(entry), true);
    }
    (None, false)
}

fn runtime_models_cache_entry(slug: &str) -> Option<Value> {
    let cache_path = crate::codex_home::default_codex_home_dir().join("models_cache.json");
    let contents = std::fs::read_to_string(cache_path).ok()?;
    let catalog: Value = serde_json::from_str(&contents).ok()?;
    find_catalog_entry(catalog.get("models")?.as_array()?, slug).cloned()
}

/// The bundled catalog can be older than a newly introduced model. Keep the
/// generated prompt identity aligned with the selected GPT-6 family instead of
/// inheriting the GPT-5.5 fallback template's first line.
fn retarget_model_identity(template: &mut Value, slug: &str) {
    let lower = slug.trim().to_ascii_lowercase();
    let version = lower.split('-').nth(1).unwrap_or_default();
    if !lower.starts_with("gpt-")
        || !(version == "6"
            || version.strip_prefix("6.").is_some_and(|minor| {
                !minor.is_empty() && minor.bytes().all(|byte| byte.is_ascii_digit())
            }))
    {
        return;
    }
    let replacement = format!("based on GPT-{version}");
    for key in ["base_instructions"] {
        if let Some(value) = template.get(key).and_then(Value::as_str).map(str::to_owned) {
            template[key] = json!(value.replace("based on GPT-5", &replacement));
        }
    }
    let message_template = template
        .get("model_messages")
        .and_then(|messages| messages.get("instructions_template"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(value) = message_template {
        template["model_messages"]["instructions_template"] =
            json!(value.replace("based on GPT-5", &replacement));
    }
}

/// 先精确匹配模型 ID；只在未命中时容忍 ASCII 大小写差异。
/// 这样不会让大小写不同但并存的条目覆盖调用方指定的精确版本。
fn find_catalog_entry<'a>(models: &'a [Value], slug: &str) -> Option<&'a Value> {
    models
        .iter()
        .find(|entry| entry.get("slug").and_then(Value::as_str) == Some(slug))
        .or_else(|| {
            models.iter().find(|entry| {
                entry
                    .get("slug")
                    .and_then(Value::as_str)
                    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(slug))
            })
        })
}

fn bundled_template_entry(slug: &str) -> Option<Value> {
    let catalog: Value = serde_json::from_str(BUNDLED_TEMPLATE_JSON).ok()?;
    find_catalog_entry(catalog.get("models")?.as_array()?, slug).cloned()
}

fn first_bundled_template_entry() -> Option<Value> {
    let catalog: Value = serde_json::from_str(BUNDLED_TEMPLATE_JSON).ok()?;
    catalog.get("models")?.as_array()?.first().cloned()
}

fn compatibility_metadata_entry(slug: &str) -> Option<Value> {
    catalog_metadata_entry(GPT56_METADATA_JSON, slug)
        .or_else(|| catalog_metadata_entry(ASTRA_METADATA_JSON, slug))
        .or_else(|| catalog_metadata_entry(GPT6_SOL_LUNA_METADATA_JSON, slug))
        .or_else(|| catalog_metadata_entry(GPT61_SOL_METADATA_JSON, slug))
}

fn catalog_metadata_entry(catalog_json: &str, slug: &str) -> Option<Value> {
    let catalog: Value = serde_json::from_str(catalog_json).ok()?;
    find_catalog_entry(catalog.get("models")?.as_array()?, slug).cloned()
}

#[cfg(test)]
mod tests {
    use super::find_catalog_entry;
    use serde_json::json;

    #[test]
    fn astra_63_fallback_supports_persistent_without_changing_other_models() {
        let meta = super::compatibility_metadata_entry("gpt-6.3-astra").unwrap();
        assert_eq!(meta["input_modalities"], json!(["text", "image", "audio"]));
        assert_eq!(meta["max_context_window"], 872000);
        for (slug, expected) in [("gpt-6.3-astra", true), ("gpt-6-astra", false)] {
            let ui = super::model_ui_metadata(slug).unwrap();
            assert_eq!(
                ui["supportedReasoningEfforts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["reasoningEffort"] == "persistent"),
                expected
            );
        }
    }

    #[test]
    fn new_gpt6_versions_do_not_inherit_gpt5_identity_or_missing_fields() {
        let mut model = json!({
            "base_instructions": "Agent based on GPT-5.",
            "model_messages": {"instructions_template": "Agent based on GPT-5."},
        });
        super::retarget_model_identity(&mut model, "gpt-6.3-astra");
        assert_eq!(model["base_instructions"], "Agent based on GPT-6.3.");
        assert_eq!(
            model["model_messages"]["instructions_template"],
            "Agent based on GPT-6.3."
        );
        model["base_instructions"] = serde_json::Value::Null;
        super::ensure_required_catalog_fields(&mut model);
        assert_eq!(model["base_instructions"], "Agent based on GPT-6.3.");
        assert_eq!(model["supports_reasoning_summaries"], false);
        model["supports_reasoning_summaries"] = json!(true);
        model["base_instructions"] = json!("User instructions");
        super::ensure_required_catalog_fields(&mut model);
        assert_eq!(model["base_instructions"], "User instructions");
        assert_eq!(model["supports_reasoning_summaries"], true);
    }

    #[test]
    fn find_catalog_entry_prefers_exact_before_case_insensitive_fallback() {
        let models = [
            json!({"slug": "GPT-X", "display_name": "upper"}),
            json!({"slug": "gpt-x", "display_name": "lower"}),
        ];
        assert_eq!(
            find_catalog_entry(&models, "gpt-x").unwrap()["display_name"],
            "lower"
        );
        assert_eq!(
            find_catalog_entry(&models, "Gpt-X").unwrap()["display_name"],
            "upper"
        );
        assert!(find_catalog_entry(&models, "gpt-x-custom").is_none());
    }
}
