// Deterministic proposal-first repository onboarding (ADR-0047).

use crate::config::{self, Config, Rule};
use crate::{UeResult, UniEditError, creation, profile};
use serde_json::{Map, Value, json};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

const IGNORED_DIRECTORIES: [&str; 13] = [
    ".git",
    ".hg",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".svn",
    ".tox",
    ".venv",
    "__pycache__",
    "build",
    "dist",
    "node_modules",
    "venv",
];

pub fn init_scan(
    root_path: &Path,
    output_path: Option<&Path>,
    max_files: usize,
    max_bytes: u64,
) -> UeResult<Map<String, Value>> {
    let root = root_path.canonicalize().map_err(|_| {
        UniEditError::new(
            "invalid_arguments",
            format!(
                "scan root is not a directory: {}",
                config::resolve_lexical(root_path).display()
            ),
        )
    })?;
    if !root.is_dir() {
        return Err(UniEditError::new(
            "invalid_arguments",
            format!("scan root is not a directory: {}", root.display()),
        ));
    }
    if max_files < 1 || max_bytes < 1 {
        return Err(UniEditError::new(
            "invalid_arguments",
            "--max-files and --max-bytes must be positive",
        ));
    }

    let requested_output = output_path
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".uni-edit.proposed.toml"));
    let output = resolve_output_path(&root, &requested_output)?;
    if output.strip_prefix(&root).is_err() {
        return Err(UniEditError::new(
            "path_outside_root",
            format!(
                "proposal path must stay within scan root {}: {}",
                root.display(),
                output.display()
            ),
        ));
    }
    ensure_proposal_absent(&output)?;
    let parent = output.parent().unwrap_or(&root);
    if !parent.is_dir() {
        return Err(UniEditError::new(
            "file_not_found",
            format!(
                "proposal parent directory does not exist: {}",
                parent.display()
            ),
        ));
    }

    let synthetic = Config {
        root_dir: root.clone(),
        config_path: None,
        explicit: false,
        source: None,
        default_encoding: "auto".to_string(),
        default_newline: "preserve".to_string(),
        default_managed: false,
        default_quick_replace: false,
        rules: Vec::new(),
    };
    let mut state = ScanState {
        root: &root,
        output: &output,
        max_files,
        max_bytes,
        scanned: 0,
        stopped: false,
        proposed: Vec::new(),
        review: Vec::new(),
        skipped: Vec::new(),
        config: &synthetic,
    };
    scan_directory(&root, &mut state)?;

    let proposal = render_config_proposal(&state.proposed, &state.review);
    creation::create_exclusive_verified_mode(&output, proposal.as_bytes(), 0o644, |_| Ok(()))
        .map_err(|error| map_proposal_error(&output, error))?;

    let mut result = Map::new();
    result.insert("ok".to_string(), json!(true));
    result.insert("root".to_string(), json!(config::display_path(&root)));
    result.insert("output".to_string(), json!(config::display_path(&output)));
    result.insert("scanned".to_string(), json!(state.scanned));
    result.insert("proposed_count".to_string(), json!(state.proposed.len()));
    result.insert("review_count".to_string(), json!(state.review.len()));
    result.insert("skipped_count".to_string(), json!(state.skipped.len()));
    result.insert("proposed".to_string(), Value::Array(state.proposed));
    result.insert("needs_review".to_string(), Value::Array(state.review));
    result.insert("skipped".to_string(), Value::Array(state.skipped));
    Ok(result)
}

struct ScanState<'a> {
    root: &'a Path,
    output: &'a Path,
    max_files: usize,
    max_bytes: u64,
    scanned: usize,
    stopped: bool,
    proposed: Vec<Value>,
    review: Vec<Value>,
    skipped: Vec<Value>,
    config: &'a Config,
}

fn scan_directory(directory: &Path, state: &mut ScanState<'_>) -> UeResult<()> {
    if state.stopped {
        return Ok(());
    }
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            state.skipped.push(json!({
                "path": relative_display(state.root, directory),
                "reason": error.to_string(),
            }));
            return Ok(());
        }
    };
    let mut files = Vec::new();
    let mut directories = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                state.skipped.push(json!({
                    "path": relative_display(state.root, directory),
                    "reason": error.to_string(),
                }));
                continue;
            }
        };
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                state.skipped.push(json!({
                    "path": relative_display(state.root, &path),
                    "reason": error.to_string(),
                }));
                continue;
            }
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_file() {
            files.push((entry.file_name(), path, metadata.len()));
        } else if metadata.is_dir() && !ignored_directory(&entry.file_name()) {
            directories.push((entry.file_name(), path));
        }
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    directories.sort_by(|left, right| left.0.cmp(&right.0));

    for (_, path, size) in files {
        if path == state.output
            || matches!(
                path.file_name().and_then(OsStr::to_str),
                Some(".uni-edit.toml" | ".uni-edit.proposed.toml")
            )
        {
            continue;
        }
        if state.scanned >= state.max_files {
            state.skipped.push(json!({
                "path": Value::Null,
                "reason": format!("scan stopped at max_files={}", state.max_files),
            }));
            state.stopped = true;
            return Ok(());
        }
        state.scanned += 1;
        let relative = relative_display(state.root, &path);
        if size > state.max_bytes {
            state.skipped.push(json!({
                "path": relative,
                "reason": format!("size {size} exceeds max_bytes={}", state.max_bytes),
            }));
            continue;
        }
        profile_path(&path, relative, state);
    }

    for (_, path) in directories {
        scan_directory(&path, state)?;
        if state.stopped {
            break;
        }
    }
    Ok(())
}

