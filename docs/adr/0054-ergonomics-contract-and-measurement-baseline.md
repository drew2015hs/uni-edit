# ADR-0054: Freeze the agent ergonomics contract and measurement baseline

## Status

Accepted (2026-09-11)

## Context

[The agent ergonomics roadmap](../agent-ergonomics-roadmap.md) is a prioritized
proposal whose typed transport (E1) and token/proof stages (E2-E7) depend on a
frozen contract. Today that contract exists only as roadmap prose:

- typed operation families, stable error semantics, and the proof taxonomy are
  not recorded as testable definitions;
- no transport-independent limits exist for token size, result size, candidate
  count, or resolver search windows;
- no reproducible baseline measures call counts, output bytes, or latency for
  the workflows later stages claim to improve, so budget claims cannot be
  checked;
- the compatibility rule between existing CLI JSON and future typed results is
  implicit.

The register promotion discipline requires an accepted ADR before
implementation. Without E0, E1 could start without targets, and E2-E7 could
move the contract informally. The Rust native product is complete and
certified (ADR-0039 through ADR-0053), so the CLI surface it exposes today is
the stable compatibility baseline this contract must preserve.

## Decision

Promote E0 as a prerequisite stage with a documentation, fixture, and
measurement commit boundary. No typed transport, token issuance, or proof
semantics are implemented in E0.

### Freeze the typed operation families

The typed surface maps onto existing public behavior and adds none:

- policy/explain and doctor diagnostics;
- bounded read by lines and exact find;
- continuation;
- create;
- replace;
- strict patch;
- apply/preview;
- semantic diff and verification diagnostics.

Each typed result and error must match the corresponding native CLI command
semantics where the CLI emits JSON, and map to the same stable error taxonomy.
New error codes and result fields may be added only additively through
explicitly versioned surfaces.

### Freeze the proof taxonomy and token envelope requirements

E0 freezes the shared taxonomy from the roadmap - revision, read proof,
selection token, successor proof, and candidate token - as definitions with
issuing operation, scope, and permitted use, without issuing any token. Tokens
that later stages introduce must use a versioned self-contained envelope with
deterministic validation, integrity binding to path, revision, policy
fingerprint, selected bytes, and limits, and a strict maximum size, following
the continuation-token precedent of ADR-0030. Tokens are integrity-bound state
carriers, never bearer authorization.

### Freeze transport-independent limits

E0 records fixed maximums that no transport or host may exceed: selection and
candidate token encoded size, single typed result size, candidate count per
ambiguous match, resolver search window, and read budgets. Read budgets reuse
the ADR-0031 compact-envelope model. Limits live in one checked contract
fixture so E1-E7 tests consume the same values.

### Build the measurement baseline harness

A checked-in harness in the Rust product tree measures, for each
representative workflow, the call count, exact stdout bytes, and warm p50/p95
latency on Linux, macOS, and Windows, and writes a deterministic baseline
record. The representative workflows are:

- known-range replace;
- unknown unique anchor replace;
- repeated anchor selection;
- strict patch with stale coordinates;
- three edits in one file;
- a second edit immediately after a successful write;
- a deterministic version or configuration bump;
- create and multi-file apply as compatibility controls.

The recorded baseline and the frozen budgets for E1-E7 are mirrored in the
active register when the harness lands. If E0-R relocates product paths, the
harness moves mechanically with the relocation and its records stay valid.
The `budgets` object in `corpus/typed_contract.json` is the frozen
promotion target set used for stage audits; a separate `stage_targets`
block is not required while those workflow budgets remain the authoritative
call-count ceilings.

### Compatibility rule

Existing CLI JSON output, commands, and public contracts remain backward
compatible. Typed results are projections of the same Rust library boundary
the CLI uses; no second implementation of edit semantics is created. Any
contract change after this freeze requires an ADR amendment before the stage
that needs it is promoted.

## Consequences

E1 cannot be scheduled until the harness lands, the baseline is recorded, and
the E0 exit gate passes. Contract definitions become testable: fixtures and
later conformance tests consume them. There is no user-visible product change
in E0; the CLI remains the only supported interface. The contract adds a
reviewed artifact that E1-E7 ADRs must cite instead of restating semantics.

## Acceptance criteria

- The frozen operation families, error mapping rule, proof taxonomy, limits,
  and compatibility rule are recorded in one accepted contract document
  consumed by the harness fixtures.
- The measurement harness runs all eight representative workflows on Linux,
  macOS, and Windows and writes a reproducible baseline record in CI-reusable
  form.
- Every later stage has fixed call-count, safety, output, and latency targets
  recorded in the active register before its promotion.
- No typed transport, token issuance, or proof implementation lands under E0.
- `python scripts/docs_checks.py` and the full release gates remain green.

## Outcome

The contract fixture (`corpus/typed_contract.json` with frozen operation
families, error mapping, proof taxonomy, token requirements, limits, typed
budgets, and the recorded baseline) and the measurement harness (the
`ergonomics_baseline` integration test in the Rust product tree) landed on
2026-09-11. The harness measures all eight representative workflows through
agent presentations with relative workspace paths, so recorded call counts and
output bytes are host-independent; it asserts them against the committed
baseline and asserts warm p95 latency inside the per-call ceiling on every
run. The recorded Windows debug-build baseline is 2 calls for known-range and
unknown-anchor replacement, 3 for repeated-anchor selection and stale-patch
recovery, 4 for three same-file edits, 3 for read-write-write continuation
(the core already chains write revisions without a mechanical re-read), 2 for
a deterministic version bump, and 3 for create plus batch apply, at a p50 of
13-20 ms per call. No typed transport, token issuance, or proof semantics were
added.

## Alternatives considered

### Start E1 without E0

Rejected. Transport work would fix schemas before budgets and taxonomy exist,
and later ergonomics claims would be unverifiable against any baseline.

### Freeze the contract inside the E1 ADR

Rejected. The contract is transport-independent and shared by E2-E7; burying
it in one stage's ADR would force every later stage to amend it.

### Measure only at E1 completion

Rejected. Budgets must exist before implementation to bound design choices;
after-the-fact measurement cannot distinguish regression from intent.

## References

- ADR-0030
- ADR-0031
- ADR-0039
- ADR-0050
- docs/agent-ergonomics-roadmap.md
- docs/findings/2026-07-23-deep-audit-and-roadmap.md
