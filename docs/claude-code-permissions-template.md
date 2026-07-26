# Claude Code permissions template

Copy-paste templates for layered uni-edit allowlists. See [ADR-0006](adr/0006-layered-claude-code-allowlist.md).

## Principle

| Scope | File | uni-edit subcommands | Other tools |
|-------|------|---------------------|-------------|
| Global | `~/.claude/settings.json` | `inspect`, `read`, `verify` | — |
| Project | `.claude/settings.local.json` | `create`, `replace`, `patch`, `apply` | project-specific (see below) |

- Do **not** use `bypassPermissions`.
- Do **not** globally allow `create` / `replace` / `patch` / `apply`; all are write capabilities.
- Patterns use `Bash(uni-edit *)` and `Bash(./uni-edit *)` on PATH — never hardcode `uni_edit_tool` paths.

## Global template

Merge into `~/.claude/settings.json` → `permissions.allow`:

```json
[
  "Bash(uni-edit inspect *)",
  "Bash(uni-edit read *)",
  "Bash(uni-edit verify *)",
  "Bash(./uni-edit inspect *)",
  "Bash(./uni-edit read *)",
  "Bash(./uni-edit verify *)"
]
```

Read-heavy uni-edit work stays quiet across all repositories.

## Project template (userscript / JS consumer)

Create `.claude/settings.local.json` in the consumer repo root:

```json
{
  "permissions": {
    "allow": [
      "Bash(uni-edit create *)",
      "Bash(uni-edit replace *)",
      "Bash(uni-edit patch *)",
      "Bash(uni-edit apply *)",
      "Bash(./uni-edit create *)",
      "Bash(./uni-edit replace *)",
      "Bash(./uni-edit patch *)",
      "Bash(./uni-edit apply *)",
      "Bash(node --check *)",
      "Bash(git status*)",
      "Bash(git diff*)",
      "Bash(git add *)",
      "Bash(git commit *)",
      "Bash(git push *)",
      "Bash(rg *)",
      "Write(/tmp/*)"
    ]
  }
}
```

### Entry notes

| Pattern | Purpose |
|---------|---------|
| `uni-edit create/replace/patch/apply` | Constrained writes via uni-edit CLI |
| `./uni-edit create/replace/patch/apply` | Thin wrapper in consumer repo (see F6) |
| `node --check *` | Syntax check before commit; read-only |
| `git *` | Version control for agent-driven commits |
| `rg *` | Search without python pipes |
| `Write(/tmp/*)` | Staging fragments, patches, or edit specs when stdin is not used |

Ship in the consumer repo (repo root):

- **`.uni-edit.toml`** — copy [`consumer-uni-edit.toml`](consumer-uni-edit.toml); hooks block native Edit/Write on managed text (ADR-0008).
- **`./uni-edit`** — wrapper to PATH `uni-edit` or local install.

## Setup checklist

1. Run the matching native archive's `install.sh` / `install.ps1` and put its `bin` directory on PATH.
2. Add global allowlist (read-only subcommands).
3. Copy [`consumer-uni-edit.toml`](consumer-uni-edit.toml) to `.uni-edit.toml` in the consumer repo.
4. Copy project template into `.claude/settings.local.json`.
5. Optionally add a `./uni-edit` wrapper that delegates only to the native PATH command.
6. Prefer `uni-edit patch FILE -` for known-position edits and `uni-edit apply -`
   for structured edits. Both accept one quoted heredoc (for example,
   `<<'PATCH'`) without temporary files, repeated path fields, or compound Bash
   permission prompts. The guard rejects unquoted heredocs because shell
   expansion can change their content.
   For a new file, use `uni-edit create FILE --content-file -` directly instead
   of granting native Write permission for a placeholder.
7. Split validation and git steps into separate Bash calls (see below).

## Chained commands (F15)

Allowlist patterns match **one command shape** per Bash invocation. A single line such as `node --check file.js && git add ... && git commit ... && git push` often fails to match `Bash(node --check *)` or `Bash(git commit *)`.

**Agent rule**: run `node --check`, then `git add`/`git commit`, then `git push` as separate Bash calls. See SKILL **Git and validation chains**.

Broader chain-matching patterns were evaluated and **not** added; split Bash remains the supported pattern (F15/F18, 2026-06-19).

## Still open (not in this template)

- **F1 / F18**: bash-guard tightening for `uni-edit ... &&` compound commands.

## Reference consumer

`consumer-repo-a` — first consumer wired (2026-06-19): `.uni-edit.toml`, `./uni-edit`, `.claude/settings.local.json`.