// Native host, policy, Git, and adapter diagnostics (ADR-0043).

use crate::config;
use crate::git;
use crate::process::ProcessRunner;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const SUPPORTED_ADAPTERS: [&str; 7] = [
    "auto",
    "standalone",
    "claude",
    "cursor",
    "opencode",
    "gemini",
    "codex",
];
const SORTED_ADAPTERS: [&str; 7] = [
    "auto",
    "claude",
    "codex",
    "cursor",
    "gemini",
    "opencode",
    "standalone",
];
const DETECTION_ORDER: [(&str, &str); 5] = [
    ("CLAUDE_PLUGIN_ROOT", "claude"),
    ("CURSOR_PLUGIN_ROOT", "cursor"),
    ("OPENCODE_CONFIG", "opencode"),
    ("GEMINI_CLI_HOME", "gemini"),
    ("CODEX_HOME", "codex"),
];
const SHARED_BOOTSTRAP: &str = "skills/using-uni-edit/BOOTSTRAP.md";
const SHARED_SKILL: &str = "skills/using-uni-edit/SKILL.md";

#[derive(Clone, Debug)]
pub struct HostEvidence {
    pub bundle_root: PathBuf,
    pub current_exe: Option<PathBuf>,
    pub path_cli: Option<PathBuf>,
    pub bash_path: Option<PathBuf>,
    pub git_path: Option<PathBuf>,
    pub environment: BTreeMap<String, OsString>,
}

impl HostEvidence {
    pub fn capture() -> Self {
        let environment: BTreeMap<String, OsString> = std::env::vars_os()
            .filter_map(|(name, value)| name.into_string().ok().map(|name| (name, value)))
            .collect();
        let current_exe = std::env::current_exe()
            .ok()
            .map(|path| config::resolve_lexical(&path));
        let bundle_root = resolve_bundle_root(&environment, current_exe.as_deref());
        Self {
            bundle_root,
            current_exe,
            path_cli: find_on_path("uni-edit", &environment),
            bash_path: find_bash(&environment),
            git_path: find_on_path("git", &environment),
            environment,
        }
    }
}

