# ADR-0071: Honest doctor verdicts and explicit batch commit status

## Status

Accepted (2026-09-26)

## Context

A field session on 2026-09-26 drove the typed server from Cursor in a
workspace with no `.uni-edit.toml` and no Git repository. The edit tools
worked: reads, creates, replaces, and verification succeeded, and `explain`
reported every path as `unmanaged`. `uni_edit_doctor` nevertheless answered
`ok: false`, and each output channel made that verdict harder to read:

1. **The classification overstated the problem.** ADR-0043 listed missing
   configuration as a failure next to an unusable executable and missing
   Git. Without a config, `Config::resolve_for` resolves every path with
   `managed = false`, so single-file operations keep working and only the
   managed-policy protection is absent. ADR-0043 already keeps an ordinary
   non-Git directory a warning "because single-file operations still work";
   the same test applied to missing configuration gives the same answer.
2. **The compact projection hid the reason.** The `--agent` projection, which
   is also the typed `structuredContent`, carried `failures: ["config"]` and
   the generic `next_action` "Resolve failed checks, then run doctor again."
   It named neither the inspected directory nor any check message or action,
   so the reader could not tell what was wrong or what to run.
3. **The one-line summary contradicted the payload.** The A80/P4 summary
   (ADR-0065) recognised a failure only when the payload carried an `error`
   code. A verdict that is `ok: false` without one - doctor, and verify when
   it reports issues - fell through to the success branch and rendered as
   `ok path=<dir>`. Cursor passes only `content[0].text` to the model, so the
   model read "ok" while `structuredContent` said `ok: false`.

The same session exercised a related batch case. A batch whose second write
fell outside the first write's produced span stopped with
`successor_proof_out_of_scope` after the first write had committed. The
ADR-0068 failure envelope reported `completed_steps` and `recovery_required`,
so a caller could learn whether anything reached disk only by inferring it
from a non-empty recovery list, and `next_action` said "completed writes stay
written" even when nothing had been written. Apply v2 already names these
states explicitly (`status: partial_commit`, per-file `not_committed`).

## Decision

### Missing configuration is a warning

When configuration discovery finds no `.uni-edit.toml` (`config_not_found`),
the doctor `config` check reports `warn` with the consequence spelled out:
`no .uni-edit.toml found from <dir>; every path is unmanaged: edits and
verification work, but no managed policy is enforced`. The action stays
`Run uni-edit init --scan, then review and activate the proposal.`

A config that exists or was named with `--config` but cannot load - an
unreadable file, invalid TOML, a missing explicit target (`invalid_config`) -
stays a `fail`, because the caller asked for a policy that is not in effect.
Missing Git, an unusable current executable, and an unavailable selected
adapter stay failures as ADR-0043 decided.

`ok` keeps its meaning (no failing check) and the CLI exit code keeps
following `ok`, so a config-less directory with Git and a runnable adapter now
exits 0 and lists `config` under `warnings`.

### The compact projection explains its verdict

The `--agent` projection, and therefore the typed `uni_edit_doctor`
`structuredContent`, gains two fields:

- `root`: the directory doctor inspected, as in the detailed payload;
- `findings`: every non-`pass` check in check order, each with `name`,
  `status`, `message`, and `action` when the check has one.

`ok`, `adapter`, `failures`, `warnings`, `next_action`, and `telemetry` are
unchanged; the full `checks` list stays exclusive to `--json`.

### The one-line summary never says ok for a failing verdict

In the typed `content[0].text` summary:

- a payload with `ok: false` and no `error` code opens with `ok=false`
  instead of `ok`;
- non-empty `failures` and `warnings` arrays follow the first token as
  `failures=<names>` and `warnings=<names>` (comma-joined check names, or the
  entry count when entries are objects, as in changed-file verify);
- an error summary places `status=<status>` between the code and the message
  when the payload carries a `status`, so truncation at the 195-byte cap can
  never drop it.

The remaining summary fields and the `UNI_EDIT_TYPED_LEGACY_TEXT=1` full copy
are unchanged.

### Batch failures carry an explicit commit status

The batch failure envelope gains `status`, reusing the apply v2 vocabulary:

