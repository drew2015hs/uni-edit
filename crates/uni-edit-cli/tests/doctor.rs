use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use uni_edit_rs::doctor::{self, HostEvidence};
use uni_edit_rs::process::{ProcessOutput, ProcessRunner};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

const SHARED: [&str; 2] = [
    "skills/using-uni-edit/BOOTSTRAP.md",
    "skills/using-uni-edit/SKILL.md",
];

fn adapter_files(name: &str) -> &'static [&'static str] {
    match name {
        "standalone" => &[],
        "claude" => &[
            ".claude-plugin/plugin.json",
            "skills/using-uni-edit/BOOTSTRAP.md",
            "skills/using-uni-edit/SKILL.md",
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
            "skills/using-uni-edit/BOOTSTRAP.md",
            "skills/using-uni-edit/SKILL.md",
            "hooks/hooks-cursor.json",
            "hooks/run-hook.cmd",
            "hooks/lib.sh",
            "hooks/session-start",
        ],
        "opencode" => &[
            ".opencode/plugins/uni-edit.js",
            "skills/using-uni-edit/BOOTSTRAP.md",
            "skills/using-uni-edit/SKILL.md",
        ],
        "gemini" => &[
            "GEMINI.md",
            "skills/using-uni-edit/BOOTSTRAP.md",
            "skills/using-uni-edit/SKILL.md",
        ],
        "codex" => &[
            "AGENTS.md",
            "skills/using-uni-edit/BOOTSTRAP.md",
            "skills/using-uni-edit/SKILL.md",
        ],
        _ => panic!("unknown adapter fixture: {name}"),
    }
}

fn requires_executable(path: &str) -> bool {
    matches!(
        path,
        "hooks/run-hook.cmd"
            | "hooks/session-start"
            | "hooks/pre-tool-guard"
            | "hooks/pre-tool-bash-guard"
            | "hooks/post-tool-verify"
    )
}

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-doctor-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    fn write(&self, relative: &str, raw: &[u8]) -> PathBuf {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, raw).unwrap();
        path
    }

    fn materialize_adapter(&self, name: &str) {
        for relative in adapter_files(name) {
            let path = self.write(relative, b"fixture\n");
            if requires_executable(relative) {
                make_executable(&path);
            }
        }
    }

    fn executable(&self, relative: &str) -> PathBuf {
        let path = self.write(relative, b"fixture executable\n");
        make_executable(&path);
        path
    }

    fn explicit_policy_config(&self) {
        self.write(
            ".uni-edit.toml",
            b"[defaults]\nencoding = \"auto\"\nnewline = \"preserve\"\nmanaged = false\n\n[[rules]]\nglob = \"legacy/**\"\nencoding = \"gbk\"\nnewline = \"preserve\"\nmanaged = true\n",
        );
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) {}

#[cfg(unix)]
fn make_non_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o644);
    fs::set_permissions(path, permissions).unwrap();
}

struct ScriptedRunner {
    outputs: RefCell<VecDeque<ProcessOutput>>,
}

impl ScriptedRunner {
    fn new(outputs: Vec<ProcessOutput>) -> Self {
        Self {
            outputs: RefCell::new(outputs.into()),
        }
    }
}

impl ProcessRunner for ScriptedRunner {
    fn output(
        &self,
        _program: &OsStr,
        _args: &[OsString],
        _cwd: Option<&Path>,
    ) -> io::Result<ProcessOutput> {
        Ok(self
            .outputs
            .borrow_mut()
            .pop_front()
            .expect("scripted process output"))
    }
}

struct PanicRunner;

impl ProcessRunner for PanicRunner {
    fn output(
        &self,
        _program: &OsStr,
        _args: &[OsString],
        _cwd: Option<&Path>,
    ) -> io::Result<ProcessOutput> {
        panic!("process runner must not be called")
    }
}

