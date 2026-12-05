# ADR-0079: Git never converts line endings in this repository

## Status

Accepted (2026-12-05) - implemented (A96)

## Context

The 2026-12-04 field audit
([findings](../findings/2026-12-04-field-session-audit-devin-kiro.md)) was
carried out on a Windows clone whose system Git configuration sets
`core.autocrlf=true`, the default choice of the Git for Windows installer.
The repository had no `.gitattributes`, so Git converted every tracked text
file to CRLF on checkout. `.uni-edit.toml` requires LF for `crates/**`,
`tests/**`, `corpus/**`, `reference/python/**` and `*.md`, so uni-edit
refused to edit its own sources on that clone until the working tree was
restored to the committed bytes with a clone-local `.git/info/attributes`.

At the time of this decision all 358 tracked text files were LF in the index
and none contained a carriage return (`git ls-files --eol`). The mismatch
came only from the host's checkout conversion.

## Decision

The repository root carries a `.gitattributes` with one rule:

```gitattributes
* -text
```

Git then converts no line ending for any path, on checkin or on checkout,
whatever `core.autocrlf` and `core.eol` say on the host. The working tree
holds exactly the committed bytes.

There are no per-pattern rules. A fixture that needs CRLF, a BOM or a legacy
encoding is committed as it is and stays as it is.

A clone that was checked out with conversion before this rule keeps its CRLF
files, and Git may list them as modified, until they are checked out again.
With no uncommitted work in the clone:

```bash
git rm --cached -r -q .
git reset --hard -q
```

`git reset --hard` discards uncommitted changes, so commit or stash them
first.

## Consequences

- A fresh clone on a host with `core.autocrlf=true` has LF working files, the
  repository's own `.uni-edit.toml` rules hold, and the repository can be
  edited through uni-edit without local Git configuration.
- A file saved with CRLF outside uni-edit is committed with CRLF; Git no
  longer normalizes it silently. `uni-edit verify --changed` reports the
  changed newline profile of an existing file and any file that breaks an LF
  rule. A new file outside the LF rules keeps the newline it was created
  with.
- Text diffs and merges are unchanged: the rule only removes end-of-line
  conversion.
- `tests/test_git_attributes.py` checks that the rule is the only one in the
  file and that, in a scratch repository with `core.autocrlf=true`, an LF file
  and a CRLF file keep their exact bytes in the object store and after a
  fresh checkout. The same test fails with an empty attributes file.

## Alternatives considered

### `* text=auto eol=lf`

Rejected. Git would rewrite a deliberately CRLF fixture to LF when it is
committed, and the stored bytes would depend on Git's text detection. This
repository exists to keep bytes as they are.

### Per-pattern rules that mirror `.uni-edit.toml`

Rejected. Two rule sets would have to be kept in step, and a path covered by
neither would fall back to the host configuration.

### Ask contributors to set `core.autocrlf=false`

Rejected. Every clone would need manual configuration, and a missed one shows
up only when uni-edit refuses an edit.

## Related decisions

- ADR-0013 (checkout-filtered Git baselines): `verify --changed` already
  compares against the baseline as Git would check it out, so this rule does
  not change its verdicts.
