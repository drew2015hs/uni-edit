# ADR-0024: Expose encoding evidence and gate heuristic writes

## Status

Accepted (2026-07-24)

## Context

Audit item A31 found that automatic UTF-16 detection without a BOM used only a
NUL-lane threshold. The selected profile exposed `utf16-heuristic` as a source,
but not the measured ratios, threshold, alternative endian validity, confidence,
or the fact that the result was only a guess. Unlike UTF-8/GBK ambiguity, this
heuristic result could be written back without an explicit encoding rule.

The detector also checked whether all bytes were ASCII before checking the
UTF-16 NUL pattern. Common BOM-less UTF-16 files containing only ASCII code
points were therefore classified as ASCII control-like bytes instead of a
possible UTF-16 text file.

A general statistical encoding detector would add dependencies and could imply
more certainty than the available evidence supports. A write-safety tool needs
an explainable authorization boundary more than a broad best-effort guess.

## Decision

Represent every encoding decision with an internal `EncodingDetection` value
and expose these profile fields:

- `encoding_confidence`: `certain`, `compatible`, `probable`, or `ambiguous`;
- `encoding_requires_rule`: whether an automatic result is safe for reading
  only and requires explicit configuration before writing;
- `encoding_evidence`: structured, method-specific measurements;
- the existing encoding, source, candidates, and ambiguity fields remain.

Use these confidence semantics:

- explicit config and BOM signatures are `certain`;
- ASCII-only bytes are `compatible` because preserving ASCII is safe even
  though the bytes are also valid UTF-8 and GBK;
- a single valid UTF-8/GBK decoder is `certain` within the supported set;
- multiple valid UTF-8/GBK decoders are `ambiguous` and require a rule;
- the BOM-less UTF-16 NUL-lane heuristic is `probable` and requires a rule.

Check the UTF-16 NUL pattern before the ASCII-compatible path. Its evidence
includes byte/code-unit counts, even and odd NUL counts and ratios, the strong
and weak lane thresholds, both endian decode-validity results, and the selected
endianness.

Automatic `probable` and `ambiguous` results remain readable so a user or agent
can inspect their evidence. `verify` reports them as unresolved, and all
semantic writes fail until a config rule fixes the encoding. Existing
`ambiguous_encoding` behavior and error code remain compatible; heuristic
results use `uncertain_encoding`.

Compact agent output includes evidence only when a rule is required, avoiding
new token cost on ordinary certain reads. `explain`, detailed JSON, and plain
profile output expose the new model.

Use deterministic seeded fuzz coverage across both UTF-16 endian forms and
random printable payload sizes. The test asserts the selected endian,
confidence, write gate, method, and NUL-lane evidence rather than treating the
heuristic as an untestable implementation detail.

## Consequences

- BOM-less UTF-16 is inspectable and explainable but no longer writable from an
  unreviewed guess.
- Common ASCII-content UTF-16 files reach the heuristic instead of being
  misclassified as raw ASCII with NUL controls.
- Existing consumers of detailed JSON receive additive fields.
- Agent output grows only for ambiguous or probable detections where the
  evidence is needed to unblock work.
- The discrete confidence label is policy-oriented, not a calibrated
  probability and not a claim of universal encoding detection.

## Alternatives considered

### Allow high-NUL-ratio UTF-16 writes automatically

Rejected. A threshold can produce a useful read hypothesis but is not enough
evidence to authorize byte-preserving writeback under `auto`.

### Add a third-party statistical detector

Deferred. Additional detection breadth belongs with validated consumer
fixtures, and a probability score would not remove the explicit-rule
requirement for uncertain writes.

### Reject all BOM-less UTF-16 reads

Rejected. Read-only evidence helps users select the correct rule and is safer
than hiding the candidate completely.

## References

- Audit finding A31
- ADR-0012
- ADR-0018
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `tests/test_cli.py`
- `tests/test_cli_entry.py`