fn process_output(exit_code: i32, stdout: Vec<u8>, stderr: &[u8]) -> ProcessOutput {
    ProcessOutput {
        exit_code: Some(exit_code),
        stdout,
        stderr: stderr.to_vec(),
    }
}

fn host(
    workspace: &Workspace,
    adapter: &str,
    git_available: bool,
    bash_available: bool,
) -> HostEvidence {
    workspace.materialize_adapter(adapter);
    let executable = workspace.executable("bin/uni-edit");
    HostEvidence {
        bundle_root: workspace.path.clone(),
        current_exe: Some(executable.clone()),
        path_cli: None,
        bash_path: bash_available.then_some(executable.clone()),
        git_path: git_available.then_some(executable),
        environment: BTreeMap::new(),
    }
}

fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect()
}

#[test]
fn adapter_capability_matrix_is_host_specific() {
    let expected = [
        ("standalone", "guidance_only", false, false),
        ("claude", "hard_guardrail", true, true),
        ("cursor", "guidance_only", true, false),
        ("opencode", "guidance_only", false, false),
        ("gemini", "guidance_only", false, false),
        ("codex", "guidance_only", false, false),
    ];
    for (name, enforcement, hooks, guard) in expected {
        let workspace = Workspace::new();
        workspace.materialize_adapter(name);
        let bash = workspace.executable("bin/bash");
        let result = doctor::diagnose_adapter(name, &workspace.path, Some(&bash)).unwrap();
        assert_eq!(result["enforcement"], enforcement, "adapter={name}");
        assert_eq!(result["hooks_available"], hooks, "adapter={name}");
        assert_eq!(result["write_guard_available"], guard, "adapter={name}");
        assert_eq!(result["post_write_verify_available"], guard);
        assert_eq!(result["artifact_issues"], Value::Array(Vec::new()));
        assert_eq!(result["bootstrap_available"], name != "standalone");
        assert_eq!(result["skill_available"], name != "standalone");
        if matches!(name, "claude" | "cursor") {
            assert_eq!(result["runtime"], "bash");
            assert_eq!(result["runtime_available"], true);
        } else {
            assert_eq!(result["runtime_available"], Value::Null);
        }
    }
}

#[test]
fn adapter_failures_are_scoped_and_missing_bash_is_conservative() {
    let workspace = Workspace::new();
    for name in ["claude", "cursor", "opencode", "gemini", "codex"] {
        workspace.materialize_adapter(name);
    }
    fs::remove_file(workspace.path.join(".cursor-plugin/plugin.json")).unwrap();
    let bash = workspace.executable("bin/bash");

    let cursor = doctor::diagnose_adapter("cursor", &workspace.path, Some(&bash)).unwrap();
    assert_eq!(cursor["enforcement"], "unavailable");
    assert_eq!(
        strings(&cursor["artifact_issues"]),
        vec!["missing:.cursor-plugin/plugin.json"]
    );
    let claude = doctor::diagnose_adapter("claude", &workspace.path, Some(&bash)).unwrap();
    assert_eq!(claude["enforcement"], "hard_guardrail");

    let no_bash = doctor::diagnose_adapter("claude", &workspace.path, None).unwrap();
    assert_eq!(no_bash["enforcement"], "unavailable");
    assert_eq!(no_bash["runtime_available"], false);
    assert!(no_bash["action"].as_str().unwrap().contains("Install Bash"));
    let opencode = doctor::diagnose_adapter("opencode", &workspace.path, None).unwrap();
    assert_eq!(opencode["enforcement"], "guidance_only");
    assert_eq!(opencode["runtime_available"], Value::Null);
}

#[cfg(unix)]
#[test]
fn hook_executable_permission_is_part_of_adapter_health() {
    let workspace = Workspace::new();
    workspace.materialize_adapter("claude");
    let hook = workspace.path.join("hooks/pre-tool-guard");
    make_non_executable(&hook);
    let bash = workspace.executable("bin/bash");

    let result = doctor::diagnose_adapter("claude", &workspace.path, Some(&bash)).unwrap();
    assert_eq!(result["enforcement"], "unavailable");
    assert!(strings(&result["artifact_issues"]).contains(&"not_executable:hooks/pre-tool-guard"));
    assert!(strings(&result["hook_issues"]).contains(&"not_executable:hooks/pre-tool-guard"));
}

