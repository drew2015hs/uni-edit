# ADR-0015: Treat the Bash hook as a strict bypass guard, not a shell sandbox

## Status

Accepted (2026-07-23)

## Context

The Claude Bash hook originally used substring-style write detection and
allowed a command whenever it contained `uni-edit`. That created two distinct
failure modes:

- unrelated shell segments could write a managed path after an allowed
  `uni-edit` command;
- common writers such as `cp`, `truncate`, `dd`, script APIs, redirects, and
  substitutions were either missed or classified without considering their
  destination.

At the same time, the hook receives a shell command string rather than a
trusted shell AST. Claiming complete shell interpretation or an unbypassable
security boundary would be false.

## Decision

The Bash hook is a defense-in-depth guardrail with a strict `uni-edit` bypass:

1. Tokenize with quote awareness and split common shell control operators,
   including `;`, `&&`, `||`, pipelines, background operators, newlines, and
   grouping punctuation.
2. Recognize `uni-edit` only in executable position and only for the allowed
   policy, inspection, read, write, and verification subcommands.
3. If any executable segment invokes `uni-edit`, require every executable
   segment to be an allowed `uni-edit` operation. Deny mixed commands, output
   redirections, and command/process substitutions. Preserve safe stdin
   heredocs for `uni-edit apply`.
4. Detect destinations for common file utilities and redirects instead of
   treating every operand as a write. This allows a managed source to be copied
   to an unmanaged destination while denying writes into managed scope.
5. Cover common direct writers: copy/move/install, truncate/touch/remove/link,
   `dd of=`, inplace text tools, download output, Python/Node/Ruby file APIs,
   nested shell commands, and command/process/backtick substitutions.
6. Keep post-tool Git/profile verification as an independent safety layer.

The hook fails closed when path policy cannot classify a potential target.

## Security boundary

This decision does not turn the hook into a shell parser, process sandbox, or
boundary against a malicious user. Aliases, functions, arbitrary scripts and
interpreters, dynamic expansions, shell-dialect differences, and indirect
side effects can evade heuristic classification.

Deployments must combine the hook with least-privilege tool permissions, the
core candidate preflight and optimistic comparison, and post-write/Git
verification. Hook approval alone is not evidence that an untrusted command is
safe.

## Consequences

Positive:

- mentioning `uni-edit` can no longer whitelist an unrelated writer;
- common separators, redirects, substitutions, utilities, and script-write
  shapes have a regression matrix;
- destination-aware checks reduce false positives for read/source operands;
- the supported security claim now matches what the hook can actually prove.

Costs and limits:

- lexical classification is more complex and remains heuristic;
- new shell write idioms require explicit regression cases;
- some safe but unusual compound commands may be denied and need to be split;
- one hook invocation still starts multiple helper processes; process
  consolidation remains Stage 2 work.

## Rejected alternatives

### Allow any command containing `uni-edit`

Rejected because it creates a trivial mixed-command bypass.

### Deny every Bash command in a managed repository

Rejected because it would block normal inspection, testing, and source-to-
unmanaged copy workflows.

### Depend only on post-write verification

Rejected because detection after mutation cannot guarantee prevention or
automatic recovery.

### Implement a complete shell parser inside the hook

Rejected for this stage because shell evaluation depends on dialect, runtime
environment, functions, aliases, and external programs. A parser would still
not be a process sandbox and would encourage an unsafe security claim.

## References

- Audit findings A04 and A05
- ADR-0005
- ADR-0014
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `docs/claude-code-integration.md`
