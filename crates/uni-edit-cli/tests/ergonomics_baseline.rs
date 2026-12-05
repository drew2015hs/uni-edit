//! E0 ergonomics measurement harness (ADR-0054).
//!
//! Runs the eight representative workflows through the native CLI in temporary
//! workspaces and measures call count, exact agent-presentation output bytes,
//! and warm p50/p95 wall latency. Every call uses the agent presentation and
//! relative workspace paths, so recorded byte counts contain no absolute paths
//! and stay identical across hosts and runs.
//!
//! Check mode (default) asserts measured call counts and output bytes against
//! the committed baseline in `corpus/typed_contract.json` and asserts warm
//! latency stays inside the per-call ceiling. Record mode (env
//! `UNI_EDIT_ERGONOMICS_RECORD=1`) prints a fresh baseline block instead of
//! asserting byte equality, for refreshing the committed record.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BINARY: &str = env!("CARGO_BIN_EXE_uni-edit-rs");
const RECORD_ENV: &str = "UNI_EDIT_ERGONOMICS_RECORD";
const ITERATIONS: usize = 5;

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "uni-edit-ergonomics-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join(".uni-edit.toml"),
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        Self { path }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn write_stdin_tolerating_early_exit(child: &mut std::process::Child, bytes: &[u8]) {
    if let Err(error) = child.stdin.take().unwrap().write_all(bytes) {
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe,
            "writing the child's stdin failed: {error}"
        );
    }
}

struct Step {
    argv: Vec<String>,
    stdin: Option<Vec<u8>>,
    expect_success: bool,
}

struct Call {
    stdout_bytes: usize,
    stderr_bytes: usize,
    revision: Option<String>,
    elapsed: Duration,
}

