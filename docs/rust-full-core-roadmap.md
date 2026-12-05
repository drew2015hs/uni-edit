# Rust full-core product roadmap

This document is the execution reference for ADR-0039. Completion
status and evidence remain authoritative in the A48-A55 entries of
findings/2026-07-23-deep-audit-and-roadmap.md; the checkbox mirror remains
implementation-plan.md. This document defines scope, dependency order,
acceptance gates, and commit boundaries, but does not maintain a separate
backlog.

## Product outcome

A user installs one native uni-edit executable and receives the complete public
CLI without Python. Existing skills, hooks, adapters, configuration files, and
agent workflows continue to use the same command names and JSON contract.
Python remains directly runnable by maintainers as an independent reference
until a later retirement decision.

Complete means more than making the current 53 corpus cases green. The Rust
implementation must preserve the product's trust claims under ordinary
success, invalid input, metadata constraints, concurrent changes, caught I/O
failure, and batch partial recovery.

## Baseline

At program start:

| Surface | Python reference | Rust core | Shared corpus |
|---|---|---|---|
| Policy and config | Complete | Complete for policy and config check | Covered |
| Inspect and read | Complete | Complete | 27 Rust cases |
| Diagnostics and Git | Complete | Not implemented | Sparse |
| Single-file writes | Complete | Not implemented | Functional seed only |
| Exclusive creation | Complete | Not implemented | Functional seed only |
| Unified patch | Complete | Not implemented | Functional seed only |
| Structured and batch apply | Complete | Not implemented | Functional seed only |
| Installation | Python launcher | Development binary only | Python install smoke |

The initial corpus has 53 cases. Twenty-four invoke a mutating command, sixteen
return success, and thirteen actually mutate bytes or create a path. The runner
asserts named bytes but not complete filesystem or metadata state.

## Non-goals

The S4 program does not add:

- GB18030, Big5, Shift-JIS, or other new codecs;
- durable crash or power-loss recovery journals;
- cross-file atomic visibility;
- kernel compare-and-swap guarantees for path replacement;
- AST-aware operations;
- MCP or daemon transport;
- new adapter hosts;
- removal of the Python reference.

Scope changes require a separate product decision rather than being folded into
the port.

## Target architecture

The Rust package becomes a library crate with a thin CLI binary. Modules may be
split further during implementation, but dependency direction must remain:

    config/path policy
             |
             v
    profile/codec/newline ------> Git baseline
             |                         |
             v                         v
    candidate/edit/verify ------> semantic diff
             |
             v
    snapshot/metadata/stage/write
             |
       +-----+------+
       |            |
       v            v
    replace/create  patch
       |            |
       +------v-----+
              apply
               |
               v
       CLI render and exit status

The read path may depend on profile and config but never on mutation modules.
Candidate construction is pure. Filesystem mutation accepts preflighted bytes
and snapshots. CLI rendering consumes typed result values and does not decide
safety policy.

Production filesystem and process interfaces have real implementations.
Tests use deterministic doubles for failure points and state transitions.
No test-only environment switch is accepted in the shipping command.

## Test strategy

### Layer 1: executable corpus

Corpus schema evolution is backward compatible. Existing cases remain valid.
The richer setup and expectations must support:

- regular files from exact bytes;
- directories, symlinks, and hard links where the platform supports them;
- mode bits and supported extended attributes;
- raw stdin bytes, with optional explicit text substitution only;
- environment overrides needed for ordinary public behavior;
- complete workspace manifests or explicit allowlists;
- exact final bytes, directory-entry types, link relationships, mode, selected
  metadata, and absence of staging artifacts;
- per-case capability requirements with explicit skips, never silent passes.

The runner stays language-independent and executes only the supplied CLI.

### Layer 2: portable vectors

Data-only vectors cover:

- strict codec decode and encode results;
- BOM addition, preservation, and rejection;
- newline analysis, inserted-newline selection, whole-file migration, and EOF;
- occurrence and span edit semantics;
- unified diff tokenization, grammar, hunk coordinates, application, and error
  classification;
- candidate profile changes and semantic diff inputs.

Vectors must not encode Python object names or Rust type details.

### Layer 3: implementation-local faults

Rust tests inject failures and races around:

