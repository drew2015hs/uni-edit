// Git discovery, changed paths, and filtered baselines (ADR-0041).

use crate::config;
use crate::process::{ProcessOutput, ProcessRunner};
use crate::{UeResult, UniEditError};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitChangedPath {
    pub relative: PathBuf,
    pub head_relative: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitBaseline {
    pub source: &'static str,
    pub object_path: PathBuf,
    pub raw: Vec<u8>,
}

pub fn find_root(runner: &dyn ProcessRunner, start_path: &Path) -> UeResult<PathBuf> {
    let mut start = config::resolve_lexical(start_path);
    if start.is_file() {
        start = start
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| start.clone());
    }
    let args = vec![
        OsString::from("-C"),
        start.as_os_str().to_os_string(),
        OsString::from("rev-parse"),
        OsString::from("--show-toplevel"),
    ];
    let output = run_git(runner, &args)?;
    if output.exit_code != Some(0) {
        let detail = stderr_detail(&output, &start.to_string_lossy());
        return Err(UniEditError::new(
            "not_git_repository",
            format!("not inside a git repository: {detail}"),
        ));
    }
    let mut root = output.stdout.as_slice();
    while root.ends_with(b"\n") || root.ends_with(b"\r") {
        root = &root[..root.len() - 1];
    }
    if root.is_empty() {
        return Err(UniEditError::new(
            "git_failed",
            "git rev-parse returned an empty repository root",
        ));
    }
    Ok(config::resolve_lexical(&path_from_git_bytes(root)?))
}

pub fn collect_changed_files(
    runner: &dyn ProcessRunner,
    root: &Path,
) -> UeResult<Vec<GitChangedPath>> {
    let mut ordered: Vec<GitChangedPath> = Vec::new();

    let worktree = checked_git(
        runner,
        &git_args(
            root,
            ["diff", "--name-only", "-z", "--diff-filter=ACMRTUXB"],
        ),
    )?;
    for relative in parse_nul_paths(&worktree.stdout)? {
        add_changed(&mut ordered, relative, None);
    }

    let staged = checked_git(
        runner,
        &git_args(
            root,
            [
                "diff",
                "--cached",
                "--name-status",
                "-z",
                "--diff-filter=ACMRTUXB",
                "-M",
            ],
        ),
    )?;
    for changed in parse_name_status(&staged.stdout)? {
        add_changed(&mut ordered, changed.relative, changed.head_relative);
    }

    let untracked = checked_git(
        runner,
        &git_args(root, ["ls-files", "-z", "--others", "--exclude-standard"]),
    )?;
    for relative in parse_nul_paths(&untracked.stdout)? {
        add_changed(&mut ordered, relative, None);
    }
    Ok(ordered)
}

pub fn read_baseline(
    runner: &dyn ProcessRunner,
    root: &Path,
    relative: &Path,
    head_relative: Option<&Path>,
) -> UeResult<Option<GitBaseline>> {
    let head_path = head_relative.unwrap_or(relative);
    for (source, object_path, prefix) in [("HEAD", head_path, "HEAD:"), ("index", relative, ":")] {
        let object_name = prefixed_os(prefix, object_path.as_os_str());
        let exists = run_git(
            runner,
            &[
                OsString::from("-C"),
                root.as_os_str().to_os_string(),
                OsString::from("cat-file"),
                OsString::from("-e"),
                object_name.clone(),
            ],
        )?;
        if exists.exit_code != Some(0) {
            continue;
        }

        let path_arg = prefixed_os("--path=", relative.as_os_str());
        let output = checked_git(
            runner,
            &[
                OsString::from("-C"),
                root.as_os_str().to_os_string(),
                OsString::from("cat-file"),
                OsString::from("--filters"),
                path_arg,
                object_name,
            ],
        )?;
        return Ok(Some(GitBaseline {
            source,
            object_path: object_path.to_path_buf(),
            raw: output.stdout,
        }));
    }
    Ok(None)
}

pub fn tree_path(relative: &Path) -> PathBuf {
    let mut name = OsString::new();
    for component in relative.components() {
        if !name.is_empty() {
            name.push("/");
        }
        name.push(component.as_os_str());
    }
    PathBuf::from(name)
}

pub fn path_display(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        escape_path_bytes(path.as_os_str().as_bytes())
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().to_string()
    }
}

#[cfg(unix)]
fn escape_path_bytes(raw: &[u8]) -> String {
    let mut output = String::new();
    let mut remaining = raw;
    while !remaining.is_empty() {
        match std::str::from_utf8(remaining) {
            Ok(text) => {
                output.push_str(text);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                output.push_str(std::str::from_utf8(&remaining[..valid]).unwrap());
                let invalid_len = error.error_len().unwrap_or(remaining.len() - valid);
                for byte in &remaining[valid..valid + invalid_len] {
                    output.push_str(&format!("\\x{byte:02x}"));
                }
                remaining = &remaining[valid + invalid_len..];
            }
        }
    }
    output
}

fn add_changed(
    ordered: &mut Vec<GitChangedPath>,
    relative: PathBuf,
    head_relative: Option<PathBuf>,
) {
    if relative.as_os_str().is_empty() {
        return;
    }
    if let Some(existing) = ordered.iter_mut().find(|item| item.relative == relative) {
        if head_relative.is_some() {
            existing.head_relative = head_relative;
        }
        return;
    }
    ordered.push(GitChangedPath {
        relative,
        head_relative,
    });
}

fn git_args<const N: usize>(root: &Path, rest: [&str; N]) -> Vec<OsString> {
    let mut args = vec![OsString::from("-C"), root.as_os_str().to_os_string()];
    args.extend(rest.into_iter().map(OsString::from));
    args
}

