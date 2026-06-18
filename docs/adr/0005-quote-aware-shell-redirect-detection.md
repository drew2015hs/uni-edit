# Quote-aware detection for shell-level redirect patterns

The `pre-tool-bash-guard` hook uses regex heuristics to detect direct shell writes to managed files. In its original form, any `>` character in the Bash command string was treated as a redirect operator. This caused false positives when a quoted string contained `>` — most notably in `git commit -m "Co-Authored-By: ... <noreply@anthropic.com>"`, where the angle brackets were misread as shell redirects.

We decided to make the detector **quote-aware**, but only for shell-level redirect patterns (`>`, `>>`, `tee`). Code-level write calls such as `sed -i`, `perl -pi`, `open(...,'w')`, and `.write*(...)` remain matched inside quoted strings, because in those cases the quoted text is often the actual code that will perform the write. Quote-awareness covers single quotes (`'...'`), double quotes (`"..."`), and backslash escapes (`\>`). We rejected a full shell parser because the added complexity and dependency cost outweigh the gain for Phase 1.5 workflow-noise fixes.

## Considered Options

1. **Whitelist `git commit`**: Too narrow; the same bug would reappear for any command with `>` in a quoted argument.
2. **Apply quote-awareness to all patterns**: Would miss `python -c 'open("managed.txt","w")...'` and similar code-in-string writes.
3. **Use a real shell parser**: Most accurate, but introduces a dependency and parsing overhead for a guard that must run on every Bash tool call.

## Consequences

- `git commit -m`, `echo "x > y"`, and similar commands no longer trigger false denies.
- Redirects outside quotes (`echo x > managed.txt`) are still caught.
- Code-level writes inside strings are still caught, preserving the original safety net for `python -c`, `perl -e`, etc.
