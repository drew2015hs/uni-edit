# uni-edit

A byte-preserving editing layer for AI agents working in repositories that mix encodings, BOMs, and line endings.

## Language

**Managed file**:
A current or prospective text-file path inside a uni-edit-enabled project that must be created, read, and written only through the uni-edit CLI, never through an agent's native edit or direct shell write tools.
_Avoid_: Protected file, guarded file, controlled file

**uni-edit-enabled project**:
A repository that contains a `.uni-edit.toml` config at or above the file being edited; the config root defines the project boundary.
_Avoid_: Managed repo, uni-edit project

**Byte profile**:
The on-disk byte semantics of a file: encoding, BOM presence, newline style, and trailing-newline behavior.
_Avoid_: File format, encoding metadata

**Text view**:
The UTF-8 string representation of a file's contents that agents read and edit; it is a view over bytes, not the authoritative representation.
_Avoid_: File content, decoded text

**Direct shell write**:
Modifying a managed file through a Bash command, such as a redirect, in-place editor, or scripted open-for-write, instead of through uni-edit.
_Avoid_: Shell bypass, raw write, native bash edit

**Verify safety net**:
A post-tool check that detects byte-profile violations after a write has already happened and reports them back to the agent without blocking or undoing the write.
_Avoid_: Post-hook, rollback, hard verify

**Scoped verify feedback**:
A verify safety net that may scan broadly, such as all Git-changed files, but only reports issues for managed files back to the agent.
_Avoid_: Full verify dump, filtered hook output

**Plugin-bundled CLI**:
The uni-edit executable shipped inside an agent plugin installation, resolved before project-local runners or PATH lookups.
_Avoid_: Local runner, global install

**Read proof**:
Evidence that an agent read the current existing-file version before writing. In uni-edit, established by anchor text (`old`) matching disk content together with `expect_hash` from a prior `read`.
_Avoid_: Read-before-write, readFileState, session read

**Absence proof**:
The creation-time concurrency precondition established when the operating system exclusively creates a path that has no directory entry. It is not a cached observation, an empty-file hash, or permission to overwrite.
_Avoid_: Empty-file revision, placeholder proof, force create

**Hard constraint**:
A tool-level gate that blocks the wrong write path before it executes, such as a PreToolUse deny on Edit, Write, or direct shell writes.
_Avoid_: Enforcement hook, permission block

**Soft constraint**:
Session-level guidance that instructs the agent without blocking tool calls, such as skill injection at session start.
_Avoid_: Prompt rule, policy reminder

**Anchor text**:
The `old` text in a replace edit that must match file content exactly before a write proceeds.
_Avoid_: old_string, search string, find text

**Ambiguous match**:
When anchor text appears more than once and no occurrence is specified; uni-edit rejects the write rather than guessing.
_Avoid_: Multiple matches, duplicate hit

**Context expansion**:
Including surrounding lines in anchor text to achieve a unique match without line numbers or occurrence.
_Avoid_: Wider context, more lines in old

**Host permission gate**:
The agent host's Bash allowlist and security heuristics that may prompt before a shell command runs; separate from uni-edit hooks and evaluated before PreToolUse.
_Avoid_: Hook permission, uni-edit gate

**Edit spec**:
A JSON document listing the target file, expect_hash, and one or more structured edits consumed by `uni-edit apply`.
_Avoid_: Patch file, diff spec

**Spec staging**:
Writing an edit spec to a temporary path before invoking `uni-edit apply`; this is a fallback when the preferred `apply -` stdin path cannot be used.
_Avoid_: Temp file workaround, spec file

**Compound Bash invocation**:
A single Bash tool call that chains multiple shell steps, such as spec staging and `uni-edit apply`, in one command string.
_Avoid_: Shell script chain, one-liner pipeline

**Constrained write allowance**:
A host permission rule that auto-approves uni-edit Bash subcommands; it skips per-call prompts but still grants file-write capability. Existing paths use revision checks, while creation uses exclusive absence and complete-candidate verification.
_Avoid_: Read-only whitelist, safe list
