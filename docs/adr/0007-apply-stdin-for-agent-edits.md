# Apply edit spec from stdin

## Status

Accepted (2026-06-19)

## Context

Grill session F2: Claude Code flags compound Bash such as `cat > /tmp/spec <<'EOF' ... uni-edit apply` with "brace with quote character (expansion obfuscation)". Layered allowlist (ADR-0006) auto-approves `Bash(uni-edit apply *)` only when the command is a single uni-edit invocation, not when prefixed with `cat` or heredoc staging.

## Decision

Add `uni-edit apply -` to read the JSON edit spec from stdin. Document as the preferred multi-edit path in `skills/using-uni-edit/SKILL.md`.

## Consequences

- Agents can run one allowlist-friendly Bash per multi-edit apply.
- File-path `uni-edit apply SPEC.json` remains supported.
- ADR-0004 guidance to prefer Bash `printf` for `/tmp` specs is superseded for apply by stdin-first; Write `/tmp` + separate apply is the file fallback.
- **Closes F3** (spec staging for multi-edit `apply`): no further CLI work unless MCP (ADR-0002) supersedes Bash entirely.

## References

- 2026-06-19 agent-workflow friction findings (F2, F3, F10); the file was removed before publication (ADR-0023 amendment)
- ADR-0006 (layered allowlist)
- `src/uni_edit/cli.py`, `src/uni_edit/core.py` (`apply_spec_text`)