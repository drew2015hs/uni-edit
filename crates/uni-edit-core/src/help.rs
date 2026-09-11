pub fn requested(args: &[String]) -> bool {
    args.iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
}

pub fn print(content: &str) {
    print!("{content}");
}

pub const ROOT: &str = r#"usage: uni-edit [-h] [--version]
                {policy,inspect,read,create,replace,patch,apply,preview,init,config,explain,doctor,diff,verify} ...

positional arguments:
  {policy,inspect,read,create,replace,patch,apply,preview,init,config,explain,doctor,diff,verify}
    policy              Resolve managed status from path and config without
                        reading file bytes
    inspect             Inspect file encoding and newline profile
    read                Read a file as UTF-8 text
    create              Create and verify a text file without overwriting an
                        existing path
    replace             Replace one text fragment safely
    patch               Apply a strict revision-bound single-file unified diff
    apply               Apply a JSON edit spec
    preview             Validate and preview a JSON edit spec without writing
    init                Scan a repository and write a narrow configuration
                        proposal
    config              Validate configuration
    explain             Explain effective policy and byte-profile risks for a
                        file
    doctor              Check CLI, config, Git, adapter, and policy health
    diff                Show a decoded UTF-8 semantic diff against the Git
                        baseline
    verify              Verify file profile against configured expectations

options:
  -h, --help            show this help message and exit
  --version             show program's version number and exit
"#;

pub const READ: &str = r#"usage: uni-edit read [-h] [--config CONFIG] [--lines LINES | --find LITERAL |
                     --continue TOKEN] [--context N] [--occurrence N]
                     [--max-bytes MAX_BYTES] [--max-tokens MAX_TOKENS]
                     [--json | --agent]
                     [file]

positional arguments:
  file

options:
  -h, --help            show this help message and exit
  --config CONFIG
  --lines LINES         1-based line range, e.g. 10-20 or 10
  --find LITERAL        Find exact case-sensitive literal text and return its
                        complete line context; use --find=-literal when the
                        value starts with '-'
  --continue TOKEN      Continue a prior truncated linear read without
                        repeating its state
  --context N           Complete lines before and after a --find match
                        (default: 4; max: 50)
  --occurrence N        Select the 1-based non-overlapping --find match when
                        the literal repeats
  --max-bytes MAX_BYTES
                        Maximum read bytes (agent: final compact stdout; JSON:
                        decoded content; agent default: 65536; structured
                        output only)
  --max-tokens MAX_TOKENS
                        Maximum deterministic estimated read tokens (agent:
                        final compact stdout; JSON: decoded content; agent
                        default: 8192; structured output only)
  --json                Emit detailed JSON
  --agent               Emit compact one-line JSON for agent workflows
"#;

pub const INSPECT: &str = r#"usage: uni-edit inspect [-h] [--config CONFIG] [--field FIELD] [--json |
                        --agent]
                        file

positional arguments:
  file

options:
  -h, --help       show this help message and exit
  --config CONFIG
  --field FIELD    Emit a single profile field (e.g. sha256)
  --json           Emit detailed JSON
  --agent          Emit compact one-line JSON for agent workflows
"#;

pub const POLICY: &str = r#"usage: uni-edit policy [-h] [--config CONFIG] [--json | --agent] file

positional arguments:
  file

options:
  -h, --help       show this help message and exit
  --config CONFIG
  --json           Emit detailed JSON
  --agent          Emit compact one-line JSON for agent workflows
"#;

pub const CONFIG: &str = r#"usage: uni-edit config [-h] {check} ...

positional arguments:
  {check}
    check     Validate config schema and first-match rule reachability

options:
  -h, --help  show this help message and exit
"#;

pub const CONFIG_CHECK: &str = r#"usage: uni-edit config check [-h] [--config CONFIG] [--json | --agent] [path]

positional arguments:
  path

options:
  -h, --help       show this help message and exit
  --config CONFIG
  --json           Emit detailed JSON
  --agent          Emit compact one-line JSON for agent workflows
"#;

pub const EXPLAIN: &str = r#"usage: uni-edit explain [-h] [--config CONFIG] [--json | --agent] file

positional arguments:
  file

options:
  -h, --help       show this help message and exit
  --config CONFIG
  --json           Emit detailed JSON
  --agent          Emit compact one-line JSON for agent workflows
"#;

pub const DOCTOR: &str = r#"usage: uni-edit doctor [-h] [--config CONFIG]
                       [--adapter {auto,standalone,claude,cursor,opencode,gemini,codex}]
                       [--json | --agent]
                       [path]

positional arguments:
  path

options:
  -h, --help            show this help message and exit
  --config CONFIG
  --adapter {auto,standalone,claude,cursor,opencode,gemini,codex}
  --json                Emit detailed JSON
  --agent               Emit compact one-line JSON for agent workflows
"#;

pub const DIFF: &str = r#"usage: uni-edit diff [-h] [--config CONFIG] [--max-diff-lines MAX_DIFF_LINES]
                     [--json | --agent]
                     file

positional arguments:
  file

