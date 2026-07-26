# ADR-0037: Rust parallel core v1 covers the read-only surface

## Status

Accepted (2026-07-25; amended by ADR-0038 on 2026-07-26)

## Context

ADR-0034 Stage C requires a Rust core that runs beside the Python core,
with Python remaining the reference implementation and differential
oracle. The recorded corpus (ADR-0036) freezes the CLI JSON contract, so
any second core is testable purely over subprocess boundaries.

Porting the whole command surface at once would put byte-writing paths in
play before any differential evidence exists. The highest-value and most
regression-prone contract area is the read path: the exact compact
envelope meter decides pagination byte-for-byte, `uec2` continuation
tokens embed a canonical-JSON policy fingerprint, and `read --find`
returns bounded context with deterministic error classes.

## Decision

`rust-core/` hosts a parallel binary `uni-edit-rs` built from serde_json
(`preserve_order`), toml, encoding_rs, sha2, and base64, with a small
explicit argument parser instead of a CLI framework because error text
must match the Python argparse-flavoured contract anyway.

Version 1 implements only the read-only surface: `read` in plain, `--json`
and `--agent` forms with `--lines`, `--find`, and `--continue`; `inspect`;
`config check`; and `policy`. Fidelity requirements are strict: identical
compact-envelope byte lengths so pagination decisions match, byte-identical
continuation tokens (canonical payload JSON plus the read policy
fingerprint), and identical error codes, messages, and `next_action`
strings.

The differential gate is explicit, not fuzzy: `corpus/runner.py --only` is
repeatable, and `tests/test_corpus.py` now enumerates 27 covered cases in
`RUST_READ_ONLY_CASES`. ADR-0038 makes the gate mandatory in a pinned
Linux/macOS/Windows Rust job; a missing binary/toolchain is a gate failure,
not a permitted skip, on that release path.

Write commands (`create`, `replace`, `patch`, `apply`, `verify`, `diff`,
`init`, `explain`) stay Python-only until each lands as its own recorded
increment that passes the corresponding corpus slice. Retiring the Python
core remains out of scope and would need a separate ADR per ADR-0034.

## Consequences

- The contract-critical read semantics now have two independent
  implementations kept equal by the frozen corpus, which is direct
  evidence that the contract documents real behavior.
- The Rust core can be extended command-by-command with a per-command
  differential gate instead of a risky big-bang port.
- Until the write surface lands, distributing the Rust binary alone is
  not useful; it exists as migration scaffolding under test.

## Alternatives considered

- Port the full surface in one stage: rejected; write paths carry byte
  corruption risk and would ship without incremental differential
  evidence.
- Depend on a CLI framework such as clap: rejected; the contract fixes
  argparse-style message text, so a framework saves nothing.
- Select Rust-covered cases by name pattern in the runner: rejected; an
  explicit case list in the test is auditable and cannot silently grow.

## References

- ADR-0034 (three-stage roadmap, dual-core coexistence)
- ADR-0035 (token estimate used by the envelope meter)
- ADR-0036 (recorded golden corpus and matching rules)
- ADR-0038 (strict GBK parity and mandatory Rust release gates)