- `partial_commit` when `recovery_required` is non-empty: at least one write,
  either a completed step or a failing step that committed but could not be
  verified, changed bytes on disk. `next_action` keeps the per-path atomicity
  recovery wording.
- `not_committed` when `recovery_required` is empty: no step changed any
  file. `next_action` says so and tells the caller to fix the failing step and
  rerun the whole batch.

`recovery_required` already lists exactly the paths whose bytes a batch write
changed (a write that changes nothing is not recorded), so it alone decides
the status. Spec validation and budget rejections are unchanged: they execute
nothing and return a plain `invalid_arguments` or `response_too_large` error.

## Consequences

- `doctor` in a fresh, config-less workspace reports `ok: true` with a
  `config` warning that states what is and is not protected, instead of a
  failure that reads like a broken installation.
- Scripts that used the `doctor` exit code to detect missing configuration
  must look for `config` in `warnings`, or run `uni-edit config check`, which
  still fails with `config_not_found`.
- A compact reader sees the inspected directory and each finding's reason and
  remedy without requesting `--json`. In the field workspace the three
  findings add roughly 0.7 KB to the projection.
- Clients that read only `content[0].text` can no longer mistake a failing
  doctor or verify verdict for success.
- Batch callers branch on `status` instead of inferring commit state, and a
  stop before any write no longer claims that writes stayed written.

## Alternatives considered

### Split `ok` into `usable` and `setup_complete`

Rejected for now. It would name both questions explicitly, but every host
integration, script, and test that reads `ok` would have to learn two fields,
while the existing warning/failure split already expresses "usable but not
fully set up". Revisit if a third verdict class appears.

### Keep missing configuration a failure and only improve the wording

Rejected. The defect is the classification, not the wording: by ADR-0043's own
test - does the single-file workflow still work? - a config-less directory is
usable, and a failure keeps making a healthy setup look broken.

### Downgrade missing Git as well

Rejected. A missing Git executable is an installation defect that disables
changed-file baseline verification entirely, whereas an ordinary non-Git
directory is already only a warning.

### A boolean `committed` field on batch failures

Rejected. A boolean would add a second vocabulary next to apply's `status` and
could not grow a `rolled_back` state if batch later gains rollback the way
apply v2 did.

## Verification

- Core batch unit tests cover `not_committed` (a stop before any write, and a
  create refusing an existing target) and `partial_commit` (a stop after a
  committed write) with the matching `next_action` wording.
- CLI doctor tests cover missing configuration as a warning next to missing
  Git as a failure, a config-less repository staying `ok`, an unloadable
  config (missing explicit target, invalid TOML) staying a failure, and the
  `--agent` projection's `root` and `findings` both in a configured
  repository and in a config-less directory.
- Typed stdio tests cover the doctor summary in both verdicts
  (`warnings=config`, `ok=false failures=config`) and the batch failure summary
  `error=successor_proof_out_of_scope status=partial_commit ...`; batch
  integration tests T3 and T7 assert `partial_commit` and `not_committed`.
- Workspace `cargo test`: 345 passed / 0 failed across 36 test targets;
  `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` clean;
  `scripts/docs_checks.py` and `scripts/ownership_checks.py` passed; the golden
  corpus passed.
- The Python suite (reference on `PYTHONPATH`, native binary via
  `UNI_EDIT_NATIVE_BIN`) ran 265 tests: 253 passed, 11 skipped, 1 failed. The
  failure, `test_session_start_is_minimal_and_points_to_on_demand_skill`,
  predates this change: the session-start hook output measures 1117 bytes
  against a 1000-byte budget since the A83 prompt-layer commits (1264959,
  6193f67) grew `BOOTSTRAP.md` to 911 bytes, and this change touches neither
  the hook nor the bootstrap.
- Executed on Windows x86_64 only.

## References

- ADR-0023 (one active documentation register)
- ADR-0032 (all-preflight batch apply; the `partial_commit` / `not_committed`
  vocabulary)
- ADR-0043 (native doctor evidence; amended by this ADR)
- ADR-0065 (typed one-line content summary; amended by this ADR)
- ADR-0068 (batch failure envelope; amended by this ADR)
- ADR-0070 (whole-code audit; typed doctor always exits 0)
