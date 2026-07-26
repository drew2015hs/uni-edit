# ADR-0034: Fix ergonomics, freeze a language-agnostic fixture corpus, then build a parallel Rust core

## Status

Accepted (2026-07-26; Stage A/B and the read-only Stage C increment are
implemented; long-term default disposition amended by ADR-0039)

## Context

The 2026-07-25 usability review
(`docs/findings/2026-07-25-usability-review.md`) confirmed that the two-call
workflow and structured error recovery work well, and identified bounded
ergonomic findings (G1-G4), led by a roughly 4x-conservative agent read token
estimate that forces 33 continuation calls for a 184 KB ASCII file.

Distribution is the larger universality limit. The tool requires Python 3.12+
at every consumer, while macOS system Python is older and Windows agent
environments are uncontrolled. All adapters (hooks, skills, the OpenCode
plugin) invoke only the CLI and parse its JSON: the CLI contract is the ABI,
so the implementation language is invisible to every integration layer.

The core is 7,753 lines of stdlib-only Python with no third-party or C
dependencies. The known porting risks are byte-level codec-mapping differences
(Python `codecs` GBK versus WHATWG-aligned tables in `encoding_rs`), recursive
glob semantics (ADR-0011), and the strict zero-fuzz unified diff contract
(ADR-0028). Each risk is only controllable through byte-exact fixtures
produced by the current implementation.

## Decision

Adopt a three-stage roadmap; each stage gates the next.

### Stage A: fix confirmed ergonomic findings

Resolve G1-G4 from the 2026-07-25 review in the Python implementation first,
so their corrected behavior is captured by the fixture corpus instead of being
ported as debt. G1 (token estimate) must stay deterministic per ADR-0031;
G5 (no parent-directory creation) is recorded as intentional and unchanged.

### Stage B: freeze a language-agnostic golden fixture corpus

Extract the behavioral contract into fixtures that no longer depend on Python:

- each fixture stores input bytes, effective config, argv, stdin, expected
  exit code, expected stdout/stderr JSON, and expected output bytes;
- coverage must include every supported encoding, BOM state, newline policy,
  error class, continuation flow, and batch apply outcome;
- the CLI JSON output schema is documented and versioned as a compatibility
  contract at the same time;
- a runner executes the corpus against any `uni-edit` binary given only its
  path, so future implementations are tested identically.

The corpus becomes the authoritative definition of correct behavior. Stage C
may not begin before the corpus reproduces the current implementation.

### Stage C: build a parallel Rust core behind the unchanged CLI contract

Implement the core as a Rust library crate plus a thin CLI, using
`encoding_rs` with explicit correction layers wherever fixtures prove a
mapping difference from the frozen Python behavior. Development proceeds
command by command, read-only commands first, with differential runs of both
implementations over the corpus. Adapters, hooks, and skills remain unchanged
because stdout JSON, exit codes, and flags are identical.

The Rust core is a parallel implementation, not a replacement. Both cores
remain maintained side by side and must pass the same frozen corpus in CI;
the Python core stays the executable reference and the differential oracle.
Consumers without a suitable Python get the static Rust binary, while
Python-based installs keep working. Retiring either core is out of scope for
this ADR and requires a separate future decision.

## Acceptance criteria

- G1-G4 fixes land with tests before any fixture is frozen.
- The fixture runner validates an implementation via subprocess only, with no
  Python imports.
- The corpus passes against the current Python CLI on all three CI platforms.
- Every codec-mapping divergence found during Stage C is resolved by matching
  the frozen fixture bytes, never by relaxing a fixture to match a library.
- The Rust binary passes the complete corpus before it is documented as an
  install option for any adapter.
- After both cores ship, each passes the complete corpus on all three CI
  platforms; any divergence between them blocks a release.

## Consequences

- Correct behavior is defined once, in bytes, instead of twice in two
  codebases; the corpus outlives both implementations.
- Ergonomic fixes reach users immediately instead of waiting for the rewrite.
- Stage C removes the Python 3.12 requirement for consumers who choose the
  static Rust binary; Python-based installs remain fully supported.
- Total effort is higher than a direct rewrite, and two parallel cores cost
  more to maintain than one, accepted deliberately: for a byte-fidelity tool,
  an unverifiable or uncross-checked implementation is the failure mode this
  repository exists to prevent.

## Alternatives considered

### Rewrite in Rust immediately without a frozen corpus

Rejected. Codec, glob, and diff edge behavior would be re-derived from code
reading, exactly where silent byte divergence hides.

### Ship PyInstaller/Nuitka binaries and stay on Python

Deferred, not rejected. It solves distribution without solving startup size,
antivirus false positives, or the dual Python-plus-Bash runtime. It remains
available as an interim release artifact during Stage B if consumer demand
requires it before Stage C completes.

### Migrate to Go instead of Rust

Rejected for the core. Faster to port, but `encoding_rs` maturity, byte-level
type discipline, and smaller static binaries fit a byte-fidelity tool better;
`x/text` encoding coverage is weaker at the edges this tool lives on.

### Keep Python as the only long-term implementation

Rejected. The Python 3.12+ requirement at every consumer is the dominant
universality constraint and cannot be configured away.

### Retire the Python core once Rust passes the corpus

Rejected. The two cores are deliberately parallel: the Python core remains
the executable reference implementation and the differential oracle for the
corpus. Removing it would leave a single implementation with no cross-check.

## References

- `docs/findings/2026-07-25-usability-review.md`
- ADR-0011
- ADR-0022
- ADR-0028
- ADR-0031