pub fn doctor(
    start_path: &Path,
    explicit_config: Option<&PathBuf>,
    requested_adapter: &str,
    runner: &dyn ProcessRunner,
    host: &HostEvidence,
) -> UeResult<Map<String, Value>> {
    validate_requested_adapter(requested_adapter)?;
    let start = config::resolve_lexical(start_path);
    let mut checks = Vec::new();

    checks.push(Value::Object(diagnostic_check(
        "runtime",
        "pass",
        &format!(
            "Rust {} ({}-{})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::ARCH,
            std::env::consts::OS
        ),
        None,
    )));

    let cli_ok = host.current_exe.as_deref().is_some_and(is_executable_file);
    checks.push(Value::Object(diagnostic_check(
        "cli",
        if cli_ok { "pass" } else { "fail" },
        &format!(
            "executable={}, path_cli={}",
            display_optional_path(host.current_exe.as_deref()),
            display_optional_path(host.path_cli.as_deref())
        ),
        if cli_ok {
            None
        } else {
            Some("Install the native uni-edit binary and ensure it is executable.")
        },
    )));

    match config::check_config(&start, explicit_config) {
        // An absent config leaves every path unmanaged, which still edits and
        // verifies, so it only warns; a config that exists or was named
        // explicitly but cannot load stays a failure.
        Err(error) if error.code == "config_not_found" => {
            checks.push(Value::Object(diagnostic_check(
                "config",
                "warn",
                &format!(
                    "{}; every path is unmanaged: edits and verification work, but no managed policy is enforced",
                    error.message
                ),
                Some("Run uni-edit init --scan, then review and activate the proposal."),
            )))
        }
        Err(error) => checks.push(Value::Object(diagnostic_check(
            "config",
            "fail",
            &error.message,
            Some("Run uni-edit init --scan, then review and activate the proposal."),
        ))),
        Ok(checked_config) => {
            let config_ok = checked_config
                .get("ok")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let issue_count = checked_config
                .get("issues")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let config_path = checked_config
                .get("config_path")
                .and_then(Value::as_str)
                .unwrap_or("None");
            let rule_count = checked_config
                .get("rule_count")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            checks.push(Value::Object(diagnostic_check(
                "config",
                if config_ok { "pass" } else { "fail" },
                &format!("{config_path} ({rule_count} rules, {issue_count} issues)"),
                if config_ok {
                    None
                } else {
                    Some("Fix issues reported by uni-edit config check.")
                },
            )));

            let wide_policy = checked_config
                .get("defaults")
                .and_then(Value::as_object)
                .and_then(|defaults| defaults.get("managed"))
                .and_then(Value::as_bool)
                == Some(true);
            let has_managed_rule = checked_config
                .get("rules")
                .and_then(Value::as_array)
                .is_some_and(|rules| {
                    rules.iter().any(|rule| {
                        rule.as_object()
                            .and_then(|rule| rule.get("managed"))
                            .and_then(Value::as_bool)
                            == Some(true)
                    })
                });
            let policy_check = if wide_policy {
                diagnostic_check(
                    "policy_scope",
                    "warn",
                    "defaults.managed=true applies the workflow broadly",
                    Some("Prefer explicit risky-path rules for new repositories."),
                )
            } else if !has_managed_rule {
                diagnostic_check(
                    "policy_scope",
                    "warn",
                    "no managed rule protects any path",
                    Some("Add at least one explicit managed rule."),
                )
            } else {
                diagnostic_check("policy_scope", "pass", "explicit managed rules found", None)
            };
            checks.push(Value::Object(policy_check));
        }
    }

    if host.git_path.is_none() {
        checks.push(Value::Object(diagnostic_check(
            "git",
            "fail",
            "git executable not found",
            Some("Install Git to enable changed-file baseline verification."),
        )));
    } else {
        match git::find_root(runner, &start) {
            Ok(root) => checks.push(Value::Object(diagnostic_check(
                "git",
                "pass",
                &format!("repository={}", config::display_path(&root)),
                None,
            ))),
            Err(error) => checks.push(Value::Object(diagnostic_check(
                "git",
                "warn",
                &error.message,
                Some("Initialize a Git repository to enable baseline verification."),
            ))),
        }
    }

    let adapter_name = detect_adapter(requested_adapter, &host.environment);
    let adapter_result =
        diagnose_adapter(&adapter_name, &host.bundle_root, host.bash_path.as_deref())?;
    let enforcement = adapter_result
        .get("enforcement")
        .and_then(Value::as_str)
        .unwrap_or("unavailable");
    let adapter_status = match enforcement {
        "unavailable" => "fail",
        "guidance_only" => "warn",
        _ => "pass",
    };
    let adapter_action = adapter_result.get("action").and_then(Value::as_str);
    checks.push(Value::Object(diagnostic_check(
        "adapter",
        adapter_status,
        &format!(
            "{}: enforcement={}, bootstrap={}, skill={}, hooks={}, write_guard={}, post_verify={}",
            adapter_result["name"].as_str().unwrap_or(&adapter_name),
            enforcement,
            python_bool(
                adapter_result["bootstrap_available"]
                    .as_bool()
                    .unwrap_or(false)
            ),
            python_bool(adapter_result["skill_available"].as_bool().unwrap_or(false)),
            python_bool(adapter_result["hooks_available"].as_bool().unwrap_or(false)),
            python_bool(
                adapter_result["write_guard_available"]
                    .as_bool()
                    .unwrap_or(false)
            ),
            python_bool(
                adapter_result["post_write_verify_available"]
                    .as_bool()
                    .unwrap_or(false)
            ),
        ),
        adapter_action,
    )));

    let failures = check_names(&checks, "fail");
    let warnings = check_names(&checks, "warn");
    let mut result = Map::new();
    result.insert("ok".to_string(), json!(failures.is_empty()));
    result.insert("root".to_string(), json!(config::display_path(&start)));
    result.insert("checks".to_string(), Value::Array(checks));
    result.insert("failures".to_string(), Value::Array(failures));
    result.insert("warnings".to_string(), Value::Array(warnings));
    result.insert("adapter".to_string(), Value::Object(adapter_result));
    // Telemetry is a status surface, not a check: being off is normal and
    // must never warn or fail (ADR-0067).
    result.insert(
        "telemetry".to_string(),
        Value::Object(crate::telemetry::status_json()),
    );
    Ok(result)
}

pub fn detect_adapter(requested: &str, environment: &BTreeMap<String, OsString>) -> String {
    if requested != "auto" {
        return requested.to_string();
    }
    for (name, adapter) in DETECTION_ORDER {
        if environment_value(environment, name).is_some_and(|value| !value.is_empty()) {
            return adapter.to_string();
        }
    }
    "standalone".to_string()
}

