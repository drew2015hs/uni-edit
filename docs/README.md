# Documentation map

This directory separates current product truth from historical evidence.

| Document class | Authority and lifecycle |
|---|---|
| [Active audit register and roadmap](findings/2026-07-23-deep-audit-and-roadmap.md) | The only canonical source for issue priority, status, acceptance evidence, and open work. |
| [Implementation plan](implementation-plan.md) | An execution mirror of scheduled roadmap steps; it must not create an independent backlog. |
| [Rust full-core product roadmap](rust-full-core-roadmap.md) | The scope, dependency, test, cutover, and per-stage acceptance reference for ADR-0039; live A48-A55 status remains in the active register. |
| [Windows native hardening roadmap](windows-hardening-roadmap.md) | The active A56-A63 dependency order, platform-isolation guardrails, acceptance evidence, and commit boundaries for ADR-0052/ADR-0053. |
| [Agent ergonomics and typed editing roadmap](agent-ergonomics-roadmap.md) | A prioritized proposal that first separates Rust product ownership from the Python reference, then adds typed transport, proof/token ergonomics, transactional same-file edits, deterministic quick replace, strict patch resolution, and explicit ambiguity selection; E0–E6 are landed (ADR-0060/A71–A75 destination E4.0–E4.4; ADR-0061/A76 E5 policy-gated quick replace; ADR-0062/A77 E6.0–E6.1 bounded patch resolve-only plus same-snapshot resolve→preview/commit), E7.0–E7.1 (A78) landed under ADR-0063 for revision-bound candidate tokens plus exact narrowing and TxEdit, completing destination E7; A79 landed under ADR-0064 as the F01–F15 hardening and conformance repair round (snapshot-span replacement, mapped successor scopes, revision-bound transactional edits, full-strictness patch compilation, pre-write typed result budget, four-target certification); residual backlog remains A30/S3.2 only; A80 then landed under ADR-0065 as the standalone ergonomics repair: config-less create root cause, shared replace-error location context, surface-split next_action, one-line typed content summaries with UNI_EDIT_TYPED_LEGACY_TEXT, and lean resolve_patch previews, with E8 candidates filed for discussion. |
| [Architecture](architecture.md) and [Claude Code integration](claude-code-integration.md) | Current design and operator guidance. Historical rollout sections are labelled and do not own status. |
| [ADRs](adr/) | Durable decisions. Every ADR has an explicit status and records an outcome, amendment, or superseding ADR when later work changes its scheduling or defaults. |
| Dated [findings](findings/) other than the active register | Archived historical evidence. Time-bound "open", "next", and phase language is context, not current work. |

The root [README](../README.md) is the user-facing product entry point; its
Chinese edition is [README.zh-CN.md](../README.zh-CN.md) (ADR-0082).
`CONTEXT.md` defines shared terminology, while repository and adapter policy
files define agent behavior.

Session checkpoints, guidance backups, and two dated findings were removed
before publication. The amendment to ADR-0023 lists them; the ADRs that drew on
them cite finding numbers and placeholder consumer and session names.

## Update rules

1. Add or change issue status only in the active register.
2. Mirror an approved execution step in the implementation plan.
3. Record material decisions in a new ADR or an explicit amendment/outcome.
4. Never revive an archived findings file as a backlog.
5. Run `python scripts/docs_checks.py` before committing documentation changes.

The checker enforces ADR numbering/status/references, lifecycle markers, local
Markdown links, the canonical open-issue set, S3.0 execution status, and known
stale active wording. Generated dependency/build trees are excluded from
document discovery.
