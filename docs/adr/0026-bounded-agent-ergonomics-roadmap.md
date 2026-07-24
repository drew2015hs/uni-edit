# ADR-0026: Approve bounded agent ergonomics and workflow expansion

## Status

Accepted (2026-07-24)

## Context

S3.1 closed the known encoding-evidence and unbounded-content-read risks. Real
use during that work showed that the safety model is effective: changed-file
verification caught a trailing-newline drift after code, type, documentation,
and release checks had all passed.

The remaining friction is concentrated around preparing safe operations:

- a new managed file needs a native placeholder because writes require an
  existing revision;
- agents naturally produce unified diffs but the CLI accepts fragments or a
  dedicated JSON edit spec;
- locating an unknown anchor requires a separate search and line translation;
- truncated reads require callers to reconstruct continuation state;
- read limits measure decoded content rather than the final compact envelope;
- cross-file edits have neither all-target preflight nor conditional rollback;
- OpenCode injects the full detailed skill while adapter diagnostics assume
  Claude-specific artifacts.

ADR-0020 keeps S3.2 reserved for encodings backed by real consumer fixtures.
That demand gate is not a dependency barrier: the user has now approved these
measured ergonomics and consistency problems as separate work.

## Decision

Approve two bounded stages while leaving S3.2/A30 demand-driven.

S3.3 covers single-file agent ergonomics:

1. S3.3.1 / A36 adds rule-driven exclusive creation.
2. S3.3.2 / A37 adds revision-bound, zero-fuzz, single-file unified patching.
3. S3.3.3 / A38 adds bounded literal anchor search reads.
4. S3.3.4 / A39 adds versioned, stale-safe read continuation.
5. S3.3.5 / A40 enforces budgets against the exact compact stdout envelope.

S3.4 covers bounded workflow expansion:

1. S3.4.1 / A41 adds batch preflight and conditional rollback for existing
   files under one config root.
2. S3.4.2 / A42 makes the existing host adapters share a compact bootstrap and
   report host-specific capabilities honestly.

Each numbered item receives focused tests, an ADR or explicit ADR amendment,
documentation/status updates, the full applicable quality gates, and its own
commit.

The following invariants are not negotiable:

- managed existing-file writes remain bound to a revision returned by a read;
- uncertain automatic encoding never becomes writable without an explicit
  configuration rule;
- every candidate passes encode/decode and profile verification before write;
- every successful write is reloaded and verified;
- path policy, root confinement, metadata refusal, and optimistic concurrency
  remain shared core behavior;
- existing `replace`, `apply`, plain output, and detailed JSON stay compatible;
- no operation returns partial lines as replacement anchors.

Creation requires absence instead of a prior revision. It uses exclusive
creation, derives encoding/newline behavior from the effective rule, validates
the complete candidate before touching the path, and never overwrites an
existing directory entry.

Patch is single-target and zero-fuzz. The CLI target is authoritative; patch
headers cannot redirect it. Multi-file, rename, binary, malformed, overlapping,
or context-mismatched patches fail before writing.

Continuation is a stateless convenience token, not an authorization secret. It
binds the resolved path, revision, remaining range, policy evidence, format
version, and effective limits. Malformed, oversized, stale, or policy-mismatched
tokens fail closed.

Agent byte/token budgets cover the exact compact JSON serialization including
escaping, metadata, and its final newline. The token count remains the stable
project heuristic, not a model tokenizer or billing value.

Batch apply does not claim cross-path atomic visibility. All targets preflight
before the first write; a caught mid-commit failure triggers reverse
conditional rollback. Rollback refuses a detected external file version and
never intentionally overwrites it. As ADR-0032 clarifies, userspace
compare-then-replace is an optimistic check, not kernel compare-and-swap, so it
cannot eliminate the final narrow race interval. Results explicitly distinguish
`committed`, `rolled_back`, and `partial_commit`. Process crashes, power loss,
durable recovery journals, file creation/deletion, and external observers seeing
intermediate states are out of scope for the first batch version.

Adapter work is limited to existing integrations. It does not approve MCP,
daemon operation, network services, typed transports, or new write semantics.

## Acceptance criteria

S3.3 exits when:

- a known-position edit is still two calls and needs no temporary fragments or
  spec file;
- a new managed file is one exclusive verified call;
- a unique unknown anchor needs one bounded search-read before the write;
- a truncated response can be continued directly without rebuilding path,
  range, revision, policy, or budgets;
- every successful compact read stays within both stated final-output budgets;
- encoding/BOM/newline/trailing-newline, collision, malformed input, stale
  revision, race, and failure-without-write tests pass.

S3.4 exits when:

- every batch target is preflighted before the first write;
- duplicate canonical paths, cross-root targets, unsupported metadata, stale
  revisions, and invalid candidates leave all target bytes unchanged;
- caught commit failures either restore committed files conditionally or report
  explicit recovery-required paths without overwriting external changes;
- OpenCode startup context is below 1000 UTF-8 bytes and detailed guidance
  remains discoverable on demand;
- doctor checks adapter-specific artifacts and never upgrades an unproven host
  to hard-guardrail enforcement.

## Consequences

- The next work optimizes preparation and transport around the existing safety
  boundary instead of weakening it.
- Temporary-file and tool-call metrics become explicit product acceptance
  evidence.
- Cross-file behavior has a truthful recoverability contract rather than a
  misleading atomic label.
- S3.2 can still start independently when a real encoding fixture appears.

## Alternatives considered

### Remove revision proof to make edits one call

Rejected. That would erase the optimistic concurrency boundary that makes
managed writes trustworthy.

### Treat all approved work as one feature commit

Rejected. Creation, patch parsing, continuation, envelope budgeting,
conditional rollback, and adapter policy have different failure domains and
must remain independently reviewable and revertible.

### Claim atomic multi-file commits

Rejected. Portable filesystems provide atomic replacement per path, not one
atomic visibility boundary across independent paths.

### Add MCP or a daemon now

Rejected. Current friction can be removed through the released CLI/core without
introducing a long-lived process or a second semantic implementation.

## References

- ADR-0014
- ADR-0017
- ADR-0020
- ADR-0025
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `docs/implementation-plan.md`
