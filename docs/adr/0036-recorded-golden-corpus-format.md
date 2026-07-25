# ADR-0036: Record the golden corpus from the reference CLI with masked dynamics

## Status

Accepted (2026-07-25)

## Context

ADR-0034 Stage B requires a language-agnostic fixture corpus that defines
correct behavior for every core implementation. Hand-written expectations
would re-derive behavior from documentation and silently diverge from the
shipping Python CLI. Several output values are legitimately machine- or
run-dependent: absolute workspace paths, opaque continuation tokens, and
revisions that depend on prior steps within a scenario.

## Decision

Freeze behavior by recording, not by authoring. `corpus/generate.py` runs
curated scenarios against the reference CLI in a throwaway workspace and
captures exit codes, streams, and final file bytes into one JSON case per
scenario under `corpus/cases/`. Input and expected bytes are embedded as
base64 so Git newline handling and editors can never corrupt fixtures.

`corpus/runner.py` validates any CLI given only its executable path. It is
stdlib-only, never imports `uni_edit`, and applies three deterministic
matching rules:

- the workspace absolute path is masked as `__WS__` in both streams;
- `__ANY__` inside an expected JSON value matches any actual value, used
  only for opaque continuation tokens;
- `{stepN.field}` in argv or stdin replays a top-level string field from
  step N's actual output, expressing read-then-write revision chains and
  continuation flows without hardcoding hashes.

JSON expectations compare parsed values with strict key sets and types;
non-JSON streams compare as exact masked text. Final file bytes compare
exactly; `expect_missing` asserts non-creation. The initial corpus records
48 scenarios covering all six supported encodings, BOM and newline
policies, read/find/continuation, replace/patch/apply/create success and
error classes, config validation, verify, and init scanning.
`tests/test_corpus.py` runs the corpus in CI against the Python CLI, and
`docs/cli-json-contract.md` indexes the frozen surface.

## Acceptance criteria

- The recorded corpus passes against the recording CLI on a clean replay.
- The runner needs only a CLI path; no Python imports from the package.
- Fixtures contain no machine-specific absolute paths.
- Regenerating the corpus after an intentional contract change produces a
  reviewable per-case diff.

## Consequences

- The corpus is the executable specification for the ADR-0034 Stage C
  Rust core; both cores must pass the same cases in CI.
- Recording bakes in current behavior including any undiscovered bugs;
  fixes require regeneration plus explicit diff review, which is the
  intended change-control point.
- Scenario curation, not fixture typing, becomes the coverage lever.

## Alternatives considered

### Hand-write expected outputs

Rejected. Divergence between documentation and implementation would be
frozen instead of detected.

### Store fixture bytes as separate binary files

Rejected. One JSON per case with embedded base64 keeps a scenario
reviewable and atomic in diffs.

### Snapshot whole-directory archives

Rejected. Opaque archives cannot be reviewed case by case and hide
which step diverged.

## References

- ADR-0034
- ADR-0035
- `docs/cli-json-contract.md`
- `corpus/runner.py`