fn run_git(runner: &dyn ProcessRunner, args: &[OsString]) -> UeResult<ProcessOutput> {
    runner
        .output(OsStr::new("git"), args, None)
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => {
                UniEditError::new("git_not_found", "git executable not found")
            }
            _ => UniEditError::new("git_failed", format!("cannot run git: {error}")),
        })
}

fn checked_git(runner: &dyn ProcessRunner, args: &[OsString]) -> UeResult<ProcessOutput> {
    let output = run_git(runner, args)?;
    if output.exit_code == Some(0) {
        return Ok(output);
    }
    Err(UniEditError::new(
        "git_failed",
        stderr_detail(&output, "git command failed"),
    ))
}

fn stderr_detail(output: &ProcessOutput, fallback: &str) -> String {
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if detail.is_empty() {
        fallback.to_string()
    } else {
        detail
    }
}

fn parse_nul_paths(raw: &[u8]) -> UeResult<Vec<PathBuf>> {
    raw.split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .map(path_from_git_bytes)
        .collect()
}

fn parse_name_status(raw: &[u8]) -> UeResult<Vec<GitChangedPath>> {
    let fields: Vec<&[u8]> = raw
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect();
    let mut changed = Vec::new();
    let mut index = 0;
    while index < fields.len() {
        let status_field = fields[index];
        index += 1;
        let (status, first_path) =
            if let Some(tab) = status_field.iter().position(|byte| *byte == b'\t') {
                (&status_field[..tab], &status_field[tab + 1..])
            } else {
                if index >= fields.len() {
                    return Err(UniEditError::new(
                        "git_failed",
                        "malformed NUL-delimited Git status",
                    ));
                }
                let path = fields[index];
                index += 1;
                (status_field, path)
            };
        let status_kind = status
            .first()
            .copied()
            .ok_or_else(|| UniEditError::new("git_failed", "malformed empty Git status"))?;
        if matches!(status_kind, b'R' | b'C') {
            if index >= fields.len() {
                return Err(UniEditError::new(
                    "git_failed",
                    "malformed Git rename/copy status",
                ));
            }
            let current_path = fields[index];
            index += 1;
            changed.push(GitChangedPath {
                relative: path_from_git_bytes(current_path)?,
                head_relative: Some(path_from_git_bytes(first_path)?),
            });
        } else {
            changed.push(GitChangedPath {
                relative: path_from_git_bytes(first_path)?,
                head_relative: None,
            });
        }
    }
    Ok(changed)
}

fn prefixed_os(prefix: &str, path: &OsStr) -> OsString {
    let mut value = OsString::from(prefix);
    value.push(path);
    value
}

#[cfg(unix)]
fn path_from_git_bytes(raw: &[u8]) -> UeResult<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Ok(PathBuf::from(OsString::from_vec(raw.to_vec())))
}

#[cfg(not(unix))]
fn path_from_git_bytes(raw: &[u8]) -> UeResult<PathBuf> {
    String::from_utf8(raw.to_vec())
        .map(PathBuf::from)
        .map_err(|_| {
            UniEditError::new(
                "git_path_encoding",
                "Git returned a path that is not valid UTF-8 on this platform",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nul_paths_without_line_or_tab_splitting() {
        let paths = parse_nul_paths("plain.txt\0目录/line\nname.txt\0".as_bytes()).unwrap();
        assert_eq!(paths[0], PathBuf::from("plain.txt"));
        assert_eq!(paths[1], PathBuf::from("目录/line\nname.txt"));
    }

    #[test]
    fn parses_status_and_rename_pairs() {
        let parsed = parse_name_status(
            b"M\0modified.txt\0R100\0old name.txt\0new name.txt\0C75\0source\0copy\0",
        )
        .unwrap();
        assert_eq!(
            parsed,
            vec![
                GitChangedPath {
                    relative: PathBuf::from("modified.txt"),
                    head_relative: None,
                },
                GitChangedPath {
                    relative: PathBuf::from("new name.txt"),
                    head_relative: Some(PathBuf::from("old name.txt")),
                },
                GitChangedPath {
                    relative: PathBuf::from("copy"),
                    head_relative: Some(PathBuf::from("source")),
                },
            ]
        );
    }

    #[test]
    fn tree_paths_use_forward_slashes_on_every_platform() {
        let native = Path::new("src").join("nested").join("module.txt");
        assert_eq!(
            tree_path(&native).as_os_str(),
            OsStr::new("src/nested/module.txt")
        );
        assert_eq!(
            tree_path(Path::new("plain.txt")),
            PathBuf::from("plain.txt")
        );
    }

    #[test]
    fn rejects_malformed_status_protocol() {
        let error = parse_name_status(b"R100\0old-only\0").unwrap_err();
        assert_eq!(error.code, "git_failed");
    }

    #[test]
    fn deduplicates_in_first_seen_order_and_updates_rename_source() {
        let mut paths = Vec::new();
        add_changed(&mut paths, PathBuf::from("one"), None);
        add_changed(&mut paths, PathBuf::from("two"), None);
        add_changed(
            &mut paths,
            PathBuf::from("one"),
            Some(PathBuf::from("old-one")),
        );
        assert_eq!(
            paths,
            vec![
                GitChangedPath {
                    relative: PathBuf::from("one"),
                    head_relative: Some(PathBuf::from("old-one")),
                },
                GitChangedPath {
                    relative: PathBuf::from("two"),
                    head_relative: None,
                },
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_unix_path_bytes() {
        use std::os::unix::ffi::OsStrExt;

        let paths = parse_nul_paths(b"bad-\xff-name\0").unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].as_os_str().as_bytes(), b"bad-\xff-name");
        assert_eq!(path_display(&paths[0]), "bad-\\xff-name");
    }
}