pub fn diagnose_adapter(
    name: &str,
    bundle_root: &Path,
    bash_path: Option<&Path>,
) -> UeResult<Map<String, Value>> {
    validate_adapter_name(name)?;
    let required_artifacts = adapter_artifacts(name);
    let hook_artifacts = adapter_hooks(name);
    let mut artifacts = Vec::new();
    let mut artifact_issues = Vec::new();
    let mut hook_issues = Vec::new();

    for relative_path in required_artifacts {
        let path = bundle_root.join(relative_path);
        let executable_required = executable_required(name, relative_path);
        let issue = if !path.is_file() {
            Some(format!("missing:{relative_path}"))
        } else if executable_required && !is_executable_file(&path) {
            Some(format!("not_executable:{relative_path}"))
        } else {
            None
        };
        let available = issue.is_none();
        let mut artifact = Map::new();
        artifact.insert("path".to_string(), json!(relative_path));
        artifact.insert("available".to_string(), json!(available));
        artifact.insert(
            "executable_required".to_string(),
            json!(executable_required),
        );
        if executable_required {
            artifact.insert("executable".to_string(), json!(is_executable_file(&path)));
        }
        artifacts.push(Value::Object(artifact));
        if let Some(issue) = issue {
            if hook_artifacts.contains(relative_path) {
                hook_issues.push(Value::String(issue.clone()));
            }
            artifact_issues.push(Value::String(issue));
        }
    }

    let artifact_available = |relative_path: &str| {
        required_artifacts.contains(&relative_path)
            && !artifact_issues.iter().any(|issue| {
                issue
                    .as_str()
                    .is_some_and(|issue| issue.ends_with(relative_path))
            })
    };
    let bootstrap_available = artifact_available(SHARED_BOOTSTRAP);
    let skill_available = artifact_available(SHARED_SKILL);
    let hooks_available = !hook_artifacts.is_empty() && hook_issues.is_empty();
    let runtime_required = matches!(name, "claude" | "cursor");
    let runtime = if runtime_required {
        "bash"
    } else if name == "standalone" {
        "none"
    } else {
        "host_managed"
    };
    let runtime_available = runtime_required.then_some(bash_path.is_some());
    let artifacts_available = artifact_issues.is_empty();
    let adapter_available = artifacts_available && runtime_available != Some(false);
    let write_guard_available = name == "claude" && adapter_available && hooks_available;
    let post_write_verify_available = write_guard_available;

    let (enforcement, action): (&str, Option<String>) = if name == "standalone" {
        (
            "guidance_only",
            Some(
                "Use uni-edit directly and add a host adapter if native write tools must be blocked."
                    .to_string(),
            ),
        )
    } else if !adapter_available {
        let mut actions = Vec::new();
        if !artifact_issues.is_empty() {
            actions.push("Restore the adapter artifacts listed in artifact_issues.");
        }
        if runtime_available == Some(false) {
            actions.push("Install Bash so this adapter's hook commands can run.");
        }
        actions.push("Do not assume managed writes are blocked until these checks pass.");
        ("unavailable", Some(actions.join(" ")))
    } else if write_guard_available && post_write_verify_available {
        ("hard_guardrail", None)
    } else {
        ("guidance_only", Some(guidance_action(name).to_string()))
    };

    let mut result = Map::new();
    result.insert("name".to_string(), json!(name));
    result.insert("enforcement".to_string(), json!(enforcement));
    result.insert(
        "artifacts_available".to_string(),
        json!(artifacts_available),
    );
    result.insert("artifacts".to_string(), Value::Array(artifacts));
    result.insert("artifact_issues".to_string(), Value::Array(artifact_issues));
    result.insert(
        "bootstrap_available".to_string(),
        json!(bootstrap_available),
    );
    result.insert("skill_available".to_string(), json!(skill_available));
    result.insert("runtime".to_string(), json!(runtime));
    result.insert(
        "runtime_available".to_string(),
        runtime_available.map_or(Value::Null, |available| json!(available)),
    );
    result.insert("bash_available".to_string(), json!(bash_path.is_some()));
    result.insert(
        "bash_path".to_string(),
        bash_path.map_or(Value::Null, |path| json!(config::display_path(path))),
    );
    result.insert("hooks_available".to_string(), json!(hooks_available));
    result.insert("hook_issues".to_string(), Value::Array(hook_issues));
    result.insert(
        "write_guard_available".to_string(),
        json!(write_guard_available),
    );
    result.insert(
        "post_write_verify_available".to_string(),
        json!(post_write_verify_available),
    );
    result.insert(
        "action".to_string(),
        action.map_or(Value::Null, Value::String),
    );
    Ok(result)
}

