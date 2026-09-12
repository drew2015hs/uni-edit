# ADR-0058: Absolute-only path contract for the typed MCP surface

## Status

Accepted (2026-09-12)

## Context

E1 (ADR-0056) landed `uni-edit-mcp` as a stateless JSON-RPC stdio server that
shares the CLI presentation layer. Tool `file` / `config` arguments were passed
through to core, where relative paths join `std::env::current_dir()` of the MCP
process. Hands-on use showed hosts often spawn the server with a CWD that is not
the consumer workspace, and agent sessions jump directories frequently. Silent
relative resolution can therefore open or edit the wrong file. ADR-0056 did not
define a path contract. Reusing `UNI_EDIT_REPO_ROOT` is incorrect: it already
means the install/plugin bundle root for doctor layout evidence.

## Decision

On the typed MCP surface only:

- Every `file` and `config` tool argument must be an absolute filesystem path.
- Every target path inside an in-band apply/preview spec must likewise be
  absolute.
- Relative paths fail closed with `relative_path_rejected` and a `next_action`
  that tells the caller to pass an absolute path. There is no CWD fallback, no
  `UNI_EDIT_WORKSPACE_ROOT`, and no MCP roots anchoring in this decision.
- Successful path-bearing tool results echo `resolved_path` (the lexical /
  canonical absolute identity actually used) in `structuredContent` so the
  model can verify what was touched.
- Absolute paths continue through existing `resolve_lexical` and policy
  discovery. CLI relative-path behavior is unchanged.

## Consequences

- Hosts and agents must construct absolute paths before calling typed tools.
- Wrong-CWD relative edits become hard errors instead of silent mis-targets.
- Conformance comparisons strip the advisory `resolved_path` (and selection
  tokens) when asserting byte-identical core fields against the CLI.
- A later ADR may opt into explicit workspace-root relative paths; this ADR
  deliberately rejects that for jump-prone agent sessions.

## Acceptance criteria

- Relative `file` / `config` / apply-spec targets are rejected with
  `relative_path_rejected` and no mutation.
- Absolute paths succeed and include `resolved_path`.
- CLI behavior and existing absolute-path conformance remain green.
- ADR-0056 records an amendment pointing here; A68 is closed in the register.

## Outcome

Landed on 2026-09-12 in `crates/uni-edit-typed`: absolute-path validation at
every path-bearing tool entry, apply-spec preflight rejection of relative
targets, `resolved_path` echo on success, and typed conformance coverage for
the reject matrix plus advisory-field stripping.

## Alternatives considered

### Env / initialize-roots anchoring with CWD fallback

Rejected. A wrong silent root is worse than a hard reject when agent working
directories jump.

### Absolute paths plus optional explicit workspace root

Deferred. Useful later if hosts reliably supply a root; not the first fix.

### Mutating `config::resolve_lexical` globally

Rejected. That helper is shared with the CLI and hooks; MCP-only policy belongs
in the typed crate.

## References

- ADR-0056
- docs/agent-ergonomics-roadmap.md
- docs/findings/2026-07-23-deep-audit-and-roadmap.md (A68)
