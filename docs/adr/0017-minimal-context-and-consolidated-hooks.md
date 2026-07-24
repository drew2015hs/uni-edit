# ADR-0017: Minimize always-on context and consolidate hook decisions

## Status

Accepted (2026-07-23)

## Context

The plugin injected the complete `using-uni-edit` skill at every SessionStart.
That output was 13,325 bytes, roughly 3,000 model tokens, even though plugin
metadata already makes the skill discoverable. Most edits need only the
managed-file prohibition and the two-call workflow from ADR-0016.

The three Pre/PostToolUse entry scripts also decomposed one decision into
several shell command substitutions. A managed operation could start multiple
Python interpreters and CLI subprocesses just to parse input, resolve policy,
and emit one result. This added latency and enlarged the failure surface.

Two related integration defects made the apparent guarantees stronger than the
evidence:

- Claude E2E deny scenarios reset their fixture before checking whether the
  attempted write changed it;
- the Windows runner returned success when no Bash executable was available.

## Decision

SessionStart injects only a compact policy summary:

- native and direct-shell writes are forbidden for managed files;
- the normal path is focused `read --agent`, then self-verifying
  `replace`/`apply --agent` with the returned revision;
- the full `using-uni-edit` skill is loaded on demand for setup, quoting,
  complex anchors, risks, or troubleshooting.

The emitted SessionStart payload has a regression budget below 1,000 bytes.
At this decision's acceptance, the Claude-shaped payload was 586 bytes.
ADR-0033 later replaced the literal with a 662-byte shared adapter source while
retaining the sub-1KB emitted-context budget.

Each Pre/PostToolUse entry script reads standard input with a Bash builtin and
invokes exactly one embedded Python decision. That process performs parsing,
classification, policy resolution, verification, and response emission.
Policy and verification call the bundled `uni_edit.core` API directly when it
can be imported. The CLI subprocess remains a compatibility fallback when the
bundle is unavailable.

Successful hooks remain silent apart from `{}`. Structured CLI errors and hook
errors or denials include one concise `next_action`; successful CLI responses
do not. ASCII is treated as a safe UTF-8-compatible agent profile and does not
produce a risk flag.

The Windows runner returns a visible nonzero failure if Git Bash cannot be
found. It must not claim enforcement that did not run. Structured adapter
capability reporting belongs to the S2.3 doctor command.

Claude E2E deny assertions inspect the actual fixture after the attempted tool
call and stop immediately if bytes changed. The successful workflow scenario
requires both `read --agent` and `replace`/`apply --agent`; an explicit verify
command is not required because writes verify internally under ADR-0016.

## Consequences

Positive:

- SessionStart shrinks by 95.6%, from 13,325 to 586 bytes;
- routine sessions no longer pay for the detailed skill until they need it;
- each entry hook has one Python startup and normally no CLI subprocess;
- success output stays minimal while failure output tells the agent what to do;
- E2E evidence can no longer hide a write by restoring the fixture;
- Windows hook failure is visible instead of silently weakening enforcement.

Costs and limits:

- `hooks/lib.sh` still embeds Python and remains a compatibility adapter;
- direct core imports couple the hook bundle to the shipped Python package;
- CLI fallback may still start a subprocess when the bundled package is absent;
- Git Bash remains required for Windows hook enforcement;
- doctor capability reporting is deferred to S2.3, so audit item A29 remains
  `in_progress`.

## Rejected alternatives

### Keep injecting the complete skill

Rejected because the common path needs only a few policy sentences and plugin
skill discovery already provides an on-demand detailed surface.

### Keep several small helper invocations

Rejected because process boundaries do not add a trust boundary here; all
helpers consume the same hook payload and bundled implementation.

### Add `next_action` to successful responses

Rejected because success already has a terminal signal and extra instructions
would recreate the context noise this stage removes.

### Silently allow Windows when Bash is missing

Rejected because a successful exit would falsely imply that guardrails ran.

## References

- Audit findings A16, A19, A28, and A29
- ADR-0015
- ADR-0016
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `tests/test_hooks.py`
- `tests/e2e_claude_lib.py`