- initial snapshot and revision comparison;
- temporary creation, write, sync, close, metadata copy, and replace;
- reload, exact-byte comparison, and post-write verification;
- exclusive create collision and cleanup;
- batch staging, barrier, ordered commit, reverse rollback, rollback refusal,
  cleanup, and live final revision reporting;
- Git subprocess exit, invalid byte paths, and missing repositories.

Python tests remain the behavioral source while equivalent Rust invariants are
built. Publicly observable outcomes are promoted into Layer 1 where practical.

## Stage S4.0 / A48: strengthen the write contract

Deliverables:

- backward-compatible corpus schema and runner upgrades;
- complete-tree and unexpected-artifact assertions;
- raw stdin support;
- portable setup and expectation primitives for modes and links;
- public write-output coverage in plain, detailed JSON, and compact agent form;
- write subcommand help and structured argument failures;
- representative public cases promoted from Python tests;
- documented routing between corpus, vectors, and local fault tests.

Exit gate:

- all original 53 cases pass unchanged;
- new cases pass against Python on every applicable platform;
- runner self-tests prove that extra files, metadata drift, and invalid raw
  stdin behavior are detected;
- the corpus still imports no uni-edit package code.

Commit boundary: contract and harness only; no Rust write implementation.

Outcome (2026-07-27): complete. All 53 original cases remain byte-identical,
26 rich write cases bring the executable corpus to 79, and four portable vector
suites cover codec, newline, structured-edit, and strict-patch transformations.
The Python oracle, runner self-tests, Ruff, and strict Mypy gates are green.

## Stage S4.1 / A49: complete non-mutating Rust surfaces

Implement explain, verify, verify changed, diff, doctor, preview, remaining
config behavior, and all corresponding help and presentations. Add Git process
abstraction where needed. ADR-0041 fixes the native library boundary, exact-argv
process contract, and byte-preserving Git model used throughout this stage.
ADR-0042 fixes Python-compatible decoded diff matching, rendering, and
truncation as an owned, language-neutral contract.

Exit gate:

- every non-mutating public command is implemented by Rust;
- relevant corpus cases run against Rust without Python fallback;
- Git baseline behavior covers worktree, index, untracked, rename, filters, and
  non-ASCII paths;
- doctor reports host evidence honestly and remains independent of Python;
- dry-run and preview construct the same candidate as later writes.

Commit boundary: one commit for the shared Git/diagnostic foundation and one or
more command-group commits only when each group is independently green.

Outcome (2026-07-27): complete. Native explain, verify, changed verification,
semantic diff, doctor, preview, and apply dry-run now own their full contracts.
Git/config boundaries, immutable candidate bytes, strict v1/v2 planning, all-
target preflight, help, and three output presentations have focused tests. The
two frozen preview cases are permanent entries in the Rust corpus gate.

## Stage S4.2 / A50: safe existing-file writer and replace

Build pure candidate construction first, then the existing-file mutation state
machine:

    load snapshot
    -> policy and revision gate
    -> ordered edit
    -> complete candidate validation
    -> same-directory staging
    -> metadata preservation
    -> final original snapshot barrier
    -> per-path atomic replacement
    -> reload and exact-byte comparison
    -> built-in verification

Implement replace inline and file-backed fragments, occurrence selection,
hashless unmanaged policy, no-op behavior, and every presentation.

Exit gate:

- UTF-8, UTF-8 BOM, strict GBK, UTF-16 LE/BE, ASCII-compatible, CR/LF/CRLF,
  mixed-newline preservation, migration, and EOF cases produce exact bytes;
- unencodable, ambiguous, unsafe, stale, hard-linked, path-confined, and policy
  failures leave original bytes unchanged;
- mode and supported xattrs are preserved; unsupported metadata fails closed;
- injected write, sync, close, replace, reload, and verify failures yield the
  documented state and no unreported artifact;
- final snapshot races preserve external bytes;
- replace passes its complete corpus slice on all platforms.

Commit boundary: pure candidate layer, writer layer, and replace command are
separate commits if each has an independently meaningful test gate.

