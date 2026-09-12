# ADR-0056: Expose the typed surface as an MCP JSON-RPC stdio server

## Status

Accepted (2026-09-11; amended by ADR-0058 on 2026-09-12)

## Context

E0 (ADR-0054) froze the typed operation families, proof taxonomy, limits,
and budgets, and E0-R (ADR-0055) made the product/reference ownership
machine-enforced, so the E1 hard gate has passed. The ergonomics roadmap
names MCP as the leading candidate for the typed transport but requires an
ADR to confirm lifecycle, packaging, and host integration before
implementation. The remaining friction is protocol noise: shell quoting,
heredocs, and manual revision handling between structured reads and writes.

## Decision

Land the typed surface as a native MCP server in the reserved product crate
`crates/uni-edit-typed`, exposing binary `uni-edit-mcp`.

### Transport and lifecycle

- Framing is newline-delimited JSON-RPC 2.0 on stdin/stdout, one message per
  line, UTF-8, no embedded newlines; MCP stdio hosts launch the binary as a
  child process per session.
- The server is stateless between calls: no daemon, no network listener, no
  shared mutable server state. Each tools/call re-reads policy, snapshot,
  and revision through the core exactly as the CLI does.
- Implemented methods: `initialize`, `notifications/initialized`, `ping`,
  `tools/list`, `tools/call`; unknown methods return JSON-RPC -32601.

### Same library boundary, no forked semantics

Each tool constructs the same argv the CLI parses and calls the CLI crate's
presentation layer, refactored so every command exposes a non-printing
`*_output` function returning a `CommandOutput` (agent projection, detailed
JSON, plain rendering, exit code). The typed result is the agent projection
wrapped in MCP `content` plus `structuredContent`. Error codes, exit codes,
and stdout bytes therefore match the CLI by construction, which the
conformance tests assert per tool. Core `read` gains a non-printing
`read_output` seam with identical rendering delegated to `run_read`.

### Tool surface

The minimum useful E1 surface, matching the E0 contract operation families:
`uni_edit_read` (lines/find/continuation), `uni_edit_create`,
`uni_edit_replace`, `uni_edit_patch`, `uni_edit_apply`, `uni_edit_preview`,
`uni_edit_verify`, `uni_edit_explain`, `uni_edit_doctor`, and
`uni_edit_diff`. Binary content for patch/spec/new-file arguments travels as
in-band JSON strings (JSON-RPC strings are binary-safe UTF-8), so no shell
quoting or fragment files exist anywhere in the path.

### Packaging and host integration

- Native archives ship the server binary next to `uni-edit` and the
  installed-native smoke exercises an initialize/tools-list handshake.
- Adapters and hooks continue to classify writes through the existing
  policy; a typed call is not an authorization boundary.
- Hosts without typed support keep the CLI fallback, which remains
  byte-for-byte unchanged.
- Transport overhead stays inside the E0 budgets: the added JSON-RPC
  envelope per call is a few hundred bytes against the 65,536-byte typed
  result limit, and no call count changes.

## Consequences

`crates/uni-edit-typed` exists and the workspace gains a third product
crate. The CLI crate gains a library target so the typed transport and the
binary share one presentation layer. E2 selection tokens can be emitted on
typed reads and consumed by a typed selection replacement without further
transport work. Anything not in the tool surface (init, inspect, policy,
config check, hooks) remains CLI-only until a later proposal adds it.

## Acceptance criteria

- Handshake, tools/list, tools/call, ping, and unknown-method handling pass
  conformance tests in-process.
- Every tool result matches the corresponding CLI agent presentation for
  the same argv on success and failure.
- Normal read/create/replace/patch/apply workflows run with no shell or
  quoting construction.
- Installed native archives contain and smoke the server binary.
- CLI behavior stays byte-identical (full corpus and suite green).

## Outcome

Landed on 2026-09-11 as the `uni-edit-mcp` server in `crates/uni-edit-typed`,
backed by a new library target in `crates/uni-edit-cli` so the binary and the
typed transport share one presentation layer; every command now exposes a
non-printing `*_output` function returning the agent projection, detailed
JSON, plain rendering, and exit code. Conformance tests compare each tool's
structured content against the CLI agent presentation byte-for-byte on
success and failure, and the installed-native smoke performs an initialize
handshake with Python absent. Transport overhead is a few hundred bytes of
JSON-RPC framing per call, inside the E0 result budget.

## Alternatives considered

### Spawn the CLI per typed call

Rejected. It would reintroduce process overhead and argument-string
parsing in the host and still not share the presentation layer.

### Custom non-MCP stdio protocol

Rejected. MCP gives Cursor-class hosts a portable typed surface without a
custom bridge; the JSON-RPC subset implemented is small.

### Persistent daemon

Rejected. The roadmap requires no daemon or shared mutable state, and a
stateless child per session preserves the CLI's per-call safety model.

## Amendment (2026-09-12, ADR-0058)

The E1 landing left path identity to process CWD. ADR-0058 closes that gap:
typed MCP `file` / `config` arguments and apply-spec targets must be absolute;
relative paths fail closed with `relative_path_rejected`, and successful
path-bearing results echo `resolved_path`. CLI relative-path behavior is
unchanged. No workspace-root env or MCP roots protocol is introduced here.

## References

- ADR-0030
- ADR-0051
- ADR-0054
- ADR-0055
- ADR-0058
- docs/agent-ergonomics-roadmap.md
