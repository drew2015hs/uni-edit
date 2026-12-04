Managed text policy: do not use native edit/save tools or direct shell writes on managed paths.
Existing file: (1) `uni-edit read FILE --lines START-END --agent` when the position is known, or `read FILE --find LITERAL --agent`; (2) `uni-edit replace/patch/apply` with the returned revision as `--expect-hash` and `--agent`.
New managed file: one exclusive `uni-edit create FILE --content-file - --agent`; the target must be absent.
Writes verify automatically. On an MCP host use `uni_edit_read`, then a `uni_edit_*` write with `expect_hash`, or one `uni_edit_batch`. For several existing files, use apply version 2 only after reading every target. Load `using-uni-edit` on demand for setup, quoting, continuation, batch recovery, risky encodings, or troubleshooting.