pub fn resolve_bundle_root(
    environment: &BTreeMap<String, OsString>,
    current_exe: Option<&Path>,
) -> PathBuf {
    for name in ["CLAUDE_PLUGIN_ROOT", "UNI_EDIT_REPO_ROOT"] {
        if let Some(value) = environment_value(environment, name) {
            let trimmed = value.to_string_lossy().trim().to_string();
            if !trimmed.is_empty() {
                return config::resolve_lexical(&expand_home(&trimmed, environment));
            }
        }
    }

    if let Some(executable) = current_exe {
        for candidate in executable.ancestors().skip(1) {
            if has_shared_skill(candidate) {
                return config::resolve_lexical(candidate);
            }
        }
        if let Some(prefix) = executable.parent().and_then(Path::parent) {
            let installed = prefix.join("share").join("uni-edit");
            if has_shared_skill(&installed) {
                return config::resolve_lexical(&installed);
            }
        }
    }

    if let Some(manifest_root) = Path::new(env!("CARGO_MANIFEST_DIR")).parent()
        && has_shared_skill(manifest_root)
    {
        return config::resolve_lexical(manifest_root);
    }

    current_exe
        .and_then(Path::parent)
        .map(config::resolve_lexical)
        .unwrap_or_else(|| {
            std::env::current_dir()
                .map(|path| config::resolve_lexical(&path))
                .unwrap_or_else(|_| PathBuf::from("."))
        })
}

fn environment_value<'a>(
    environment: &'a BTreeMap<String, OsString>,
    name: &str,
) -> Option<&'a OsString> {
    #[cfg(windows)]
    {
        environment
            .iter()
            .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value))
    }
    #[cfg(not(windows))]
    {
        environment.get(name)
    }
}

pub fn find_on_path(program: &str, environment: &BTreeMap<String, OsString>) -> Option<PathBuf> {
    let path = environment_value(environment, "PATH")?;
    let suffixes = executable_suffixes(environment);
    for directory in std::env::split_paths(path) {
        for suffix in &suffixes {
            let candidate = directory.join(format!("{program}{suffix}"));
            if is_executable_file(&candidate) {
                return Some(config::resolve_lexical(&candidate));
            }
            #[cfg(windows)]
            if let Some(candidate) = find_windows_case_insensitive_file(&directory, program, suffix)
            {
                return Some(config::resolve_lexical(&candidate));
            }
        }
    }
    None
}

#[cfg(windows)]
fn find_windows_case_insensitive_file(
    directory: &Path,
    program: &str,
    suffix: &str,
) -> Option<PathBuf> {
    let expected = format!("{program}{suffix}");
    std::fs::read_dir(directory)
        .ok()?
        .filter_map(Result::ok)
        .find_map(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(&expected))
                .then(|| entry.path())
                .filter(|path| is_executable_file(path))
        })
}

fn find_bash(environment: &BTreeMap<String, OsString>) -> Option<PathBuf> {
    if let Some(path) = find_on_path("bash", environment) {
        return Some(path);
    }
    #[cfg(windows)]
    {
        for candidate in [
            PathBuf::from("C:/Program Files/Git/bin/bash.exe"),
            PathBuf::from("C:/Program Files (x86)/Git/bin/bash.exe"),
        ] {
            if candidate.is_file() {
                return Some(config::resolve_lexical(&candidate));
            }
        }
    }
    None
}

