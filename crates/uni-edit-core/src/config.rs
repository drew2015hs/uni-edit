// Configuration discovery, validation, and first-match glob rules.
// Mirrors reference/python/uni_edit/config.py and diagnostics.check_config.

use crate::fs_safety::{self, FileSnapshot};
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub const SUPPORTED_CONFIG_ENCODINGS: [&str; 7] = [
    "auto",
    "ascii",
    "utf-8",
    "utf-8-sig",
    "utf-16-le",
    "utf-16-be",
    "gbk",
];
pub const SUPPORTED_CONFIG_NEWLINES: [&str; 7] = [
    "preserve",
    "require-lf",
    "require-crlf",
    "require-cr",
    "migrate-lf",
    "migrate-crlf",
    "migrate-cr",
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rule {
    pub glob: String,
    pub encoding: String,
    pub newline: String,
    pub managed: bool,
    pub quick_replace: bool,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub root_dir: PathBuf,
    pub config_path: Option<PathBuf>,
    pub explicit: bool,
    pub source: Option<FileSnapshot>,
    pub default_encoding: String,
    pub default_newline: String,
    pub default_managed: bool,
    pub default_quick_replace: bool,
    pub rules: Vec<Rule>,
}

impl Config {
    pub fn resolve_for(&self, file_path: &Path) -> UeResult<Rule> {
        if self.config_path.is_none() {
            return Ok(Rule {
                glob: "*".to_string(),
                encoding: self.default_encoding.clone(),
                newline: self.default_newline.clone(),
                managed: false,
                quick_replace: false,
            });
        }
        let resolved = resolve_lexical(file_path);
        let root = resolve_lexical(&self.root_dir);
        let relative = resolved.strip_prefix(&root).map_err(|_| {
            UniEditError::new(
                "path_outside_root",
                format!(
                    "path is outside config root {}: {}",
                    root.display(),
                    resolved.display()
                ),
            )
        })?;
        let relative_text = relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("/");
        for rule in &self.rules {
            if glob_matches(&relative_text, &rule.glob) {
                return Ok(rule.clone());
            }
        }
        Ok(Rule {
            glob: "*".to_string(),
            encoding: self.default_encoding.clone(),
            newline: self.default_newline.clone(),
            managed: self.default_managed,
            quick_replace: self.default_quick_replace,
        })
    }
}

// Path.resolve() equivalent: canonicalize when possible, otherwise resolve
// the deepest existing ancestor and append the remainder lexically.
pub fn resolve_lexical(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    if let Ok(canonical) = absolute.canonicalize() {
        return canonical;
    }
    let mut remainder: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = absolute.clone();
    loop {
        if let Ok(canonical) = cursor.canonicalize() {
            let mut result = canonical;
            for part in remainder.iter().rev() {
                result.push(part);
            }
            return result;
        }
        match (cursor.parent(), cursor.file_name()) {
            (Some(parent), Some(name)) => {
                remainder.push(name.to_os_string());
                cursor = parent.to_path_buf();
            }
            _ => return absolute,
        }
    }
}

pub fn glob_matches(relative_text: &str, pattern: &str) -> bool {
    let path_parts: Vec<&str> = relative_text
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let pattern_parts: Vec<&str> = pattern
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if pattern_parts.len() == 1 {
        return match path_parts.last() {
            Some(last) => fnmatch(last, pattern_parts[0]),
            None => false,
        };
    }
    match_parts(&path_parts, &pattern_parts, 0, 0)
}

fn match_parts(path: &[&str], pattern: &[&str], pi: usize, gi: usize) -> bool {
    if gi == pattern.len() {
        return pi == path.len();
    }
    if pattern[gi] == "**" {
        return match_parts(path, pattern, pi, gi + 1)
            || (pi < path.len() && match_parts(path, pattern, pi + 1, gi));
    }
    pi < path.len() && fnmatch(path[pi], pattern[gi]) && match_parts(path, pattern, pi + 1, gi + 1)
}

// fnmatch.fnmatchcase subset: *, ?, [seq], [!seq].
pub fn fnmatch(name: &str, pattern: &str) -> bool {
    let name_chars: Vec<char> = name.chars().collect();
    let pattern_chars: Vec<char> = pattern.chars().collect();
    fnmatch_inner(&name_chars, &pattern_chars, 0, 0)
}

fn fnmatch_inner(name: &[char], pattern: &[char], ni: usize, pi: usize) -> bool {
    if pi == pattern.len() {
        return ni == name.len();
    }
    match pattern[pi] {
        '*' => {
            for skip in ni..=name.len() {
                if fnmatch_inner(name, pattern, skip, pi + 1) {
                    return true;
                }
            }
            false
        }
        '?' => ni < name.len() && fnmatch_inner(name, pattern, ni + 1, pi + 1),
        '[' => {
            if ni >= name.len() {
                return false;
            }
            let mut cursor = pi + 1;
            let negated = cursor < pattern.len() && pattern[cursor] == '!';
            if negated {
                cursor += 1;
            }
            let mut matched = false;
            let mut first = true;
            while cursor < pattern.len() && (first || pattern[cursor] != ']') {
                first = false;
                if cursor + 2 < pattern.len()
                    && pattern[cursor + 1] == '-'
                    && pattern[cursor + 2] != ']'
                {
                    if pattern[cursor] <= name[ni] && name[ni] <= pattern[cursor + 2] {
                        matched = true;
                    }
                    cursor += 3;
                } else {
                    if pattern[cursor] == name[ni] {
                        matched = true;
                    }
                    cursor += 1;
                }
            }
            if cursor >= pattern.len() {
                // Unterminated set matches a literal '[' like fnmatch.
                return name[ni] == '[' && fnmatch_inner(name, pattern, ni + 1, pi + 1);
            }
            if matched != negated {
                fnmatch_inner(name, pattern, ni + 1, cursor + 1)
            } else {
                false
            }
        }
        literal => {
            ni < name.len() && name[ni] == literal && fnmatch_inner(name, pattern, ni + 1, pi + 1)
        }
    }
}

pub fn discover_config(start_path: &Path, explicit: Option<&PathBuf>) -> UeResult<Config> {
    if let Some(explicit_path) = explicit {
        return load_config(&resolve_lexical(explicit_path), true);
    }
    let resolved = resolve_lexical(start_path);
    let current = if resolved.is_dir() {
        resolved.clone()
    } else {
        resolved
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| resolved.clone())
    };
    let mut cursor = Some(current.clone());
    while let Some(directory) = cursor {
        let candidate = directory.join(".uni-edit.toml");
        if candidate.is_file() {
            return load_config(&candidate, false);
        }
        cursor = directory.parent().map(Path::to_path_buf);
    }
    Ok(Config {
        root_dir: current,
        config_path: None,
        explicit: false,
        source: None,
        default_encoding: "auto".to_string(),
        default_newline: "preserve".to_string(),
        default_managed: true,
        default_quick_replace: false,
        rules: Vec::new(),
    })
}

