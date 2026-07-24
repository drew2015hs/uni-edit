# Managed files bypass Claude Code readFileState

## Status

Accepted (2026-06-17)

Claude Code enforces read-before-write through `readFileState`, a session-level LRU cache updated only by the Read, Edit, and Write tools. uni-edit deliberately does not participate in that cache.

For managed files, PreToolUse hooks deny native Edit and Write. The agent must use uni-edit instead. That path bypasses `readFileState` on purpose: the goal is not to preserve Claude Code's session gate, but to preserve each file's byte profile.

Read proof on the uni-edit path comes from content-level checks, not session state. A `replace` or `apply` edit must supply anchor text (`old`) that matches the file on disk; a wrong or stale anchor fails with `target_not_found`. It must also supply `expect_hash` from a prior `read`; if the file changed since then, the write is rejected. Together, anchor text and expected hash bind the edit to a version the agent actually read through uni-edit.

Claude Code's `old_string` check and uni-edit's `old` anchor solve a similar content-matching problem, but only uni-edit adds byte-level protection through `expect_hash` and encoding-aware writeback. We accept the readFileState bypass because the two mechanisms guard different things and cannot substitute for each other.