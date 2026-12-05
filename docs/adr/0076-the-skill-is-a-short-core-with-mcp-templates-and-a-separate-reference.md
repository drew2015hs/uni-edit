# ADR-0076: The skill is a short core with MCP templates and a separate reference

## Status

Accepted (2026-12-05) - implemented (A93)

## Context

The 2026-12-04 field audit
([findings](../findings/2026-12-04-field-session-audit-devin-kiro.md))
found that the `using-uni-edit` skill did not reach, or did not help, agents
on MCP hosts:

- At 21,717 bytes it was returned as a pointer by one host, whose agent
  then spent five requests and about four minutes searching it for the
  batch argument format.
- It had no MCP call example and never mentioned `revision_of`. Every
  example was a CLI command for a shell-only agent.
- Its decision table sent "several related edits in one file" to a batch
  with several write steps, the shape that failed in the field before
  ADR-0072.
- It did not say that reading code with ordinary read-only tools is fine.
  Agents that found uni-edit reads inconvenient abandoned the tool for
  writes as well.

## Decision

`skills/using-uni-edit/` is split in two:

- `SKILL.md` is the core, 6,433 bytes: five rules, a table that picks the
  edit for both MCP and CLI, one copyable call for every MCP edit tool, the
  CLI commands, and what to do when something looks wrong. It states that
  reading for understanding may use any read-only tool and that only writes,
  and the read that supplies the revision, must be uni-edit.
- `REFERENCE.md` holds the detail that used to make the skill long - CLI
  resolution, repository setup, newline policies, shell quoting, patch and
  apply rules, multi-file recovery - plus new sections on result modes, host
  limits, batch semantics, and optional credentials. It ships in the native
  archive beside the skill.

`BOOTSTRAP.md` keeps its byte budget (769 bytes) and now tells MCP hosts to
read and then write with `expect_hash`, or use one batch.
`skills/uni-edit-setup` gains the result-channel step: which `env` entry a
host needs, when to remove `UNI_EDIT_TYPED_LEGACY_TEXT`, and how to confirm
the result with `uni_edit_doctor`. `AGENTS.md`, the Claude Code integration
guide and the ergonomics roadmap describe the current batch and result
behavior.

The same workflow is also carried by the server instructions (ADR-0075), so
a host that loads no skill still has it.

## Consequences

- The core skill is under 7 KB, less than a third of its former size. The
  size at which the audited host stops inlining a skill was not measured.
  After its installed copy was refreshed on 2026-12-05, that host returned
  the 6,433-byte core inline instead of a pointer
  ([host confirmation](../findings/2026-12-04-field-session-audit-devin-kiro.md#host-confirmation-2026-12-05)).
- Skill text is not enforced by a test beyond the files' presence and the
  bootstrap byte budget; its accuracy depends on review when the tool
  surface changes.
- Copies of the skill that were placed in a host's own skill directory are
  not updated by this change, and reinstalling the archive refreshes only
  `<prefix>/share/uni-edit/skills`. Copy the files from there into the host
  directory again.