fn config_error(message: impl Into<String>) -> UniEditError {
    UniEditError::new("invalid_config", message)
}

fn load_config(config_path: &Path, explicit: bool) -> UeResult<Config> {
    let source = fs_safety::read_path_snapshot(config_path, true).map_err(|error| {
        if error.code == "file_not_found" {
            config_error(format!("config file not found: {}", config_path.display()))
        } else {
            config_error(format!(
                "cannot read config {}: {}",
                config_path.display(),
                error.message
            ))
        }
    })?;
    let raw_bytes = source.raw.clone();
    let raw_text = String::from_utf8(raw_bytes).map_err(|error| {
        config_error(format!(
            "invalid TOML in {}: {}",
            config_path.display(),
            error
        ))
    })?;
    let parsed: toml::Table = raw_text.parse().map_err(|error| {
        config_error(format!(
            "invalid TOML in {}: {}",
            config_path.display(),
            error
        ))
    })?;
    let table = &parsed;
    for key in table.keys() {
        if key != "defaults" && key != "rules" {
            return Err(config_error(format!(
                "unknown key(s) in top level: '{key}'"
            )));
        }
    }
    let empty = toml::value::Table::new();
    let defaults = match table.get("defaults") {
        Some(value) => value
            .as_table()
            .ok_or_else(|| config_error("[defaults] must be a table"))?,
        None => &empty,
    };
    for key in defaults.keys() {
        if !matches!(
            key.as_str(),
            "encoding" | "newline" | "managed" | "quick_replace"
        ) {
            return Err(config_error(format!(
                "unknown key(s) in [defaults]: '{key}'"
            )));
        }
    }
    let default_encoding = normalize_encoding(
        defaults
            .get("encoding")
            .map(toml_scalar_text)
            .unwrap_or_else(|| "auto".to_string()),
        "defaults.encoding",
        defaults.get("encoding"),
    )?;
    let default_newline = normalize_newline(
        defaults
            .get("newline")
            .map(toml_scalar_text)
            .unwrap_or_else(|| "preserve".to_string()),
        "defaults.newline",
        defaults.get("newline"),
    )?;
    let default_managed = match defaults.get("managed") {
        None => true,
        Some(toml::Value::Boolean(value)) => *value,
        Some(_) => return Err(config_error("defaults.managed must be a boolean")),
    };
    let default_quick_replace = match defaults.get("quick_replace") {
        None => false,
        Some(toml::Value::Boolean(value)) => *value,
        Some(_) => return Err(config_error("defaults.quick_replace must be a boolean")),
    };
    let mut rules = Vec::new();
    if let Some(raw_rules) = table.get("rules") {
        let rule_items = raw_rules
            .as_array()
            .ok_or_else(|| config_error("[[rules]] must be an array of tables"))?;
        for (offset, item) in rule_items.iter().enumerate() {
            let index = offset + 1;
            let rule_table = item
                .as_table()
                .ok_or_else(|| config_error(format!("rules[{index}] must be a table")))?;
            for key in rule_table.keys() {
                if !matches!(
                    key.as_str(),
                    "glob" | "encoding" | "newline" | "managed" | "quick_replace"
                ) {
                    return Err(config_error(format!(
                        "unknown key(s) in rules[{index}]: '{key}'"
                    )));
                }
            }
            let glob = normalize_glob(rule_table.get("glob"), index)?;
            let encoding = match rule_table.get("encoding") {
                Some(value) => normalize_encoding(
                    toml_scalar_text(value),
                    &format!("rules[{index}].encoding"),
                    Some(value),
                )?,
                None => default_encoding.clone(),
            };
            let newline = match rule_table.get("newline") {
                Some(value) => normalize_newline(
                    toml_scalar_text(value),
                    &format!("rules[{index}].newline"),
                    Some(value),
                )?,
                None => default_newline.clone(),
            };
            let managed = match rule_table.get("managed") {
                None => default_managed,
                Some(toml::Value::Boolean(value)) => *value,
                Some(_) => {
                    return Err(config_error(format!(
                        "rules[{index}].managed must be a boolean"
                    )));
                }
            };
            let quick_replace = match rule_table.get("quick_replace") {
                None => default_quick_replace,
                Some(toml::Value::Boolean(value)) => *value,
                Some(_) => {
                    return Err(config_error(format!(
                        "rules[{index}].quick_replace must be a boolean"
                    )));
                }
            };
            rules.push(Rule {
                glob,
                encoding,
                newline,
                managed,
                quick_replace,
            });
        }
    }
    Ok(Config {
        root_dir: config_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/")),
        config_path: Some(config_path.to_path_buf()),
        explicit,
        source: Some(source),
        default_encoding,
        default_newline,
        default_managed,
        default_quick_replace,
        rules,
    })
}

