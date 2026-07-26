use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

use uni_edit_rs::git::{GitChangedPath, collect_changed_files, find_root, read_baseline};
use uni_edit_rs::process::{ProcessOutput, ProcessRunner};

#[derive(Debug, Eq, PartialEq)]
struct Call {
    program: OsString,
    args: Vec<OsString>,
    cwd: Option<PathBuf>,
}

struct ScriptedRunner {
    outputs: RefCell<VecDeque<ProcessOutput>>,
    calls: RefCell<Vec<Call>>,
}

impl ScriptedRunner {
    fn new(outputs: Vec<ProcessOutput>) -> Self {
        Self {
            outputs: RefCell::new(outputs.into()),
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl ProcessRunner for ScriptedRunner {
    fn output(
        &self,
        program: &OsStr,
        args: &[OsString],
        cwd: Option<&Path>,
    ) -> io::Result<ProcessOutput> {
        self.calls.borrow_mut().push(Call {
            program: program.to_os_string(),
            args: args.to_vec(),
            cwd: cwd.map(Path::to_path_buf),
        });
        Ok(self
            .outputs
            .borrow_mut()
            .pop_front()
            .expect("scripted process output"))
    }
}

fn output(exit_code: i32, stdout: &[u8]) -> ProcessOutput {
    ProcessOutput {
        exit_code: Some(exit_code),
        stdout: stdout.to_vec(),
        stderr: Vec::new(),
    }
}

#[test]
fn root_discovery_uses_an_exact_argument_vector() {
    let runner = ScriptedRunner::new(vec![output(0, b"/repo\n")]);
    let root = find_root(&runner, Path::new("/repo/subdir")).unwrap();

    assert_eq!(root, PathBuf::from("/repo"));
    assert_eq!(
        runner.calls.into_inner(),
        vec![Call {
            program: OsString::from("git"),
            args: vec![
                OsString::from("-C"),
                OsString::from("/repo/subdir"),
                OsString::from("rev-parse"),
                OsString::from("--show-toplevel"),
            ],
            cwd: None,
        }]
    );
}

#[test]
fn changed_paths_preserve_git_order_and_rename_source() {
    let runner = ScriptedRunner::new(vec![
        output(0, b"same\0line\nname\0"),
        output(0, b"R100\0old\0same\0M\0staged\0"),
        output(0, b"untracked\0same\0"),
    ]);

    let changed = collect_changed_files(&runner, Path::new("/repo")).unwrap();
    assert_eq!(
        changed,
        vec![
            GitChangedPath {
                relative: PathBuf::from("same"),
                head_relative: Some(PathBuf::from("old")),
            },
            GitChangedPath {
                relative: PathBuf::from("line\nname"),
                head_relative: None,
            },
            GitChangedPath {
                relative: PathBuf::from("staged"),
                head_relative: None,
            },
            GitChangedPath {
                relative: PathBuf::from("untracked"),
                head_relative: None,
            },
        ]
    );

    let calls = runner.calls.into_inner();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].program, OsString::from("git"));
    assert_eq!(
        calls[0].args,
        [
            "-C",
            "/repo",
            "diff",
            "--name-only",
            "-z",
            "--diff-filter=ACMRTUXB",
        ]
        .map(OsString::from)
    );
    assert_eq!(
        calls[1].args,
        [
            "-C",
            "/repo",
            "diff",
            "--cached",
            "--name-status",
            "-z",
            "--diff-filter=ACMRTUXB",
            "-M",
        ]
        .map(OsString::from)
    );
    assert_eq!(
        calls[2].args,
        [
            "-C",
            "/repo",
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
        ]
        .map(OsString::from)
    );
}

#[test]
fn baseline_falls_back_to_filtered_index_content() {
    let runner = ScriptedRunner::new(vec![
        output(1, b""),
        output(0, b""),
        output(0, b"filtered-index\n"),
    ]);

    let baseline = read_baseline(
        &runner,
        Path::new("/repo"),
        Path::new("new name.txt"),
        Some(Path::new("old name.txt")),
    )
    .unwrap()
    .unwrap();

    assert_eq!(baseline.source, "index");
    assert_eq!(baseline.object_path, PathBuf::from("new name.txt"));
    assert_eq!(baseline.raw, b"filtered-index\n");
    let calls = runner.calls.into_inner();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].args[4], OsString::from("HEAD:old name.txt"));
    assert_eq!(calls[1].args[4], OsString::from(":new name.txt"));
    assert_eq!(calls[2].args[4], OsString::from("--path=new name.txt"));
    assert_eq!(calls[2].args[5], OsString::from(":new name.txt"));
}

struct MissingRunner;

impl ProcessRunner for MissingRunner {
    fn output(
        &self,
        _program: &OsStr,
        _args: &[OsString],
        _cwd: Option<&Path>,
    ) -> io::Result<ProcessOutput> {
        Err(io::Error::new(io::ErrorKind::NotFound, "missing"))
    }
}

#[test]
fn missing_git_has_a_stable_error_code() {
    let error = find_root(&MissingRunner, Path::new("/repo")).unwrap_err();
    assert_eq!(error.code, "git_not_found");
}