Outcome (2026-07-27): complete. ADR-0045 freezes target and configuration
snapshots and defines one fail-closed publisher with explicit cleanup and
committed-unverified reporting. Native replace compiles inline or file-backed
arguments into the shared edit/candidate layers, preserves supported metadata,
passes deterministic boundary-failure tests, and owns all 14 frozen replace
corpus cases across plain, detailed JSON, and compact agent presentations.

## Stage S4.3 / A51: exclusive create and proposal init

Implement create with absence proof and init with proposal-first scanning.
Creation uses exclusive directory-entry creation rather than a prior
placeholder or overwrite.

Exit gate:

- existing files, directories, valid symlinks, and dangling symlinks are never
  overwritten;
- missing parents are not created;
- collision races preserve the competitor;
- encoding, BOM, newline, and policy conflicts fail before publication;
- caught failures remove only the unchanged file created by this invocation;
- external replacement after publication is retained and reported as recovery
  required;
- init scanning is bounded, deterministic, non-overwriting, and emits identical
  proposal bytes and presentations;
- create and init pass their full corpus slices on all platforms.

Commit boundary: exclusive creation primitive and create command precede init.

Outcome (2026-07-27): complete. ADR-0046 provides one ownership-proving
exclusive creation state machine for user content and generated proposals.
ADR-0047 makes onboarding traversal deterministic, bounded, symlink-safe, and
proposal-only. All 11 create cases and both init cases belong to the permanent
Rust corpus gate, covering collisions, invalid stdin, configured GBK/CRLF,
UTF-8 BOM, mixed-newline preservation, conservative exact rules, and all
presentations.

## Stage S4.4 / A52: strict unified patch

Port the owned parser and exact application model. Do not invoke patch or Git
apply.

Exit gate:

- hunk-only, standard headers, safe Git prelude, single/multiple hunks, empty
  files, deletion to empty, CR/LF/CRLF transport, and explicit EOF transitions
  match the reference;
- coordinate, count, context, overlap, ordering, marker, size, BOM, NUL,
  surrogate, multi-file, create/delete, rename/copy, mode, and binary
  rejections match documented error classes;
- header paths never gain filesystem authority;
- additions follow candidate encoding/newline policy and reject unencodable
  text before writing;
- stdin and file-backed patch sources plus plain, JSON, agent, dry-run, and help
  surfaces pass differential coverage;
- writer fault and race behavior is inherited rather than reimplemented.

Commit boundary: parser/vector port and CLI integration are separate commits.

Outcome (2026-07-27): complete. ADR-0048 owns the pure parser/application
engine, with permanent vectors for strict grammar, coordinates, newline, EOF,
metadata, overlap, and bounded adversarial cases. The native CLI makes FILE
authoritative, requires the establishing revision, compiles additions through
the shared encoding/newline candidate layer, and reuses the fail-closed
publisher. All 10 patch corpus cases, exact help, stdin/file input, plain,
JSON, agent, dry-run, GBK, UTF-16, CRLF, and no-final-newline behavior now
belong to the permanent Rust gate.

## Stage S4.5 / A53: structured apply and batch recovery

Implement strict legacy/v1 schemas, every edit type, version 2 batch planning,
all-target preflight, staging, barrier, ordered commit, reverse conditional
rollback, and truthful result states.

Exit gate:

- replace, insert before/after, character span, and encoded byte span edits are
  sequential and schema-strict;
- file-backed and stdin specs resolve relative targets from their documented
  bases;
- v2 rejects duplicates, aliases, hard links, config targets, missing config,
  cross-root targets, stale revisions, invalid metadata, and invalid candidates
  before the first replacement;
- all candidates and rollback images stage before the barrier;
- barrier races cause no replacement;
- caught mid-commit failure rolls back proven candidates in reverse;
- external changes are never overwritten and produce partial_commit plus
  recovery_required when restoration is unsafe;
- success, no-op, dry-run, rollback, partial recovery, and caught failures leave
  no staging artifacts;
- detailed, agent, and plain results report the same states and non-success
  batch outcomes exit nonzero.

Commit boundary: edit/schema engine, batch planner, and commit/rollback state
machine are separate commits.

