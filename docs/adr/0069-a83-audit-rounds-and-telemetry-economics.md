# ADR-0069: A83 audit rounds and telemetry economics semantics

## Status

Accepted (2026-09-24)

## Context

A83 (`uni_edit_batch`, ADR-0068) was implemented by a downstream model
against a fully specified plan and passed its acceptance gates and an
independent review. The owner directed a further personal audit: at least
five rounds, no subagents, every fix committed, decisions recorded in an
ADR. This ADR is that record.

## Audit record

- Round 1, spec conformance: the implementation matches the plan's
  contract, envelope, and error codes field for field; two deviations were
  pre-adjudicated by the review round and confirmed (see decisions 1-2).
- Round 2, security: cross-step authorization runs through the same
  `successor_proof` mint/validate/locate chain as the E4 transactional
  apply path - `successor_proof.rs`, `publication.rs`, and `candidate.rs`
  are byte-identical to pre-A83. The binding chain is path identity,
  policy fingerprint, full-file revision, byte profile, scoped digest,
  and anchor containment.
- Round 3, adversarial: 29 live probes against the real MCP process
  (cross-file references, out-of-scope anchors including find-context
  lines, step-cap boundaries, duplicate creates, shape violations,
  unicode + CRLF preservation). All pass; the single probe failure was a
  driver bug (Windows text-mode CRLF), not a product defect. The two
  highest-value cases were codified as permanent tests T7/T8.
- Round 4, telemetry and economics: a live A/B measured the same
  read-then-replace chain at ~1726 response bytes across two round trips
  for individual tools versus 446 bytes in one `uni_edit_batch` call - a
  74 percent context saving. This exposed a metric gap (decision 3).
- Round 5, regression and documentation: 332 workspace tests, clippy
  clean, fmt clean, docs checks and the analyzer self-test pass; the
  plan's three internal conflicts were adjudicated in place.

## Decisions

1. Every batch spec-shape violation - including relative paths - returns
   one `invalid_arguments` error naming the offending step, deliberately
   diverging from the mirrored tools' `relative_path_rejected` so that an
   invalid spec can never produce partial state. Recorded in plan section
   2 rule 1.
2. Each `files` map value echoes `resolved_path` per the ADR-0058
   path-bearing-result rule, resolving the plan's section 5/6.3 conflict.
   A create-only batch with `mint_proof` mints nothing, mirroring the
   single-shot create tool which never emits proofs.
3. Telemetry gains an additive `write_steps` field on batch call events.
   The analyzer counts a batch as a write attempt only when it contains
   write steps, and counts a successful such batch as a chained write:
   server-side threading avoids the mechanical re-read by construction.
   Legacy events without the field are approximated by any successful
   batch call (documented approximation).
4. Proof path binding is configuration-root relative, so byte-identical
   files under identical configurations are credential-portable. This is
   intended, not a vulnerability: every validation still runs against the
   target file's current bytes, so authority never exceeds what the agent
   effectively observed.

## Consequences

- ADR-0068 moves to Accepted with audited evidence; A83 closes with the
  audit postscript in the activity register.
- Four-platform CI evidence remains pending (local Windows only), as does
  the phase-2 replay corpus; both stay registered as open work.
