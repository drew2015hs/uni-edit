# ADR-0012: Make managed scope path-based and bind writes to root and read proof

## Status

Accepted (2026-07-23)

## Context

Hooks previously decided whether a file was managed by running `inspect` and
requiring `text_like = true`. That made the safety boundary depend on decoding
the current bytes. A corrupt, externally converted, missing, or newly created
path could therefore become unmanaged exactly when protection was most
important. Post-write verification repeated the same filter and could suppress
the resulting corruption.

Config-bound reads and writes also accepted resolved paths outside the config
root. Finally, `--no-require-hash` could disable the read-version proof even
for a path that project policy declared managed.

## Decision

Managed status is a pure path-policy decision:

- `[defaults].managed` is a boolean and defaults to `true` for compatibility;
- each `[[rules]]` entry may set `managed = true` or `false`;
- first-match glob semantics select the effective rule;
- no config means `unmanaged`;
- invalid config or an indeterminate policy is `policy_error`;
- hooks treat `managed` and `policy_error` as deny/fail-closed states;
- missing, corrupt, binary-looking, and undecodable bytes do not change the
  path decision.

The new `uni-edit policy FILE --json` command reports the three states without
opening file content. It also reports existence, config/root paths, relative
path, and matched rule.

Any operation bound to a config must use a resolved path inside that config's
root. Parent traversal and symlink escape return `path_outside_root` before
file bytes are read or written.

Managed writes always require `expect_hash`. `--no-require-hash` remains only
for deliberate writes to unmanaged paths and cannot override project policy.

## Consequences

Positive:

- corruption and decode failures cannot make a managed path disappear;
- hooks can protect files that do not exist yet;
- post-write verification reports corrupt managed files;
- project-root confinement is enforced in the core, not only in hooks;
- read proof is a project invariant for managed writes.

Compatibility and cost:

- a wide config now manages every path, including binary-looking files;
- repositories can exclude generated/binary areas with `managed = false`;
- existing configs remain wide because omitted `managed` means `true`;
- each hook policy check currently invokes the CLI; process consolidation is
  tracked separately as audit item A19;
- new-project defaults will become narrower in Stage 2 after onboarding can
  generate explicit rules.

## Rejected alternatives

### Keep `text_like` as a prerequisite

Rejected because it is content-dependent and fails open for the exact
corruption cases the tool exists to prevent.

### Allow out-of-root paths with a warning

Rejected because warnings do not constrain the core write boundary and a
symlink can make a visually in-root path resolve elsewhere.

### Remove `--no-require-hash` globally

Rejected for compatibility with unmanaged utility usage. The enforceable
boundary is that managed policy always wins.

## References

- Audit findings A02, A03, A06, and A07
- ADR-0001 and ADR-0008 (scope behavior superseded here)
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `docs/claude-code-integration.md`
