# ADR-0021: Enforce a strict static-analysis baseline at the CLI boundary

## Status

Accepted (2026-07-24)

## Context

Audit item A34 recorded two related gaps:

- Ruff reported module-import-order findings in the zero-install core test;
- Mypy reported that CLI presentation code indexed un-narrowed `object`
  payloads and left several public helper arguments untyped.

The core intentionally returns JSON-compatible `dict[str, object]` mappings.
Replacing every result with a large TypedDict hierarchy in this step would
couple stable core behavior to presentation details and expand S3.0.1 beyond
quality-baseline work.

The import ordering in `tests/test_cli.py` is also intentional: the test inserts
the repository's `src` directory before importing the package so a clean clone
can run the standard unittest command without first installing the project.

## Decision

Adopt these repository-wide quality rules:

- Ruff targets Python 3.12 and checks the whole repository.
- Only `tests/test_cli.py` receives a file-scoped E402 exception for its
  documented zero-install bootstrap. E402 is not disabled globally.
- Mypy checks all production modules in `strict` mode at the supported Python
  3.12 floor.
- The CLI narrows nested JSON-compatible payloads with explicit `cast` calls at
  the rendering boundary and types its renderer, output stream, and argument
  interfaces.
- A plain-output regression exercises nested profile, write, single-file
  verify, and changed-file verify rendering.
- The quality CI job installs the pinned `quality` extra and runs Ruff, Mypy,
  and full unittest discovery on Python 3.12.

## Consequences

- Existing runtime payload shapes and public CLI output remain unchanged.
- New production functions and unsafe presentation assumptions fail Mypy in
  strict mode.
- Import-order suppression is visible, narrow, and tied to the zero-install
  test requirement.
- S3.0.2 may expand the same CI workflow to a multi-platform package matrix
  without redefining the quality commands.

## Alternatives considered

### Disable E402 globally

Rejected. It would hide unrelated import-order mistakes throughout the
repository.

### Require an editable install before tests

Rejected for the baseline. The local `./uni-edit` runner and zero-install
unittest workflow are deliberate project properties.

### Introduce TypedDicts for every core result

Deferred. Typed result schemas may be valuable, but the current errors occur at
one trusted presentation boundary and do not justify a broad API refactor.