fn toml_scalar_text(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

// Python repr for the error message: str values quoted with single quotes.
fn python_repr(original: Option<&toml::Value>, normalized_input: &str) -> String {
    match original {
        Some(toml::Value::String(text)) => format!("'{}'", text.replace('\'', "\\'")),
        Some(other) => other.to_string(),
        None => format!("'{normalized_input}'"),
    }
}

fn normalize_encoding(
    value: String,
    field: &str,
    original: Option<&toml::Value>,
) -> UeResult<String> {
    let mut normalized = value.trim().to_lowercase().replace('_', "-");
    normalized = match normalized.as_str() {
        "utf8" => "utf-8".to_string(),
        "utf8-sig" | "utf-8-bom" => "utf-8-sig".to_string(),
        "utf16-le" => "utf-16-le".to_string(),
        "utf16-be" => "utf-16-be".to_string(),
        "cp936" => "gbk".to_string(),
        other => other.to_string(),
    };
    if !SUPPORTED_CONFIG_ENCODINGS.contains(&normalized.as_str()) {
        let mut supported: Vec<&str> = SUPPORTED_CONFIG_ENCODINGS.to_vec();
        supported.sort();
        return Err(config_error(format!(
            "unsupported encoding in {field}: {}; expected one of {}",
            python_repr(original, &value),
            supported.join(", ")
        )));
    }
    Ok(normalized)
}

fn normalize_newline(
    value: String,
    field: &str,
    original: Option<&toml::Value>,
) -> UeResult<String> {
    let mut normalized = value.trim().to_lowercase().replace('_', "-");
    normalized = match normalized.as_str() {
        "lf" | "unix" => "require-lf".to_string(),
        "crlf" | "windows" => "require-crlf".to_string(),
        "cr" | "mac" => "require-cr".to_string(),
        "fix-lf" => "migrate-lf".to_string(),
        "fix-crlf" => "migrate-crlf".to_string(),
        "fix-cr" => "migrate-cr".to_string(),
        other => other.to_string(),
    };
    if !SUPPORTED_CONFIG_NEWLINES.contains(&normalized.as_str()) {
        let mut supported: Vec<&str> = SUPPORTED_CONFIG_NEWLINES.to_vec();
        supported.sort();
        return Err(config_error(format!(
            "unsupported newline in {field}: {}; expected one of {}",
            python_repr(original, &value),
            supported.join(", ")
        )));
    }
    Ok(normalized)
}

fn normalize_glob(value: Option<&toml::Value>, index: usize) -> UeResult<String> {
    let text = match value {
        Some(toml::Value::String(text)) if !text.trim().is_empty() => text.trim().to_string(),
        _ => {
            return Err(config_error(format!(
                "rules[{index}].glob must be a non-empty string"
            )));
        }
    };
    let mut normalized = text.replace('\\', "/");
    while let Some(stripped) = normalized.strip_prefix("./") {
        normalized = stripped.to_string();
    }
    if normalized.is_empty() {
        return Err(config_error(format!(
            "rules[{index}].glob must be a non-empty relative pattern"
        )));
    }
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if normalized.starts_with('/') || parts.contains(&"..") {
        return Err(config_error(format!(
            "rules[{index}].glob must be relative and stay within the project"
        )));
    }
    Ok(parts.join("/"))
}

pub fn display_path(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

pub fn check_config(start_path: &Path, explicit: Option<&PathBuf>) -> UeResult<Map<String, Value>> {
    let config = discover_config(start_path, explicit)?;
    let config_path = config.config_path.clone().ok_or_else(|| {
        UniEditError::new(
            "config_not_found",
            format!(
                "no .uni-edit.toml found from {}",
                resolve_lexical(start_path).display()
            ),
        )
    })?;
    let issues = rule_reachability_issues(&config);
    let mut payload = Map::new();
    payload.insert("ok".to_string(), json!(issues.is_empty()));
    payload.insert("config_path".to_string(), json!(display_path(&config_path)));
    payload.insert(
        "root_dir".to_string(),
        json!(display_path(&resolve_lexical(&config.root_dir))),
    );
    payload.insert(
        "defaults".to_string(),
        json!({
            "encoding": config.default_encoding,
            "newline": config.default_newline,
            "managed": config.default_managed,
            "quick_replace": config.default_quick_replace,
        }),
    );
    payload.insert("rule_count".to_string(), json!(config.rules.len()));
    let rules: Vec<Value> = config
        .rules
        .iter()
        .enumerate()
        .map(|(offset, rule)| {
            json!({
                "index": offset + 1,
                "glob": rule.glob,
                "encoding": rule.encoding,
                "newline": rule.newline,
                "managed": rule.managed,
                "quick_replace": rule.quick_replace,
            })
        })
        .collect();
    payload.insert("rules".to_string(), Value::Array(rules));
    payload.insert("issues".to_string(), json!(issues));
    Ok(payload)
}

fn rule_reachability_issues(config: &Config) -> Vec<Value> {
    // First-match shadowing: a later identical glob can never match.
    let mut issues = Vec::new();
    for (index, rule) in config.rules.iter().enumerate() {
        for earlier in &config.rules[..index] {
            if earlier.glob == rule.glob {
                issues.push(json!({
                    "code": "unreachable_rule",
                    "message": format!(
                        "rules[{}] glob '{}' is shadowed by an earlier identical rule",
                        index + 1,
                        rule.glob
                    ),
                }));
                break;
            }
        }
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_config_root_dir_is_stable_across_target_creation() {
        let root = std::env::temp_dir().join(format!(
            "uni-edit-discover-stability-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("new.txt");

        let before_create = discover_config(&target, None).unwrap();
        assert!(before_create.config_path.is_none());
        std::fs::write(&target, b"hello\n").unwrap();
        let after_create = discover_config(&target, None).unwrap();

        assert_eq!(
            resolve_lexical(&before_create.root_dir),
            resolve_lexical(&after_create.root_dir)
        );
        assert_eq!(
            resolve_lexical(&before_create.root_dir),
            resolve_lexical(&root)
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