fn profile_path(path: &Path, relative: String, state: &mut ScanState<'_>) {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(error) => {
            state.review.push(json!({
                "path": relative,
                "risks": ["unprofiled"],
                "reason": error.to_string(),
            }));
            return;
        }
    };
    let loaded = match profile::load_raw_file(
        path.to_path_buf(),
        raw,
        state.config.clone(),
        Rule {
            glob: relative.clone(),
            encoding: "auto".to_string(),
            newline: "preserve".to_string(),
            managed: false,
            quick_replace: false,
        },
    ) {
        Ok(loaded) => loaded,
        Err(error) => {
            state.review.push(json!({
                "path": relative,
                "risks": ["unprofiled"],
                "reason": error.message,
            }));
            return;
        }
    };
    let mut risks = profile::profile_risk_flags(&loaded.profile);
    risks.retain(|risk| risk != "unmanaged");
    if risks.is_empty() {
        return;
    }

    let encoding = proposal_encoding(&loaded.profile);
    let needs_review = risks.iter().any(|risk| {
        matches!(
            risk.as_str(),
            "binary_like" | "ambiguous_encoding" | "uncertain_encoding"
        )
    }) || path
        .strip_prefix(state.root)
        .ok()
        .and_then(Path::to_str)
        .is_none();
    if needs_review {
        state.review.push(json!({
            "path": relative,
            "risks": risks,
            "encoding": encoding,
            "newline": "preserve",
            "reason": "requires explicit human classification",
        }));
    } else {
        state.proposed.push(json!({
            "path": relative,
            "risks": risks,
            "encoding": encoding,
            "newline": "preserve",
        }));
    }
}

fn proposal_encoding(file_profile: &profile::FileProfile) -> String {
    if file_profile.encoding == "ascii" {
        "utf-8".to_string()
    } else if file_profile.encoding == "utf-8" && file_profile.bom == "utf-8" {
        "utf-8-sig".to_string()
    } else {
        file_profile.encoding.clone()
    }
}

pub fn render_config_proposal(proposed: &[Value], review: &[Value]) -> String {
    let mut lines = vec![
        "# Generated by uni-edit init --scan.".to_string(),
        "# Review this proposal before renaming it to .uni-edit.toml.".to_string(),
        String::new(),
        "[defaults]".to_string(),
        "encoding = \"utf-8\"".to_string(),
        "newline = \"preserve\"".to_string(),
        "managed = false".to_string(),
    ];
    for item in proposed {
        let item = item.as_object().expect("proposal item");
        lines.extend([
            String::new(),
            "[[rules]]".to_string(),
            format!("glob = {}", json_string(&item["path"])),
            format!("encoding = {}", json_string(&item["encoding"])),
            "newline = \"preserve\"".to_string(),
            "managed = true".to_string(),
        ]);
    }
    if !review.is_empty() {
        lines.push(String::new());
        lines.push("# Needs manual review; no active rule was generated:".to_string());
        for item in review {
            let item = item.as_object().expect("review item");
            let risks = item["risks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("# {}: {risks}", json_string(&item["path"])));
        }
    }
    lines.join("\n") + "\n"
}

fn json_string(value: &Value) -> String {
    serde_json::to_string(value).expect("JSON string")
}

fn resolve_output_path(root: &Path, requested: &Path) -> UeResult<PathBuf> {
    let absolute = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    };
    let name = absolute.file_name().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            format!("proposal output must name a file: {}", absolute.display()),
        )
    })?;
    let parent = absolute.parent().unwrap_or(root);
    Ok(config::resolve_lexical(parent).join(name))
}

fn ensure_proposal_absent(path: &Path) -> UeResult<()> {
    creation::ensure_target_absent(path).map_err(|error| map_proposal_error(path, error))
}

fn map_proposal_error(path: &Path, error: UniEditError) -> UniEditError {
    if error.code == "path_exists" {
        return UniEditError::new(
            "proposal_exists",
            format!("proposal already exists: {}", path.display()),
        );
    }
    error
}

fn ignored_directory(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| IGNORED_DIRECTORIES.contains(&name))
}

fn relative_display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