options:
  -h, --help            show this help message and exit
  --config CONFIG
  --max-diff-lines MAX_DIFF_LINES
                        Maximum unified-diff lines to emit (default: 120)
  --json                Emit detailed JSON
  --agent               Emit compact one-line JSON for agent workflows
"#;

pub const VERIFY: &str = r#"usage: uni-edit verify [-h] [--changed] [--all-files] [--config CONFIG]
                       [--json | --agent]
                       [file]

positional arguments:
  file

options:
  -h, --help       show this help message and exit
  --changed        Verify changed Git files
  --all-files      With --changed, include unmanaged files (default: managed
                   files only)
  --config CONFIG
  --json           Emit detailed JSON
  --agent          Emit compact one-line JSON for agent workflows
"#;

pub const APPLY: &str = r#"usage: uni-edit apply [-h] [--no-require-hash] [--dry-run]
                      [--max-diff-lines MAX_DIFF_LINES] [--config CONFIG]
                      [--json | --agent]
                      spec

positional arguments:
  spec

options:
  -h, --help            show this help message and exit
  --no-require-hash     Allow hashless specs only for unmanaged paths
                        (default: required)
  --dry-run             Validate and preview the candidate without writing
  --max-diff-lines MAX_DIFF_LINES
                        Maximum preview diff lines to emit (default: 120)
  --config CONFIG
  --json                Emit detailed JSON
  --agent               Emit compact one-line JSON for agent workflows
"#;

pub const PREVIEW: &str = r#"usage: uni-edit preview [-h] [--no-require-hash]
                        [--max-diff-lines MAX_DIFF_LINES] [--config CONFIG]
                        [--json | --agent]
                        spec

positional arguments:
  spec

options:
  -h, --help            show this help message and exit
  --no-require-hash     Allow hashless specs only for unmanaged paths
                        (default: required)
  --max-diff-lines MAX_DIFF_LINES
                        Maximum preview diff lines to emit (default: 120)
  --config CONFIG
  --json                Emit detailed JSON
  --agent               Emit compact one-line JSON for agent workflows
"#;

pub const CREATE: &str = r#"usage: uni-edit create [-h] (--content CONTENT | --content-file CONTENT_FILE)
                       [--encoding ENCODING] [--newline {lf,crlf,cr}]
                       [--config CONFIG] [--json | --agent]
                       file

positional arguments:
  file

options:
  -h, --help            show this help message and exit
  --content CONTENT
  --content-file CONTENT_FILE
                        Read UTF-8 content from FILE, or use - for stdin
  --encoding ENCODING   Candidate encoding when policy is auto (default:
                        utf-8); ambiguous output still requires an explicit
                        config rule
  --newline {lf,crlf,cr}
                        Normalize creation content when policy preserves input
                        newlines
  --config CONFIG
  --json                Emit detailed JSON
  --agent               Emit compact one-line JSON for agent workflows
"#;

pub const INIT: &str = r#"usage: uni-edit init [-h] [--scan] [--output OUTPUT] [--max-files MAX_FILES]
                     [--max-bytes MAX_BYTES] [--json | --agent]
                     [path]

positional arguments:
  path

options:
  -h, --help            show this help message and exit
  --scan
  --output OUTPUT
  --max-files MAX_FILES
  --max-bytes MAX_BYTES
  --json                Emit detailed JSON
  --agent               Emit compact one-line JSON for agent workflows
"#;

pub const PATCH: &str = r#"usage: uni-edit patch [-h] [--expect-hash EXPECT_HASH] [--dry-run]
                      [--max-diff-lines MAX_DIFF_LINES] [--config CONFIG]
                      [--json | --agent]
                      file patch_source

Apply one exact unified diff to FILE. FILE is authoritative; headers are
optional diagnostics, and no offset, fuzz, or whitespace matching is
performed.

positional arguments:
  file
  patch_source          Read a UTF-8 unified diff from FILE, or use - for
                        stdin

options:
  -h, --help            show this help message and exit
  --expect-hash EXPECT_HASH
                        Required revision returned by the read that
                        established this patch
  --dry-run             Validate and preview the patched candidate without
                        writing
  --max-diff-lines MAX_DIFF_LINES
                        Maximum preview diff lines to emit (default: 120)
  --config CONFIG
  --json                Emit detailed JSON
  --agent               Emit compact one-line JSON for agent workflows
"#;

pub const REPLACE: &str = r#"usage: uni-edit replace [-h] [--old OLD] [--old-file OLD_FILE] [--new NEW]
                        [--new-file NEW_FILE] [--occurrence OCCURRENCE]
                        [--expect-hash EXPECT_HASH] [--no-require-hash]
                        [--config CONFIG] [--json | --agent]
                        file

positional arguments:
  file

options:
  -h, --help            show this help message and exit
  --old OLD
  --old-file OLD_FILE
  --new NEW
  --new-file NEW_FILE
  --occurrence OCCURRENCE
  --expect-hash EXPECT_HASH
  --no-require-hash     Allow hashless writes only for unmanaged paths
                        (default: required)
  --config CONFIG
  --json                Emit detailed JSON
  --agent               Emit compact one-line JSON for agent workflows
"#;