Outcome (2026-07-27): complete. ADR-0044 owns strict legacy/v1/v2 schemas,
the complete sequential edit engine, immutable candidates, and all-target
preflight. ADR-0049 reuses the native publication boundary to stage every
candidate and rollback image, run target/configuration barriers, commit in spec
order, and conditionally restore only proven batch-owned versions. Deterministic
fault tests cover staging, barrier, commit, verification, rollback refusal, and
cleanup residue; all 7 apply corpus cases now belong to the permanent Rust gate,
bringing the native differential suite to 76 cases.

## Stage S4.6 / A54: complete parity and release certification

Close all residual CLI and cross-platform gaps.

Exit gate:

- every command advertised by root help is implemented;
- full Python and full Rust executions pass the same expanded corpus;
- Rust fmt, clippy with warnings denied, unit, integration, release, corpus, and
  install smoke pass on Linux, macOS, and Windows;
- no Rust test or release job can skip a required capability;
- output sizes, startup time, large-file read behavior, and write latency are
  measured against accepted budgets;
- malformed input never produces a panic or traceback-like leak;
- release version and artifact manifests are consistent.

Commit boundary: parity closure, CI/release gate, and documentation truth may be
separate commits but no checkbox closes before the complete matrix passes.

Outcome (2026-07-27): complete. Both cores pass all 80 recorded cases and five
portable vector suites. ADR-0050 makes locked fmt, denied-warning clippy, all
tests, release build, version consistency, exact platform-applicable corpus,
installed-native read/write smoke, malformed-input isolation, and broad
startup/output/5 MiB read/1 MiB write budgets mandatory on Linux, macOS, and
Windows. Local macOS certification measured 3.386 ms median startup, 32.907 ms
large search-read, 52.181 ms verified write, and 332 compact output bytes.

## Stage S4.7 / A55: native distribution and default cutover

Ship native release artifacts and change the supported installation path.

Exit gate:

- supported target artifacts are checksummed and install as uni-edit;
- install smoke starts from an environment with no usable Python;
- skills, hooks, and adapters pass against the native executable;
- repository maintainers retain an explicit Python reference command for
  differential diagnosis;
- installed Rust never dispatches to Python;
- upgrade and rollback instructions are documented;
- the prior Python-on-PATH behavior is replaced only in this final commit.

Commit boundary: artifact production may land before cutover; the default
switch is its own auditable commit.

Outcome (2026-07-27): complete. ADR-0051 landed in bounded, auditable steps:
native hook ownership; deterministic versioned archives, install, and rollback;
a four-target native-host matrix with exact checksum assembly; and default
runtime cutover in af37df9. Artifact smoke installs into a fresh prefix,
removes Python from child PATH, exercises managed read/write, all five adapters,
and the real hook wrapper. The Python wheel exports only uni-edit-reference.
Local aarch64 macOS certification passed the full Rust/Python suites and measured
3.129 ms median startup, 30.547 ms large read, and 50.601 ms verified write.
The release workflow requires the same native-host archive/install evidence for
all four supported targets before checksum and release assembly.

## Per-step verification

Every implementation commit runs the narrowest meaningful focused tests first,
then all affected contract layers. Before a stage is marked done, run:

- cargo fmt check;
- cargo clippy for all targets with warnings denied;
- locked Rust unit and integration tests;
- affected corpus slice against both executables;
- Python unit discovery;
- Ruff and strict Mypy;
- documentation and release checks;
- YAML validation;
- Git diff hygiene.

The final stage runs every check from a clean worktree-equivalent checkout and
records platform CI evidence.

## Rollout and rollback

Before S4.7, Rust is invoked explicitly in tests and development. Unsupported
commands fail clearly. Python remains the normal installed path.

At S4.7, release artifacts and installers select Rust explicitly. Rollback is
an explicit installer or symlink choice documented for maintainers; there is no
automatic per-command fallback because that would make capability and failure
origin ambiguous.

The Python reference is retained through at least one stable release line after
cutover. A future ADR may retire it only after field evidence shows no
byte-profile escapes, unacceptable false blocks, or unresolved differential
failures.

## Definition of done

The S4 program is done when a fresh user can install uni-edit on Linux, macOS,
or Windows without Python; run every documented command; edit mixed-encoding
files with the same byte, policy, concurrency, and recovery guarantees as the
reference; and use existing agent integrations without changing workflow.
