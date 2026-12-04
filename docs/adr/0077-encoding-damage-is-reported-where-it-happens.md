# ADR-0077: Encoding damage is reported where it happens

## Status

Accepted (2026-12-05) - implemented (A94)

## Context

The 2026-12-04 field audit
([findings](../findings/2026-12-04-field-session-audit-devin-kiro.md))
found that both real corruption incidents in the consumer repository
happened outside uni-edit, and that uni-edit then said nothing useful:

- The repository had no `.uni-edit.toml`. `verify --changed` skipped every
  changed file as unmanaged and answered `ok: true`.
- A file saved once through the wrong encoding is valid UTF-8 full of
  U+FFFD. Reads returned it without any signal; one agent spent about forty
  minutes outside the tool working out what had happened.
- A GBK file with UTF-8 text written into it failed with
  `encoding_detection_failed` and no location.
- One host (Devin) has no adapter, and the hook core recognized only Claude
  Code's tool names.

## Decision

### `verify --changed` checks unmanaged files for encoding damage

For a changed file that no rule manages, and that is not pure ASCII, the
Git baseline is compared with the current bytes. The file is reported as a
failure (`error: unmanaged_encoding_damage`, `managed: false`) when:

- it no longer decodes although the baseline did;
- its encoding changed between two non-ASCII encodings (GBK to UTF-8, for
  example); ASCII gaining or losing non-ASCII text is not a flip;
- replacement characters appeared since the baseline.

Files without such damage are still counted in `skipped_unmanaged`.
`--all-files` keeps its meaning (full profile comparison). When nothing was
managed and nothing failed, the result carries a `note` saying that only
encoding damage was checked.

### Reads flag replacement characters

`FileProfile` counts U+FFFD in the decoded text and `profile_risk_flags`
adds `replacement_characters`. The count is not part of the serialized
profile, so existing `--json` output is unchanged.

### An undecodable file says where

On `decode_failed` and `encoding_detection_failed` the typed surface adds
`undecodable_lines` - for UTF-8 and GBK, how many lines fail and the first
one - and, when at most a tenth of the lines fail for one of them, a `hint`
such as "decodes as gbk except 1 line(s) (first: line 4012)". The CLI
output is unchanged; it is frozen by the golden corpus.

### The hook core accepts Devin's tool names

PostToolUse verification treats `edit` / `write` like `Edit` / `Write` and
`exec` like `Bash`; the input fields are the same. A PreToolUse denial
carries the top-level `decision: "block"` that Devin documents, with a short
reason, next to Claude Code's `hookSpecificOutput.permissionDecision`. The
integration guide gives the `.devin/hooks.v1.json` wiring.

## Consequences

- In the audit's reproduction (no configuration; one lossy re-save, one
  UTF-8 append to a GBK file, one clean transcode, one ASCII file gaining
  Chinese text) `verify --changed` now fails the first three and stays quiet
  on the fourth.
- A deliberate conversion of an unmanaged file between two non-ASCII
  encodings is reported as a failure; committing it is the user's decision.
- The damage check reads one Git baseline per changed non-ASCII unmanaged
  file.
- The Devin wiring has not been exercised in a live Devin session, and
  there is no `doctor --adapter devin` entry: adding one needs the same
  entry in the reference diagnostics that the adapter tests compare
  against. Devin's `apply_patch` tool is not guarded.
- The Python reference does not implement the damage check or the new risk
  flag; no corpus case exercises them.
