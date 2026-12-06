---
name: uni-edit-setup
description: Use when the user asks to install, set up, or configure uni-edit on this machine - installing the binary, wiring MCP hosts, proposing workspace policy, or deciding on field telemetry; the agent does the work and asks the human only at decision points
---

# uni-edit setup

You (the agent) perform installation and configuration end to end. The human
answers decision points only. Render every question in the user's language,
keep user-facing summaries under five lines, and link
`docs/telemetry-observability-plan.md` when they ask for depth.

Hard rules:

- **Never enable telemetry without asking.** It is opt-in by design
  (ADR-0067); silence means off.
- Never modify a host config or activate a workspace policy without stating
  exactly what will change and getting a yes.
- The flow is idempotent: re-running detects existing pieces and only
  diffs what is missing.
- You cannot restart the host application itself; when a config change
  needs one, say so in one line and finish.

## Step 0 - detect

Run the probes and summarize in one short block:

```bash
uni-edit --version          # native CLI present?
uni-edit-mcp --version      # typed MCP server present?
uni-edit doctor . --json    # config/adapter state for this repo
```

Plus: does the current repo have `.uni-edit.toml`? Which MCP host is this
conversation running in? Report what exists and what is missing, then
continue with only the missing steps.

## Step 1 - install the binary (one decision)

If the CLI is missing, offer three options in one question:

1. run the official bootstrap (recommended; one command, see the README
   section "Install" for the exact curl/PowerShell line for this platform);
2. download the script first for review, then run it;
3. offline/manual archive from the Releases page.

Then run the chosen path yourself and verify with `uni-edit --version`.

An upgrade uses the same paths and does not need the hosts closed. A host
that is running keeps its old server process until it restarts its uni-edit
server; say so in one line. On Windows the installer prints that warning
itself and exits 0.

## Step 2 - wire the MCP host (one decision)

Ask which hosts to configure (the current one is usually enough). For each
confirmed host, write the server entry yourself, with the **absolute**
binary path:

```json
{
  "mcpServers": {
    "uni-edit": {"command": "C:/abs/path/uni-edit-mcp.exe"}
  }
}
```

State the file you are editing and the exact JSON you add before writing.
Note (A81 lesson): the host may cache the server image or schema; if the
tools do not appear after reconnect, restart the host's uni-edit server
instance once.

Result channel (ADR-0074). The default needs no variable on any host: the
server sends one complete `content` text and reads page to fit. Add `env`
entries only for these cases, in the same edit as the server entry:

| Host situation | Add to `env` |
|---|---|
| The host cuts tool results (Devin shows about 10,000 characters) | `"UNI_EDIT_TYPED_MAX_CONTENT_BYTES": "8000"` |
| A program, not a model, consumes `structuredContent` | `"UNI_EDIT_TYPED_CONTENT": "json"` |
| The entry still has `UNI_EDIT_TYPED_LEGACY_TEXT` from an older setup | remove it; it forces the two-copy `json` mode |

Do not set `UNI_EDIT_TYPED_CONTENT=summary` unless the user confirms the
host forwards `structuredContent` to the model; on other hosts the model
would receive no file text.

## Step 3 - workspace policy (one decision)

In the current repository, generate a proposal and activate only after
review - never auto-activate:

```bash
uni-edit init --scan
uni-edit config check --config .uni-edit.proposed.toml
```

Show a three-line summary of the proposal (managed paths count, encoding
findings, anything flagged for manual review). If the user approves,
rename to `.uni-edit.toml`; otherwise leave the proposal file for later.

## Step 4 - telemetry (ask first, always)

Before touching any config, ask. One question, three options, roughly:

> uni-edit can record content-free usage metrics locally (call timings,
> error codes, token digests - never file text) to guide its design.
> Everything stays on this machine. Enable it?
>
> a) No (default) - nothing is recorded
> b) Yes, default location (%LOCALAPPDATA%/uni-edit/telemetry or
>    ~/.local/state/uni-edit)
> c) Yes, custom directory

If (b) or (c): merge `"env": {"UNI_EDIT_TELEMETRY": "1"}` (or
`"ndjson:<dir>"`) into the host entry from Step 2 in the same edit.
Optionally offer `UNI_EDIT_AGENT_ID` labeling when the user runs several
models behind one host. If (a): write nothing and do not ask again.

## Step 5 - verify and hand off

```bash
uni-edit doctor . --json    # telemetry block shows active/dir/events
```

When the host is connected, also call the `uni_edit_doctor` tool once and
check `result_channel`: `content` should be `text` (or the mode chosen in
Step 2) and `max_content_bytes` the cap that was set. Then read three lines
of any file with `uni_edit_read` and confirm the result shows the line text;
if it shows only a one-line summary, the entry is in `summary` mode.

If telemetry is on, tell the user the one reading command:

```bash
python scripts/telemetry_report.py "<the dir from doctor>"
```

Finish with a two-line summary: what was installed/configured, what was
declined. Do not narrate the steps in between.
