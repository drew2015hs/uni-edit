# uni-edit

> Byte-preserving file editing for AI coding agents. Change one line of a GBK, UTF-16, BOM or CRLF file, and every other byte stays the same.

[![CI](https://github.com/drew2015hs/uni-edit/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/drew2015hs/uni-edit/actions/workflows/ci.yml) [![Release](https://img.shields.io/github/v/release/drew2015hs/uni-edit)](https://github.com/drew2015hs/uni-edit/releases/latest) [![License: MIT](https://img.shields.io/badge/License-MIT-green)](LICENSE) ![Platforms](https://img.shields.io/badge/prebuilt-Linux%20%7C%20macOS%20%7C%20Windows-blue)

**English** | [简体中文](README.zh-CN.md)

![One-line edit of a GBK source file, with and without uni-edit](docs/assets/demo.svg)

AI coding agents edit a file by reading it as text and writing the whole file back. When
the file is not plain UTF-8 with LF line endings, that write can re-encode it: GBK comments
turn into U+FFFD, a BOM disappears, CRLF becomes LF. The diff fills with lines nobody meant
to change, and text replaced by U+FFFD cannot be recovered from the file.

uni-edit is a Rust CLI and an MCP server that agents use for those edits instead:

- The agent reads and writes ordinary UTF-8 text.
- The file keeps its encoding, BOM and line endings.
- Every write names the revision it was based on, is checked in memory before it touches
  the file, and is verified after.

## Install

macOS and Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/drew2015hs/uni-edit/main/packaging/bootstrap.sh | sh
```

Windows (PowerShell):

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/drew2015hs/uni-edit/main/packaging/bootstrap.ps1 | iex"
```

The script downloads the release archive for your platform, verifies its SHA-256, and
installs two binaries: `uni-edit` (the CLI) and `uni-edit-mcp` (the MCP server). Neither
needs Python or a Rust toolchain. Archives are prebuilt for Linux x64 and arm64 (static,
no glibc requirement), macOS Apple Silicon and Intel, and Windows x64.

To read the script before running it, to install from a mirror, or to roll back, see
[Installation details](#installation-details).

## Try it

```bash
# A GBK file with CRLF line endings: the comment "// 中文注释" and one line of code
printf '// \xd6\xd0\xce\xc4\xd7\xa2\xca\xcd\r\nint value = 1;\r\n' > legacy.c

uni-edit inspect legacy.c
#   encoding: gbk (gbk)
#   newline: crlf

uni-edit read legacy.c --find 'int value = 1;' --agent
#   {"revision":"2c3add00...","risks":["encoding:gbk","newline:crlf","unmanaged"],
#    "lines":[{"number":1,"text":"// 中文注释\r\n"},{"number":2,"text":"int value = 1;\r\n"}], ...}

uni-edit replace legacy.c --old 'int value = 1;' --new 'int value = 2;' \
  --expect-hash REVISION_FROM_READ --agent
#   {"ok":true,"changed":true,"revision":"ad47a15a...","matches":1, ...}
```

The file is still GBK with CRLF line endings, and one line changed. A write that names an
old revision fails with `hash_mismatch` and leaves the file alone.

## Use it from your agent

### MCP server

`uni-edit-mcp` is a stdio MCP server. Add it to any MCP host:

```json
{
  "mcpServers": {
    "uni-edit": { "command": "uni-edit-mcp" }
  }
}
```

In Claude Code the same entry is one command:

```bash
claude mcp add --scope user uni-edit -- uni-edit-mcp
```

- If the host does not inherit your `PATH`, give the absolute path:
  `~/.local/bin/uni-edit-mcp`, or `%LOCALAPPDATA%\Programs\uni-edit\bin\uni-edit-mcp.exe`
  on Windows.
- The server provides 12 tools: `uni_edit_read`, `uni_edit_replace`, `uni_edit_patch`,
  `uni_edit_apply`, `uni_edit_batch`, `uni_edit_create`, `uni_edit_preview`,
  `uni_edit_resolve_patch`, `uni_edit_diff`, `uni_edit_verify`, `uni_edit_explain` and
  `uni_edit_doctor`. Its `initialize` instructions carry the workflow, so an agent can use
  the tools without loading a skill.
- File paths passed to the tools must be absolute. The server never resolves a path
  against its own working directory.
- `uni_edit_batch` runs a read and one or more writes in a single call. Every step is
  checked in memory first, so a failing step writes nothing.
- Hosts that cut long tool results, or programs that read `structuredContent`, can tune
  the result format with two environment variables. See
  [the integration guide](docs/claude-code-integration.md) (in Chinese).

### Claude Code plugin

The plugin adds hooks and a skill. With a reviewed `.uni-edit.toml` in the repository, the
hooks stop the built-in `Edit` and `Write` tools from touching managed files and verify
changed files after each write. Install the binaries first, then:

```bash
claude plugin marketplace add drew2015hs/uni-edit
claude plugin install uni-edit@uni-edit-dev --scope project
uni-edit doctor --adapter claude --agent
```

The same plugin, matched to the installed binary version, is also in the install prefix:
`~/.local/share/uni-edit`, or `%LOCALAPPDATA%\Programs\uni-edit\share\uni-edit` on
Windows. Details are in [.claude/INSTALL.md](.claude/INSTALL.md).

### Other hosts

| Host | What it gets | Setup |
|---|---|---|
| Cursor | Guidance injected at session start | `.cursor-plugin/plugin.json` and `hooks/hooks-cursor.json` in the install prefix |
| OpenCode | A plugin that injects guidance and registers the skill | [.opencode/INSTALL.md](.opencode/INSTALL.md) |
| Codex | The `using-uni-edit` skill and `AGENTS.md` policy | [.codex/INSTALL.md](.codex/INSTALL.md) |
| Gemini CLI | `GEMINI.md`, which imports the shared guidance | `GEMINI.md` in the install prefix |

Only the Claude Code plugin enforces anything. The other adapters are guidance, and
`uni-edit doctor --adapter NAME` reports which of the two a host actually has.

### Let the agent set it up

The repository ships two [Agent Skills](skills/): `using-uni-edit` teaches the edit
workflow, and `uni-edit-setup` lets an agent install the binaries, write the MCP entry and
propose a policy for the current repository. It asks before each change and never turns
on telemetry without a yes. Tell your agent:

```text
Install and configure uni-edit on this machine, following the uni-edit-setup skill in https://github.com/drew2015hs/uni-edit
```

## Protect a repository

uni-edit works on any file without configuration. A `.uni-edit.toml` adds a policy: which
paths are managed, and which encoding and line endings each must keep.

```bash
cd your-repo
uni-edit init --scan                                    # writes .uni-edit.proposed.toml and changes nothing else
uni-edit config check --config .uni-edit.proposed.toml  # validate the proposal
mv .uni-edit.proposed.toml .uni-edit.toml               # activate it after review
```

The scan writes one exact rule for each file it found at risk and leaves everything else
unmanaged. Rules are matched in order, first match wins:

```toml
[defaults]
encoding = "utf-8"
newline = "preserve"
managed = false

[[rules]]
glob = "legacy/**/*.cpp"
encoding = "gbk"
newline = "require-crlf"
managed = true
```

- `preserve` adjusts only inserted or replaced text to the file's dominant line ending and
  leaves untouched lines as they are.
- `require-lf`, `require-crlf` and `require-cr` refuse an edit unless the whole file
  already complies.
- `migrate-lf`, `migrate-crlf` and `migrate-cr` normalize the whole file on the next write.

For a managed path the `expect_hash` requirement cannot be switched off, and a path inside
the configuration cannot escape the project root, symlinks included.

`uni-edit verify --changed` checks every file Git reports as changed. Without any
configuration it still reports a file that no longer decodes, changed encoding, or gained
U+FFFD against its Git baseline, as in the figure above.

## How a write works

1. **Read.** `read` returns the text as UTF-8 and the file's `revision`, the SHA-256 of
   its bytes. `--lines` and `--find` return a small window, sized for an agent's context.
2. **Write.** `replace`, `patch`, `apply` and `create` build the complete candidate file
   in memory, in the file's own encoding, BOM and line endings. The candidate must decode
   back to the intended text and pass the policy before the target is touched.
3. **Publish.** The file is replaced atomically, read back and verified. A result with
   `ok: true` has passed both checks.

When something is uncertain, the write fails with an error code and a `next_action`:

- an old revision gives `hash_mismatch`;
- an anchor that occurs more than once gives `ambiguous_match` with the candidate
  positions, never the first match;
- a file that decodes as both UTF-8 and GBK is refused until a rule names its encoding;
- `create` on an existing path gives `path_exists`.

The limits of this model are stated, not hidden:

- Concurrent modification is detected by a user-space compare-then-replace. It narrows the
  race window and cannot remove it.
- Hard-linked files and files with platform flags are refused, because replacing them
  would change what they are.
- A batch `apply` over several files checks all of them first and then commits file by
  file. It is not a transaction across files; a failure in the middle lists the paths that
  need recovery ([ADR-0032](docs/adr/0032-all-preflight-batch-apply.md)).
- The shell hook recognizes `sed -i`, redirections and similar commands by heuristics. It
  is a guardrail, not a sandbox.

## Commands

| Command | Purpose | Notes |
|---|---|---|
| `read` | UTF-8 view of a file | `--lines`, `--find`, `--continue`; `--agent` has an exact output budget and a continuation token |
| `inspect` | Byte profile | SHA-256, encoding candidates and confidence, BOM, line-ending counts |
| `create` | Create a new file | Fails with `path_exists` if anything is already there |
| `replace` | Replace one text fragment | Fails on repeated matches unless `--occurrence N` is given |
| `patch` | Apply a strict unified diff | No fuzz, no offset search; the file argument is the only target |
| `apply`, `preview` | Structured edits, and a dry run | One file with several edits, or several files checked together |
| `diff` | Decoded diff against the Git baseline | Encoding, BOM and line-ending changes are reported as profile changes |
| `verify` | Byte-health check | `verify FILE` checks one file against its rule; `verify --changed` checks Git's changed files |
| `init --scan` | Propose a policy | Exact rules for the files found at risk |
| `config check` | Validate a configuration | Strict schema, unreachable rules reported |
| `explain`, `policy` | Why a path is treated as it is | Root, rule, profile, risks, suggested action |
| `doctor` | Environment check | Reports each adapter as `hard_guardrail`, `guidance_only` or `unavailable` |

Every command prints readable text by default, detailed JSON with `--json`, and one line
of compact JSON with `--agent`. Errors carry an `error` code and a `next_action`.

`read --agent` limits its output to 64 KiB and about 8192 tokens and cuts on a line
boundary. A cut response carries a `continuation` token; `uni-edit read --continue TOKEN
--agent` resumes without rebuilding any state, and fails if the file or the policy changed
in between.

## How it is tested

- The CLI's JSON output is its interface ([docs/cli-json-contract.md](docs/cli-json-contract.md)).
  81 recorded cases in `corpus/` freeze it. The Rust binary must pass them on every
  platform, and an independent Python reference implementation is checked against the 55
  cases that both implement.
- CI builds and tests five targets on matching hosts: Linux x64 and arm64, macOS arm64 and
  Intel, Windows x64. Each job runs the Rust tests, the recorded cases, an install of the
  packaged archive in an environment without Python, and the install command from this
  README without a terminal.
- A release is published only from artifacts that passed those jobs.

The Rust CLI starts in a few milliseconds. Medians on macOS:

| Scenario | Rust CLI | Python reference | Plain tool, for scale |
|---|---:|---:|---:|
| `inspect`, small GBK file | 5.5 ms | 88.8 ms | `cat` 2.4 ms |
| `read --lines`, 230 KB | 3.6 ms | 109.3 ms | `sed -n` 3.0 ms |
| `read --find`, 230 KB | 4.3 ms | 98.9 ms | `grep -n` 4.8 ms |
| `read --agent` with paging, 5 MB | 45.8 ms | 1311.9 ms | `cat` 6.2 ms |
| `read --find` near the end, 5 MB | 28.9 ms | 1442.9 ms | `grep -n` 51.1 ms |

## Installation details

| Platform | Target | Archive |
|---|---|---|
| Linux x64 | `x86_64-unknown-linux-musl` | `.tar.gz` |
| Linux arm64 | `aarch64-unknown-linux-musl` | `.tar.gz` |
| macOS Apple Silicon | `aarch64-apple-darwin` | `.tar.gz` |
| macOS Intel | `x86_64-apple-darwin` | `.tar.gz` |
| Windows x64 | `x86_64-pc-windows-msvc` | `.zip` |

The Linux binaries are statically linked and run on glibc and musl distributions alike.

**Options of the install script.** `bootstrap.sh` accepts `--version vX.Y.Z`,
`--prefix DIR`, `--yes` (add the `bin` directory to `PATH` without asking) and
`--no-modify-path`. `bootstrap.ps1` accepts `-Version`, `-Prefix`, `-Yes` and
`-NoModifyPath` when run from a file. Both read `UNI_EDIT_VERSION` and `UNI_EDIT_PREFIX`.
Without a terminal, neither script changes `PATH`; it prints the line to add.

**Mirror.** Set `UNI_EDIT_BASE_URL` to a directory that holds the archives and their
`.sha256` files, together with an explicit version. The scripts then never contact GitHub.

**Manual install.** Download the archive for your target, its `.sha256` file and
`SHA256SUMS` from the [release page](https://github.com/drew2015hs/uni-edit/releases/latest),
check the hash, and run the installer inside the archive:

```bash
tar -xzf uni-edit-<version>-<target>.tar.gz
cd uni-edit-<version>-<target>
./install.sh                         # default prefix: $HOME/.local
```

```powershell
Expand-Archive uni-edit-<version>-x86_64-pc-windows-msvc.zip
cd uni-edit-<version>-x86_64-pc-windows-msvc
.\install.ps1                        # default prefix: %LOCALAPPDATA%\Programs\uni-edit
```

The installer works offline, never edits a shell profile, and keeps earlier versions:

```bash
./install.sh --list
./install.sh --rollback <version>-<target>
```

An upgrade does not need the MCP host closed. A running `uni-edit-mcp` keeps serving the
old version until the host restarts it.

## Not implemented yet

- Encodings beyond ASCII, UTF-8 (with or without BOM), UTF-16 LE/BE and GBK. GB18030,
  Big5, Shift-JIS and legacy Western code pages are not supported.
- Syntax-aware edits.
- Durable recovery of a batch write across processes.
- Mounting the MCP server from the plugin manifests; each host is configured as above.
- Signed or notarized release binaries.

## Development

```bash
cargo build --manifest-path crates/Cargo.toml --locked
cargo test --manifest-path crates/Cargo.toml --locked
python -m pip install -e "./reference/python[quality,release]"
python -m unittest discover -v
python scripts/docs_checks.py
```

[CONTRIBUTING.md](CONTRIBUTING.md) has the full list of checks and the editing rule this
repository applies to itself. The design is in [docs/architecture.md](docs/architecture.md),
every decision is recorded under [docs/adr/](docs/adr/), and [docs/README.md](docs/README.md)
maps the rest.

## License

[MIT](LICENSE). The release archives also carry
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt), the notices of the libraries linked
into the binaries.