#[test]
fn adapter_detection_and_bundle_resolution_have_stable_priority() {
    let workspace = Workspace::new();
    let codex_root = workspace.path.join("codex");
    let cursor_root = workspace.path.join("cursor");
    let claude_root = workspace.path.join("claude");
    for root in [&codex_root, &cursor_root, &claude_root] {
        fs::create_dir(root).unwrap();
    }
    let mut environment = BTreeMap::new();
    environment.insert(
        "CODEX_HOME".to_string(),
        codex_root.as_os_str().to_os_string(),
    );
    environment.insert(
        "CURSOR_PLUGIN_ROOT".to_string(),
        cursor_root.as_os_str().to_os_string(),
    );
    environment.insert(
        "CLAUDE_PLUGIN_ROOT".to_string(),
        claude_root.as_os_str().to_os_string(),
    );
    assert_eq!(doctor::detect_adapter("auto", &environment), "claude");
    assert_eq!(doctor::detect_adapter("gemini", &environment), "gemini");

    let explicit = workspace.path.join("explicit");
    fs::create_dir(&explicit).unwrap();
    environment.insert(
        "UNI_EDIT_REPO_ROOT".to_string(),
        explicit.as_os_str().to_os_string(),
    );
    assert_eq!(
        doctor::resolve_bundle_root(&environment, None),
        claude_root.canonicalize().unwrap()
    );
    environment.remove("CLAUDE_PLUGIN_ROOT");
    assert_eq!(
        doctor::resolve_bundle_root(&environment, None),
        explicit.canonicalize().unwrap()
    );

    environment.remove("UNI_EDIT_REPO_ROOT");
    let checkout = workspace.path.join("checkout");
    for shared in SHARED {
        let path = checkout.join(shared);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"fixture\n").unwrap();
    }
    let executable = checkout.join("target/release/uni-edit");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::write(&executable, b"binary\n").unwrap();
    assert_eq!(
        doctor::resolve_bundle_root(&environment, Some(&executable)),
        checkout.canonicalize().unwrap()
    );
}

#[cfg(windows)]
#[test]
fn windows_environment_lookup_is_case_insensitive_for_runtime_evidence() {
    let workspace = Workspace::new();
    let bin = workspace.path.join("bin");
    fs::create_dir(&bin).unwrap();
    let git = workspace.executable("bin/git.ExE");
    let mut environment = BTreeMap::new();
    environment.insert("Path".to_string(), bin.as_os_str().to_os_string());
    environment.insert("pAtHeXt".to_string(), OsString::from(".ExE;.CMD"));
    environment.insert(
        "cOdEx_HoMe".to_string(),
        workspace.path.as_os_str().to_os_string(),
    );
    environment.insert(
        "uNi_EdIt_RePo_RoOt".to_string(),
        workspace.path.as_os_str().to_os_string(),
    );

    assert_eq!(
        doctor::find_on_path("git", &environment),
        Some(git.canonicalize().unwrap())
    );
    assert_eq!(doctor::detect_adapter("auto", &environment), "codex");
    assert_eq!(
        doctor::resolve_bundle_root(&environment, None),
        workspace.path.canonicalize().unwrap()
    );
}