fn executable_suffixes(environment: &BTreeMap<String, OsString>) -> Vec<String> {
    #[cfg(windows)]
    {
        let mut suffixes = vec![String::new()];
        if let Some(path_ext) = environment_value(environment, "PATHEXT") {
            suffixes.extend(
                path_ext
                    .to_string_lossy()
                    .split(';')
                    .filter(|suffix| !suffix.is_empty())
                    .map(str::to_ascii_lowercase),
            );
        } else {
            suffixes.extend([".com", ".exe", ".bat", ".cmd"].map(str::to_string));
        }
        suffixes
    }
    #[cfg(not(windows))]
    {
        let _ = environment;
        vec![String::new()]
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn validate_requested_adapter(name: &str) -> UeResult<()> {
    if SUPPORTED_ADAPTERS.contains(&name) {
        return Ok(());
    }
    Err(unsupported_adapter(name, &SORTED_ADAPTERS))
}

fn validate_adapter_name(name: &str) -> UeResult<()> {
    const NAMES: [&str; 6] = [
        "claude",
        "codex",
        "cursor",
        "gemini",
        "opencode",
        "standalone",
    ];
    if NAMES.contains(&name) {
        return Ok(());
    }
    Err(unsupported_adapter(name, &NAMES))
}

fn unsupported_adapter(name: &str, expected: &[&str]) -> UniEditError {
    UniEditError::new(
        "invalid_arguments",
        format!(
            "unsupported adapter '{name}'; expected one of {}",
            expected.join(", ")
        ),
    )
}

fn adapter_artifacts(name: &str) -> &'static [&'static str] {
    match name {
        "standalone" => &[],
        "claude" => &[
            ".claude-plugin/plugin.json",
            SHARED_BOOTSTRAP,
            SHARED_SKILL,
            "hooks/hooks.json",
            "hooks/run-hook.cmd",
            "hooks/lib.sh",
            "hooks/session-start",
            "hooks/pre-tool-guard",
            "hooks/pre-tool-bash-guard",
            "hooks/post-tool-verify",
        ],
        "cursor" => &[
            ".cursor-plugin/plugin.json",
            SHARED_BOOTSTRAP,
            SHARED_SKILL,
            "hooks/hooks-cursor.json",
            "hooks/run-hook.cmd",
            "hooks/lib.sh",
            "hooks/session-start",
        ],
        "opencode" => &[
            ".opencode/plugins/uni-edit.js",
            SHARED_BOOTSTRAP,
            SHARED_SKILL,
        ],
        "gemini" => &["GEMINI.md", SHARED_BOOTSTRAP, SHARED_SKILL],
        "codex" => &["AGENTS.md", SHARED_BOOTSTRAP, SHARED_SKILL],
        _ => &[],
    }
}

fn adapter_hooks(name: &str) -> &'static [&'static str] {
    match name {
        "claude" => &[
            "hooks/hooks.json",
            "hooks/run-hook.cmd",
            "hooks/lib.sh",
            "hooks/session-start",
            "hooks/pre-tool-guard",
            "hooks/pre-tool-bash-guard",
            "hooks/post-tool-verify",
        ],
        "cursor" => &[
            "hooks/hooks-cursor.json",
            "hooks/run-hook.cmd",
            "hooks/lib.sh",
            "hooks/session-start",
        ],
        _ => &[],
    }
}

fn executable_required(adapter: &str, relative_path: &str) -> bool {
    match adapter {
        "claude" => matches!(
            relative_path,
            "hooks/run-hook.cmd"
                | "hooks/session-start"
                | "hooks/pre-tool-guard"
                | "hooks/pre-tool-bash-guard"
                | "hooks/post-tool-verify"
        ),
        "cursor" => matches!(relative_path, "hooks/run-hook.cmd" | "hooks/session-start"),
        _ => false,
    }
}

fn guidance_action(name: &str) -> &'static str {
    match name {
        "cursor" => {
            "Cursor injects the shared policy at SessionStart but does not block native writes; use least-privilege host permissions for hard enforcement."
        }
        "opencode" => {
            "OpenCode injects the shared policy and exposes detailed guidance on demand, but it does not block native writes."
        }
        "gemini" => {
            "Gemini imports the shared policy and points to detailed guidance on demand, but instruction files do not block native writes."
        }
        "codex" => {
            "Codex receives repository policy through AGENTS.md, but that guidance does not itself block native writes."
        }
        _ => "Use uni-edit directly and do not assume native writes are blocked.",
    }
}

fn diagnostic_check(
    name: &str,
    status: &str,
    message: &str,
    action: Option<&str>,
) -> Map<String, Value> {
    let mut result = Map::new();
    result.insert("name".to_string(), json!(name));
    result.insert("status".to_string(), json!(status));
    result.insert("message".to_string(), json!(message));
    if let Some(action) = action {
        result.insert("action".to_string(), json!(action));
    }
    result
}

fn check_names(checks: &[Value], status: &str) -> Vec<Value> {
    checks
        .iter()
        .filter_map(Value::as_object)
        .filter(|check| check.get("status").and_then(Value::as_str) == Some(status))
        .filter_map(|check| check.get("name").cloned())
        .collect()
}

fn display_optional_path(path: Option<&Path>) -> String {
    path.map(config::display_path)
        .unwrap_or_else(|| "None".to_string())
}

fn has_shared_skill(root: &Path) -> bool {
    root.join(SHARED_SKILL).is_file()
}

fn expand_home(value: &str, environment: &BTreeMap<String, OsString>) -> PathBuf {
    let path = Path::new(value);
    let Ok(remainder) = path.strip_prefix("~") else {
        return path.to_path_buf();
    };
    let home = environment_value(environment, "HOME")
        .or_else(|| environment_value(environment, "USERPROFILE"));
    match home {
        Some(home) => PathBuf::from(home).join(remainder),
        None => path.to_path_buf(),
    }
}

fn python_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}
