# ADR-0011: Fail closed on schema typos and define recursive glob semantics

## Status

Accepted (2026-07-23)

## Context

The configuration loader accepted unknown keys. A misspelling such as
`ewline = "lf"` was therefore ignored and silently weakened the intended
policy. Apply specifications had the same problem: unknown fields and multiple
aliases for one value were accepted, so a producer typo could appear to
succeed while expressing a different edit.

The documented configuration used patterns such as `legacy/**/*.cpp`, but
`PurePosixPath.match()` does not give `**` the promised zero-or-more-directory
semantics in every position. A file directly under `legacy/` could fail to
match the documented rule.

## Decision

Configuration and apply specifications are strict schemas:

- configuration permits only `defaults` and `rules` at the top level;
- defaults permit only `encoding` and `newline`;
- rules permit only `glob`, `encoding`, and `newline`;
- apply specifications permit only `version`, `file`, `expect_hash`, and
  `edits`;
- edit objects permit only the fields defined for their selected edit type;
- exactly one alias from each semantic alias group is accepted;
- apply schema version `1` is explicit, while an omitted version remains
  compatible with existing specifications and is interpreted as version 1;
- all schema checks run before the target file is loaded or written.

Glob matching is implemented by path segment:

- `**` as a complete segment matches zero or more path segments;
- other segments use case-sensitive shell-style matching;
- a one-segment pattern such as `*.md` matches the basename at any depth,
  preserving existing rule behavior;
- globs must be relative and may not contain `..`;
- Windows separators are normalized to POSIX separators.

Edits in one apply specification remain sequential: each edit observes the
text produced by the preceding edit. Version 1 freezes that behavior.

## Consequences

Positive:

- policy typos fail visibly instead of weakening enforcement;
- generated edit specs have a stable, versioned contract;
- recursive rules behave consistently at zero, one, and many directory
  levels;
- schema failures occur before target-file I/O.

Compatibility costs:

- previously ignored configuration or edit fields now fail;
- producers that emitted two aliases for the same value must emit one;
- absolute or parent-traversing globs are rejected.

## Rejected alternatives

### Warn and continue on unknown fields

Rejected because warnings are easy to miss in hook and agent output, leaving
the policy fail-open.

### Keep `PurePosixPath.match()` and change the documentation

Rejected because recursive rules are useful and already appear in the shipped
configuration guidance.

### Require `version` immediately

Rejected for this stage because it would break every existing apply spec.
Missing version is a deliberate compatibility alias for version 1; future
schema changes must use a new explicit version.

## References

- Audit findings A08, A09, and A23
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `docs/implementation-plan.md`