#[test]
fn native_doctor_reports_runtime_config_git_and_adapter_evidence() {
    let workspace = Workspace::new();
    workspace.explicit_policy_config();
    let host = host(&workspace, "codex", true, false);
    let mut root = workspace.path.as_os_str().as_encoded_bytes().to_vec();
    root.push(b'\n');
    let runner = ScriptedRunner::new(vec![process_output(0, root, b"")]);

    let result = doctor::doctor(&workspace.path, None, "codex", &runner, &host).unwrap();
    assert_eq!(result["ok"], true);
    let checks = result["checks"].as_array().unwrap();
    let names: Vec<&str> = checks
        .iter()
        .map(|check| check["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["runtime", "cli", "config", "policy_scope", "git", "adapter"]
    );
    assert!(!names.contains(&"python"));
    assert!(checks[0]["message"].as_str().unwrap().starts_with("Rust "));
    assert_eq!(checks[1]["status"], "pass");
    assert!(
        checks[1]["message"]
            .as_str()
            .unwrap()
            .contains("path_cli=None")
    );
    assert_eq!(checks[3]["status"], "pass");
    assert_eq!(checks[4]["status"], "pass");
    assert_eq!(strings(&result["warnings"]), vec!["adapter"]);
}

#[test]
fn missing_config_is_a_warning_while_missing_git_stays_a_failure() {
    let workspace = Workspace::new();
    let host = host(&workspace, "standalone", false, false);
    let result = doctor::doctor(&workspace.path, None, "standalone", &PanicRunner, &host).unwrap();

    assert_eq!(result["ok"], false);
    assert_eq!(strings(&result["failures"]), vec!["git"]);
    assert_eq!(strings(&result["warnings"]), vec!["config", "adapter"]);
    let config = &result["checks"][2];
    assert_eq!(config["name"], "config");
    assert_eq!(config["status"], "warn");
    assert!(
        config["message"]
            .as_str()
            .unwrap()
            .contains("every path is unmanaged")
    );
    assert!(config["action"].as_str().unwrap().contains("init --scan"));
}

#[test]
fn a_config_less_repository_keeps_doctor_ok() {
    let workspace = Workspace::new();
    let host = host(&workspace, "standalone", true, false);
    let mut root = workspace.path.as_os_str().as_encoded_bytes().to_vec();
    root.push(b'\n');
    let runner = ScriptedRunner::new(vec![process_output(0, root, b"")]);
    let result = doctor::doctor(&workspace.path, None, "standalone", &runner, &host).unwrap();

    assert_eq!(result["ok"], true);
    assert_eq!(strings(&result["failures"]), Vec::<&str>::new());
    assert_eq!(strings(&result["warnings"]), vec!["config", "adapter"]);
}

#[test]
fn an_unloadable_config_is_still_a_failure() {
    let workspace = Workspace::new();
    let host = host(&workspace, "standalone", true, false);
    let repository_runner = || {
        let mut root = workspace.path.as_os_str().as_encoded_bytes().to_vec();
        root.push(b'\n');
        ScriptedRunner::new(vec![process_output(0, root, b"")])
    };

    let absent = workspace.path.join("absent.toml");
    let named = doctor::doctor(
        &workspace.path,
        Some(&absent),
        "standalone",
        &repository_runner(),
        &host,
    )
    .unwrap();
    assert_eq!(named["ok"], false);
    assert_eq!(strings(&named["failures"]), vec!["config"]);

    workspace.write(".uni-edit.toml", b"[defaults\n");
    let invalid = doctor::doctor(
        &workspace.path,
        None,
        "standalone",
        &repository_runner(),
        &host,
    )
    .unwrap();
    assert_eq!(invalid["ok"], false);
    assert_eq!(strings(&invalid["failures"]), vec!["config"]);
}

#[test]
fn non_git_directory_is_a_warning_not_a_product_failure() {
    let workspace = Workspace::new();
    workspace.explicit_policy_config();
    let host = host(&workspace, "standalone", true, false);
    let runner = ScriptedRunner::new(vec![process_output(
        128,
        Vec::new(),
        b"fatal: not a git repository\n",
    )]);
    let result = doctor::doctor(&workspace.path, None, "standalone", &runner, &host).unwrap();

    assert_eq!(result["ok"], true);
    assert_eq!(strings(&result["failures"]), Vec::<&str>::new());
    assert_eq!(strings(&result["warnings"]), vec!["git", "adapter"]);
}

#[test]
fn cli_help_and_all_presentations_are_stable_and_native() {
    let help = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["doctor", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert_eq!(help.stdout, uni_edit_rs::help::DOCTOR.as_bytes());

    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo = manifest
        .ancestors()
        .find(|dir| dir.join("corpus").is_dir())
        .unwrap();
    let command = |mode: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"));
        command
            .current_dir(repo)
            .env("UNI_EDIT_REPO_ROOT", repo)
            .args(["doctor", ".", "--adapter", "codex"]);
        if let Some(mode) = mode {
            command.arg(mode);
        }
        command.output().unwrap()
    };

    let agent = command(Some("--agent"));
    assert!(
        agent.status.success(),
        "{}",
        String::from_utf8_lossy(&agent.stderr)
    );
    let agent_payload: Value = serde_json::from_slice(&agent.stdout).unwrap();
    assert_eq!(agent_payload["ok"], true);
    assert_eq!(agent_payload["adapter"]["name"], "codex");
    assert_eq!(agent_payload["adapter"]["enforcement"], "guidance_only");
    assert!(agent_payload.get("checks").is_none());
    assert!(
        agent_payload["root"]
            .as_str()
            .is_some_and(|root| !root.is_empty())
    );
    let findings = agent_payload["findings"].as_array().unwrap();
    assert!(findings.iter().all(|finding| finding["status"] != "pass"));
    let adapter = findings
        .iter()
        .find(|finding| finding["name"] == "adapter")
        .expect("a guidance-only adapter is reported as a finding");
    assert_eq!(adapter["status"], "warn");
    assert!(adapter["message"].as_str().unwrap().starts_with("codex: "));

    let detailed = command(Some("--json"));
    assert!(detailed.status.success());
    let detailed_payload: Value = serde_json::from_slice(&detailed.stdout).unwrap();
    let check_names: Vec<&str> = detailed_payload["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["name"].as_str().unwrap())
        .collect();
    assert!(check_names.contains(&"runtime"));
    assert!(!check_names.contains(&"python"));

    let plain = command(None);
    assert!(plain.status.success());
    let plain = String::from_utf8(plain.stdout).unwrap();
    assert!(plain.starts_with("ok: True\nroot: "));
    assert!(plain.contains("\ncheck[runtime]: pass - Rust "));
    assert!(plain.contains("\ncheck[adapter]: warn - codex: enforcement=guidance_only"));

    let invalid = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .current_dir(repo)
        .args(["doctor", "--adapter", "invalid", "--agent"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    let invalid_payload: Value = serde_json::from_slice(&invalid.stderr).unwrap();
    assert_eq!(invalid_payload["error"], "invalid_arguments");
    assert!(
        invalid_payload["message"]
            .as_str()
            .unwrap()
            .contains("unsupported adapter 'invalid'")
    );

    let conflicting = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["doctor", "--json", "--agent"])
        .output()
        .unwrap();
    assert!(!conflicting.status.success());
}

#[test]
fn agent_projection_names_the_checked_root_and_each_finding() {
    let workspace = Workspace::new();
    let output = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["doctor", "--adapter", "standalone", "--agent"])
        .arg(&workspace.path)
        .output()
        .unwrap();
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.success(), payload["ok"] == true);
    let root = payload["root"].as_str().unwrap();
    let label = workspace.path.file_name().unwrap().to_str().unwrap();
    assert!(root.ends_with(label), "root={root}");
    let config = payload["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["name"] == "config")
        .expect("a missing config is reported as a finding");
    assert_eq!(config["status"], "warn");
    assert!(config["message"].as_str().unwrap().contains("unmanaged"));
    assert!(config["action"].as_str().unwrap().contains("init --scan"));
    assert!(!strings(&payload["failures"]).contains(&"config"));
}
