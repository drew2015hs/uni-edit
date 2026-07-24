# ADR-0020: Establish a productization baseline before Stage 3 expansion

## Status

Accepted (2026-07-24)

## Context

Stage 1 established a trustworthy write boundary and Stage 2 made the safe
workflow smaller and easier to adopt. Their exit criteria passed, so the
feature-expansion gate in ADR-0010 is no longer blocked by those stages.

The repository is still not ready for a repeatable release:

- repository-wide Ruff and Mypy checks fail;
- version values are duplicated across Python and adapter manifests;
- package metadata, license, CI, build validation, and tag policy are absent;
- current and historical documents disagree about stdin specs, backlog
  ownership, and whether the original MCP gate has been met.

Adding encodings, MCP, or other surfaces before resolving that baseline would
increase the amount of code and documentation that must later be reconciled.

## Decision

Stage 3 begins with a bounded S3.0 productization baseline. It closes only audit
items A33-A35 and does not add editing capabilities.

S3.0 is sequenced as three independently committed steps:

1. S3.0.1 makes repository-wide Ruff and Mypy checks pass and records their
   supported configuration.
2. S3.0.2 establishes one authoritative version, package and license metadata,
   reproducible wheel/sdist validation, multi-platform CI, and an explicit
   version-tag release gate.
3. S3.0.3 reconciles active documentation with implemented behavior and adds
   automated checks for version, ADR, backlog, and supersession drift.

Each step updates the audit register and implementation plan, records material
decisions in an ADR, adds focused regression coverage, runs proportionate full
verification, and receives its own commit.

After S3.0, capability work remains explicitly prioritized:

- S3.1 covers A31-A32: bounded reads and explainable uncertain detection;
- S3.2 covers A30: only encodings backed by real consumer fixtures;
- MCP/daemon, cross-file transactions, audit logs, adapters, and AST-aware
  operations remain separate proposals.

## Consequences

- Stage 3 can begin without conflating engineering hygiene with product
  expansion.
- A green release baseline becomes a gate for every later capability.
- The original ADR-0002 validation gate can be marked satisfied without
  treating MCP as automatically approved or next in priority.
- S3.0 deliberately produces no new encoding, edit, or adapter semantics.

## Alternatives considered

### Start with additional encodings

Rejected for S3.0. More codecs increase fixture, detection, documentation, and
release obligations before those obligations are automated.

### Start with MCP

Rejected for S3.0. The Stage 1 validation prerequisite has been met, but that
only makes MCP eligible for prioritization; it does not make it more important
than a clean release baseline.

### Fix packaging, static checks, and documents in one commit

Rejected. Separate commits keep acceptance evidence and rollback boundaries
clear and preserve the repository's stage-update rule.