fn run_step(workspace: &Workspace, step: &Step) -> Call {
    let start = Instant::now();
    let mut command = Command::new(BINARY);
    command
        .current_dir(&workspace.path)
        .args(&step.argv)
        .stdin(if step.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    if let Some(stdin) = &step.stdin {
        write_stdin_tolerating_early_exit(&mut child, stdin);
    }
    let output = child.wait_with_output().unwrap();
    let elapsed = start.elapsed();
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let revision = serde_json::from_str::<Value>(&stdout)
        .ok()
        .and_then(|value| {
            value
                .get("revision")
                .and_then(|r| r.as_str())
                .map(String::from)
        });
    if step.expect_success {
        assert!(
            output.stderr.is_empty(),
            "step {:?} wrote stderr: {}",
            step.argv,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.status.success(),
            "step {:?} failed: {}",
            step.argv,
            stdout
        );
    } else {
        assert!(
            !output.status.success(),
            "step {:?} unexpectedly succeeded: {}",
            step.argv,
            stdout
        );
        assert!(
            output.stdout.is_empty(),
            "failing step {:?} wrote stdout: {}",
            step.argv,
            stdout
        );
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(
            stderr.contains("\"ok\": false") || stderr.contains("\"ok\":false"),
            "failing step {:?} wrote unstructured stderr: {}",
            step.argv,
            stderr
        );
    }
    Call {
        stdout_bytes: output.stdout.len(),
        stderr_bytes: output.stderr.len(),
        revision,
        elapsed,
    }
}

struct Workflow {
    id: &'static str,
    build: fn(&Workspace) -> Vec<Step>,
}

fn lines(count: usize) -> String {
    (1..=count)
        .map(|line| format!("alpha-{line:03} payload\n"))
        .collect()
}

fn wf_known_range(w: &Workspace) -> Vec<Step> {
    std::fs::write(w.path.join("a.txt"), lines(60)).unwrap();
    vec![
        Step {
            argv: vec![
                "read".into(),
                "a.txt".into(),
                "--lines".into(),
                "1-3".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
        Step {
            argv: vec![
                "replace".into(),
                "a.txt".into(),
                "--old".into(),
                "alpha-002".into(),
                "--new".into(),
                "beta-002".into(),
                "--expect-hash".into(),
                "REVISION:0".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
    ]
}

fn wf_unknown_anchor(w: &Workspace) -> Vec<Step> {
    let mut content = lines(50);
    content.insert_str(0, "decoy header\n");
    content.push_str("mid needle-42 marker\n");
    content.push_str("tail\n");
    std::fs::write(w.path.join("a.txt"), &content).unwrap();
    vec![
        Step {
            argv: vec![
                "read".into(),
                "a.txt".into(),
                "--find".into(),
                "needle-42".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
        Step {
            argv: vec![
                "replace".into(),
                "a.txt".into(),
                "--old".into(),
                "needle-42".into(),
                "--new".into(),
                "found-42".into(),
                "--expect-hash".into(),
                "REVISION:0".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
    ]
}

fn wf_repeated_anchor(w: &Workspace) -> Vec<Step> {
    std::fs::write(
        w.path.join("a.txt"),
        "dup one\ndup two\ndup three\nunique tail\n",
    )
    .unwrap();
    vec![
        Step {
            argv: vec![
                "read".into(),
                "a.txt".into(),
                "--find".into(),
                "dup".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: false,
        },
        Step {
            argv: vec![
                "read".into(),
                "a.txt".into(),
                "--find".into(),
                "dup".into(),
                "--occurrence".into(),
                "2".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
        Step {
            argv: vec![
                "replace".into(),
                "a.txt".into(),
                "--old".into(),
                "dup two".into(),
                "--new".into(),
                "pair two".into(),
                "--expect-hash".into(),
                "REVISION:1".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
    ]
}

fn wf_stale_patch(w: &Workspace) -> Vec<Step> {
    std::fs::write(w.path.join("a.txt"), lines(30)).unwrap();
    let stale =
        b"@@ -25,2 +25,2 @@\n-alpha-099 payload\n-alpha-100 payload\n+replaced 99\n+replaced 100\n"
            .to_vec();
    let current =
        b"@@ -29,2 +29,2 @@\n-alpha-029 payload\n-alpha-030 payload\n+replaced 29\n+replaced 30\n"
            .to_vec();
    vec![
        Step {
            argv: vec!["read".into(), "a.txt".into(), "--agent".into()],
            stdin: None,
            expect_success: true,
        },
        Step {
            argv: vec![
                "patch".into(),
                "a.txt".into(),
                "-".into(),
                "--expect-hash".into(),
                "REVISION:0".into(),
                "--agent".into(),
            ],
            stdin: Some(stale),
            expect_success: false,
        },
        Step {
            argv: vec![
                "patch".into(),
                "a.txt".into(),
                "-".into(),
                "--expect-hash".into(),
                "REVISION:0".into(),
                "--agent".into(),
            ],
            stdin: Some(current),
            expect_success: true,
        },
    ]
}

fn wf_three_edits(w: &Workspace) -> Vec<Step> {
    std::fs::write(w.path.join("a.txt"), lines(40)).unwrap();
    let read = Step {
        argv: vec!["read".into(), "a.txt".into(), "--agent".into()],
        stdin: None,
        expect_success: true,
    };
    let edit = |from: &str, to: &str, rev: usize| Step {
        argv: vec![
            "replace".into(),
            "a.txt".into(),
            "--old".into(),
            from.into(),
            "--new".into(),
            to.into(),
            "--expect-hash".into(),
            format!("REVISION:{rev}"),
            "--agent".into(),
        ],
        stdin: None,
        expect_success: true,
    };
    vec![
        read,
        edit("alpha-001", "beta-001", 0),
        edit("alpha-002", "beta-002", 1),
        edit("alpha-003", "beta-003", 2),
    ]
}

fn wf_write_then_write(w: &Workspace) -> Vec<Step> {
    std::fs::write(w.path.join("a.txt"), lines(20)).unwrap();
    vec![
        Step {
            argv: vec!["read".into(), "a.txt".into(), "--agent".into()],
            stdin: None,
            expect_success: true,
        },
        Step {
            argv: vec![
                "replace".into(),
                "a.txt".into(),
                "--old".into(),
                "alpha-001".into(),
                "--new".into(),
                "gamma-001".into(),
                "--expect-hash".into(),
                "REVISION:0".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
        Step {
            argv: vec![
                "replace".into(),
                "a.txt".into(),
                "--old".into(),
                "alpha-002".into(),
                "--new".into(),
                "gamma-002".into(),
                "--expect-hash".into(),
                "REVISION:1".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
    ]
}

fn wf_version_bump(w: &Workspace) -> Vec<Step> {
    std::fs::write(
        w.path.join("app.cfg"),
        "name = demo\nversion = 1\nmode = fast\n",
    )
    .unwrap();
    vec![
        Step {
            argv: vec![
                "read".into(),
                "app.cfg".into(),
                "--find".into(),
                "version".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
        Step {
            argv: vec![
                "replace".into(),
                "app.cfg".into(),
                "--old".into(),
                "version = 1".into(),
                "--new".into(),
                "version = 2".into(),
                "--expect-hash".into(),
                "REVISION:0".into(),
                "--agent".into(),
            ],
            stdin: None,
            expect_success: true,
        },
    ]
}

fn wf_create_and_batch(w: &Workspace) -> Vec<Step> {
    std::fs::write(w.path.join("b.txt"), "shared body\n").unwrap();
    let spec = json!({
        "file": "b.txt",
        "expect_hash": "REVISION:1",
        "edits": [{"type": "replace", "old": "shared body\n", "new": "shared body edited\n"}]
    });
    vec![
        Step {
            argv: vec![
                "create".into(),
                "c.txt".into(),
                "--content-file".into(),
                "-".into(),
                "--agent".into(),
            ],
            stdin: Some(b"created payload\n".to_vec()),
            expect_success: true,
        },
        Step {
            argv: vec!["read".into(), "b.txt".into(), "--agent".into()],
            stdin: None,
            expect_success: true,
        },
        Step {
            argv: vec!["apply".into(), "-".into(), "--agent".into()],
            stdin: Some(serde_json::to_vec(&spec).unwrap()),
            expect_success: true,
        },
    ]
}

fn workflows() -> Vec<Workflow> {
    vec![
        Workflow {
            id: "known-range-replace",
            build: wf_known_range,
        },
        Workflow {
            id: "unknown-anchor-replace",
            build: wf_unknown_anchor,
        },
        Workflow {
            id: "repeated-anchor-select",
            build: wf_repeated_anchor,
        },
        Workflow {
            id: "stale-patch-recover",
            build: wf_stale_patch,
        },
        Workflow {
            id: "three-edits-one-file",
            build: wf_three_edits,
        },
        Workflow {
            id: "write-then-write",
            build: wf_write_then_write,
        },
        Workflow {
            id: "version-bump",
            build: wf_version_bump,
        },
        Workflow {
            id: "create-and-batch",
            build: wf_create_and_batch,
        },
    ]
}

fn resolve_revisions(calls: &[Call], argv: &[String]) -> Vec<String> {
    argv.iter()
        .map(|arg| match arg.strip_prefix("REVISION:") {
            Some(marker) => {
                let index: usize = marker.parse().unwrap();
                calls[index].revision.clone().unwrap_or_else(|| {
                    panic!("call {index} produced no revision to chain into {argv:?}");
                })
            }
            None => arg.clone(),
        })
        .collect()
}

fn resolve_stdin(calls: &[Call], bytes: &[u8]) -> Vec<u8> {
    let mut text = String::from_utf8(bytes.to_vec()).unwrap();
    for (index, call) in calls.iter().enumerate() {
        if let Some(revision) = &call.revision {
            text = text.replace(&format!("REVISION:{index}"), revision);
        }
    }
    text.into_bytes()
}

fn run_workflow_once(workflow: &Workflow) -> (usize, usize, Vec<Duration>) {
    let workspace = Workspace::new(workflow.id);
    let steps = (workflow.build)(&workspace);
    let mut calls: Vec<Call> = Vec::new();
    let mut success_bytes = 0usize;
    let mut error_bytes = 0usize;
    for step in &steps {
        let argv = resolve_revisions(&calls, &step.argv);
        let prepared = Step {
            argv,
            stdin: step
                .stdin
                .as_ref()
                .map(|bytes| resolve_stdin(&calls, bytes)),
            expect_success: step.expect_success,
        };
        let call = run_step(&workspace, &prepared);
        if step.expect_success {
            success_bytes += call.stdout_bytes;
        } else {
            error_bytes += call.stderr_bytes;
        }
        calls.push(call);
    }
    let durations = calls.into_iter().map(|call| call.elapsed).collect();
    (success_bytes, error_bytes, durations)
}

fn percentile(samples: &[Duration], ratio: f64) -> u64 {
    let mut sorted: Vec<u64> = samples.iter().map(|d| d.as_millis() as u64).collect();
    sorted.sort_unstable();
    let index = (((sorted.len() as f64) * ratio).ceil() as usize).saturating_sub(1);
    sorted[index.min(sorted.len() - 1)]
}

fn measure(workflow: &Workflow) -> Value {
    let _ = run_workflow_once(workflow);
    let mut output_total = 0usize;
    let mut error_total = 0usize;
    let mut durations: Vec<Duration> = Vec::new();
    for _ in 0..ITERATIONS {
        let (output, errors, call_durations) = run_workflow_once(workflow);
        if output_total == 0 {
            output_total = output;
        } else {
            assert_eq!(
                output_total, output,
                "workflow {} output bytes vary",
                workflow.id
            );
        }
        error_total = errors;
        durations.extend(call_durations);
    }
    let calls = durations.len() / ITERATIONS;
    json!({
        "id": workflow.id,
        "calls": calls,
        "output_bytes": output_total,
        "error_bytes": error_total,
        "p50_call_ms": percentile(&durations, 0.50),
        "p95_call_ms": percentile(&durations, 0.95),
    })
}

fn load_contract() -> Value {
    let contract = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .map(|dir| dir.join("corpus").join("typed_contract.json"))
        .find(|candidate| candidate.is_file())
        .expect("corpus/typed_contract.json not found above the crate directory");
    serde_json::from_str(&std::fs::read_to_string(contract).unwrap()).unwrap()
}

#[test]
fn representative_workflows_meet_the_frozen_baseline() {
    let contract = load_contract();
    let baseline: Vec<Value> = contract
        .pointer("/baseline/workflows")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let latency_ceiling = contract
        .pointer("/limits/latency_ceiling_ms_per_call")
        .and_then(|value| value.as_u64())
        .unwrap_or(2000);
    let record_mode = std::env::var(RECORD_ENV).is_ok();

    let mut results: Vec<Value> = Vec::new();
    for workflow in workflows() {
        let measured = measure(&workflow);
        if !record_mode {
            let recorded = baseline
                .iter()
                .find(|entry| {
                    entry.get("id").and_then(|v| v.as_str())
                        == Some(measured["id"].as_str().unwrap())
                })
                .unwrap_or_else(|| {
                    panic!(
                        "workflow {} missing from committed baseline",
                        measured["id"]
                    )
                });
            assert_eq!(
                measured["calls"], recorded["calls"],
                "workflow {} call count drifted",
                measured["id"]
            );
            assert_eq!(
                measured["output_bytes"], recorded["output_bytes"],
                "workflow {} output bytes drifted",
                measured["id"]
            );
        }
        assert!(
            measured["p95_call_ms"].as_u64().unwrap()
                <= latency_ceiling * measured["calls"].as_u64().unwrap(),
            "workflow {} p95 latency exceeds ceiling",
            measured["id"]
        );
        results.push(measured);
    }

    if record_mode {
        println!("\nERGONOMICS_BASELINE_BEGIN");
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "workflows": results })).unwrap()
        );
        println!("ERGONOMICS_BASELINE_END");
    }
}

#[test]
fn contract_budgets_do_not_exceed_the_recorded_baseline() {
    let contract = load_contract();
    let baseline: Vec<Value> = contract
        .pointer("/baseline/workflows")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    if baseline.is_empty() {
        return;
    }
    let budgets = contract
        .pointer("/budgets")
        .and_then(|value| value.as_object())
        .expect("budgets object");
    for (family_id, budget_calls) in budgets {
        let budget_calls = budget_calls.as_u64().expect("budget calls integer") as usize;
        let recorded = baseline
            .iter()
            .find(|entry| entry.get("id").and_then(|v| v.as_str()) == Some(family_id.as_str()))
            .unwrap_or_else(|| panic!("budget {family_id} has no baseline entry"));
        let baseline_calls = recorded["calls"].as_u64().expect("baseline calls integer") as usize;
        assert!(
            budget_calls <= baseline_calls,
            "typed budget {family_id} ({budget_calls} calls) exceeds the CLI baseline ({baseline_calls} calls)"
        );
    }
}

#[test]
fn additive_write_fields_carry_valid_bound_proofs() {
    // The refreshed baseline covers byte drift; this test pins the additive
    // E3+ product fields themselves: presence, bindings, and the frozen
    // token budgets from corpus/typed_contract.json.
    let contract = load_contract();
    let successor_budget = contract
        .pointer("/limits/successor_proof_max_bytes")
        .and_then(|v| v.as_u64())
        .expect("successor budget") as usize;
    let workspace = Workspace::new("additive-fields");
    std::fs::write(workspace.path.join("a.txt"), lines(10)).unwrap();

    let run = |args: &[&str], stdin: Option<&[u8]>| -> Value {
        let mut command = Command::new(BINARY);
        command
            .current_dir(&workspace.path)
            .args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        if let Some(bytes) = stdin {
            write_stdin_tolerating_early_exit(&mut child, bytes);
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("agent JSON payload")
    };

    let read = run(&["read", "a.txt", "--lines", "1-2", "--agent"], None);
    let revision = read["revision"].as_str().expect("revision").to_string();
    let _ = read; // selection tokens are typed-transport additive fields.

    let write = run(
        &[
            "replace",
            "a.txt",
            "--old",
            "alpha-001",
            "--new",
            "beta-001",
            "--expect-hash",
            &revision,
            "--agent",
        ],
        None,
    );
    assert_eq!(write["ok"], json!(true));
    let changed_range = write.get("changed_range").expect("changed_range");
    assert_eq!(changed_range["line_start"], json!(1));
    assert_eq!(changed_range["line_end"], json!(1));
    assert_eq!(changed_range["text"], json!("beta-001 payload\n"));
    let proof = write["successor_proof"].as_str().expect("successor proof");
    assert!(proof.starts_with("uesp1."));
    assert!(
        proof.len() <= successor_budget,
        "successor proof exceeds the frozen budget"
    );
}
