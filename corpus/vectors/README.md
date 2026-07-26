# Portable transformation vectors

These JSON files are the language-neutral contract for deterministic algorithms
shared by the Python reference implementation and the Rust product. They contain
no temporary paths, operating-system state, command formatting, or
implementation-only hooks.

Each file has a schema version, a transformation kind, stable case names, exact
Unicode inputs, exact base64 bytes where applicable, and either an exact result
or a stable error code.

- `codec.json` freezes byte/text conversion, BOM handling, and encoding
  failures.
- `newline.json` freezes newline analysis, tie-breaking, normalization, and
  write-policy migration.
- `edit.json` freezes structured replace, insert, character-span, and
  byte-span semantics.
- `semantic-diff.json` freezes decoded line splitting, Python-compatible matching,
  unified rendering, and exact-prefix truncation.
- `patch.json` freezes strict unified-diff parsing and zero-fuzz application.

`tests/test_contract_vectors.py` proves the Python oracle still agrees with
the files. Rust unit tests must read these same files; copying their values into
Rust source would create a second, drifting contract.

Additive cases may be introduced without changing `version`. A field meaning,
default, error taxonomy, or transformation rule change requires a new version
and an ADR. Filesystem publication, metadata, concurrency, and rollback belong
in the subprocess corpus or implementation-local fault-injection tests, not in
these pure vectors.
