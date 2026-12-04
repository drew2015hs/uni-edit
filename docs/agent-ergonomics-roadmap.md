# Agent ergonomics and typed editing roadmap

This document records the prioritized proposal for reducing agent workflow
friction after the native Rust and Windows hardening programs. It defines
product outcomes, dependency order, safety boundaries, acceptance gates, and
commit boundaries for a repository-ownership prerequisite and seven
ergonomics stages.

E0 and E0-R are promoted as accepted prerequisite stages under ADR-0054
(E0, A64) and ADR-0055 (E0-R, A65). E1–E4 (plus E1.1 / E2.1) are landed under
ADR-0056/0057/0059/0060; E4.0–E4.4 are landed slices of ADR-0060 (A71–A75),
completing destination transactional single-file typed apply. E5 (A76) landed
under ADR-0061 for policy-gated deterministic quick replace. E6.0–E6.1 (A77)
landed under ADR-0062 as resolve-only plus same-snapshot resolve→preview/commit
bounded patch resolution, completing destination E6. E7.0–E7.1 (A78) landed under
ADR-0063 for revision-bound candidate tokens plus exact find-side narrowing and
`TxEdit::CandidateToken`, completing destination E7. Residual backlog remains
A30 / S3.2 only.
Their canonical status lives in
[the active audit register](findings/2026-07-23-deep-audit-and-roadmap.md), and
execution is mirrored in [the implementation plan](implementation-plan.md).
CLI apply-spec v1/v2 and cross-file atomicity remain outside E4. Before
implementation begins, the relevant stage must be promoted through an ADR, the
active register, the execution mirror, and the documentation checker.
## Product outcome

An agent should be able to use uni-edit as naturally as a typed editor tool
without learning Bash heredocs, PowerShell quoting, temporary fragment files,
or compact JSON field extraction. The strict Rust core continues to own path
policy, encoding, BOM, newline behavior, optimistic concurrency, publication,
and post-write verification.

The target user-visible workflow is:

- a context-dependent edit uses one typed read and one typed write;
- a deterministic exact unique replacement may use one typed call when an
  explicit low-risk policy allows it;
- several edits in one already-observed file use one read and one transactional
  commit rather than alternating reads and writes;
- a successful write returns bounded proof that can support another edit in the
  observed or newly produced scope without a mechanical re-read;
- stale files, policy drift, repeated anchors, and uncertain targets still fail
  closed;
- the CLI remains supported for humans, CI, diagnostics, and hosts without a
  typed transport.

On Windows, the normal typed workflow must require no PowerShell or CMD command
construction. A host adapter may launch the native executable, but it must not
open target files for writing or become a second implementation of edit safety.

## Baseline friction

The native CLI is already fast enough that process execution is not the primary
usability problem. The remaining friction is protocol and transport noise:

- shell quoting and stdin syntax differ across Bash and PowerShell;
- patch, apply, and create are most convenient through quoted Bash heredocs,
  which are not a natural Windows interface;
- agents manually move `revision`, exact text, trailing newlines, and hunk
  coordinates between structured output and the next command;
- context-dependent edits require at least read then write, and current policy
  requires a new read after every successful write before another write;
- strict zero-fuzz patching correctly rejects stale coordinates, but callers
  have no bounded resolver that can compile a slightly stale proposal into a
  current strict patch;
- repeated anchors correctly return `ambiguous_match`, but selecting the intended
  candidate requires copying occurrence numbers or adding hand-built context;
- one-file multi-edit operations exist, but the agent-facing surface does not
  make staged selections and a single transactional commit the natural path;
- the repository layout presents `src/uni_edit/` and `rust-core/` as near peers,
  although Rust is the installed product and Python is the reference, which
  makes ownership ambiguous to agents, contributors, searches, and CI.

These are not reasons to weaken the core. They are reasons to add an ergonomics
layer that compiles typed intent into the existing strict operations.

## Non-negotiable safety invariants

Every stage in this roadmap must preserve all of the following:

1. The Rust core remains the sole production authority for decoding, encoding,
   byte-profile policy, candidate construction, publication, and verification.
2. Managed existing-file mutation remains bound to a known current revision or
   an equally strong opaque proof issued by uni-edit for that exact path and
   revision.
3. A typed transport is not an authorization boundary. Existing host hooks and
   repository policy continue to decide whether native save paths are blocked.
4. Adapters never read or write managed targets directly and never substitute
   the Python reference for the installed native runtime.
5. Proof and selection tokens are versioned, bounded, opaque caller
   conveniences. They are not secrets and do not grant access beyond normal
   path and policy checks.
6. External file changes, configuration drift, path identity changes, and stale
   revisions fail closed before publication.
7. Ambiguity is never resolved by guessing. A resolver may identify candidates
   or prove one exact relocation; the committer remains strict.
8. Fuzzy proposal handling never changes `patch` semantics. The existing
   revision-bound zero-fuzz patch remains the final commit primitive.
9. Every successful create or write still reloads and verifies exact bytes and
   the effective byte profile.
10. Existing CLI commands and public JSON contracts remain backward compatible;
    new fields are additive or exposed through explicitly versioned surfaces.
11. Repository layout, package names, CI job names, manifests, and agent rules
    identify Rust as the production implementation and Python as a reference
    oracle, not a peer production backend.

## Target architecture

The ergonomics layer sits above, not beside, the strict core:

```text
agent host
    |
    v
typed tool transport -------- CLI fallback
    |                              |
    +--------------+---------------+
                   v
       intent/proof orchestration
                   |
                   v
   strict Rust read/candidate/edit API
                   |
                   v
 policy -> snapshot -> candidate -> publication -> reload/verify
```

Before E1, the monorepo must make production/reference ownership intentionally
asymmetric. E0-R may choose exact directory names, but the result should be
equivalent to:

```text
crates/
    uni-edit-core/     # production Rust safety and edit semantics
    uni-edit-cli/      # production CLI
    uni-edit-typed/    # production typed transport
reference/
    python/            # differential oracle and maintainer tooling
corpus/ and vectors/   # language-neutral shared contracts
```

Product crates, adapters, hooks, manifests, and installed artifacts may depend
on the Rust product and shared contracts, never on the Python reference.
Reference code may consume shared fixtures but is not a production backend.
Keeping different exact directory names is acceptable only when the E0-R ADR
proves that naming, package metadata, CI labels, and machine checks make the
same asymmetric ownership unambiguous.

The preferred first transport is a typed stdio tool surface usable by Cursor
and other supporting hosts, with MCP as the leading candidate. The transport
choice must be recorded in an ADR before implementation. It must use the same
Rust library boundary as the CLI and must not fork safety semantics.

For a host that cannot expose typed tools immediately, a reviewed transport
bridge may launch the native binary and forward UTF-8 stdin/stdout. A Python
bridge is acceptable only as optional host glue during transition when it:

- never opens a managed target;
- never computes or fabricates revision/proof values;
- never parses content to make safety decisions;
- invokes the native product rather than `uni-edit-reference`;
- is a fixed reviewed adapter, not generated `python -c` command fragments;
- does not become an installed-product Python dependency.

## Priority and dependency summary

| Priority | Stage | Outcome | Primary dependency |
|---|---|---|---|
| Gate | E0-R product/reference repository boundary | Make Rust product ownership and Python reference ownership visibly asymmetric and machine-enforced. | E0 contract baseline |
| 1 | E1 typed tool transport | Remove shell, heredoc, quoting, and manual JSON transport from the normal agent path. | E0-R boundary gate |
| 2 | E2 selection tokens | Replace an observed exact selection without copying old text, coordinates, or trailing newlines. | E1 schemas and core token contract |
| 3 | E3 successor proofs | Continue safe edits in observed or newly produced scope without mechanically re-reading after each write. | E2 proof model |
| 4 | E4 transactional single-file apply | Stage several typed edits and publish one verified candidate. | E2 and E3 |
| 5 | E5 deterministic quick replace | Permit policy-gated one-call exact unique replacement for low-risk files. | Stable typed transport and proof policy |
| 6 | E6 bounded patch resolver | Resolve a slightly stale proposal into a current strict patch without adding fuzz to commit. | E2 candidate tokens |
| 7 | E7 richer ambiguity selectors | Select repeated matches by bounded candidate token and exact contextual constraints instead of guessing or copying occurrence numbers. | E2 and E6 candidate model |

E0 and E0-R are prerequisite stages rather than user features. E0-R is a hard
gate for E1 because typed transport must land only after production/reference
ownership is unambiguous. E1-E7 retain the priority order above even when
independent test or design work can run in parallel.

## E0 - Freeze the ergonomics contract and measurements

Before adding a transport or token, record one ADR that defines:

- the typed operation families and stable error taxonomy;
- which existing Rust library functions are reusable and which CLI-only
  decisions must move behind typed result values;
- the proof taxonomy and the distinction between byte/concurrency safety and
  evidence that an agent observed a particular range;
- transport-independent limits for token size, result size, candidate count,
  and resolver search windows;
- baseline call counts, prompt/permission interactions, output bytes, and warm
  latency for representative Windows, Linux, and macOS workflows;
- the compatibility rule between CLI JSON, typed tool results, and future
  fields.

Representative workflows must include:

- known-range replace;
- unknown unique anchor replace;
- repeated anchor selection;
- strict patch with stale coordinates;
- three edits in one file;
- a second edit immediately after a successful write;
- a deterministic version or configuration bump;
- create and multi-file apply as compatibility controls.

Exit gate:

- measurements are reproducible in a checked test harness;
- every later stage has fixed call-count, safety, output, and latency targets;
- no implementation begins with unresolved ownership between transport, core,
  and host hooks.

Commit boundary: ADR, roadmap/register promotion, typed contract fixtures, and
measurement harness only.

## E0-R - Separate product and reference repository ownership

The current runtime decision is already asymmetric: installed `uni-edit` is
the Rust product, while `uni-edit-reference` is a maintainer oracle. However,
`rust-core/` and `src/uni_edit/` still look like peer top-level implementations,
so agents and contributors can place new product work in the reference tree or
restore Python as an accidental production backend.

E0-R turns the runtime decision into a repository ownership boundary before
typed transport work begins. The exact move and package names require an ADR,
but the default target is:

- production Rust crates under an explicitly product-owned tree such as
  `crates/uni-edit-core`, `crates/uni-edit-cli`, and `crates/uni-edit-typed`;
- Python under an explicitly reference-owned tree such as `reference/python`;
- language-neutral `corpus/` and vectors remain shared top-level contracts;
- host manifests, adapters, hooks, installers, and release assembly point only
  at Rust product entry points;
- packaging and release artifacts exclude the Python reference unless a
  maintainer-only reference package is deliberately built.

The repository should remain a monorepo during this roadmap so both sides use
the same-version corpus, vectors, ADRs, and release evidence. Splitting into
independent repositories is out of scope unless a later ADR proves equivalent
version pairing and differential-test reliability.

### Python reference role after separation

The Python code remains valuable as an independently executable differential
corpus oracle, fixture generator, compatibility probe, and maintainer diagnostic.
It is not required to mirror every E1-E7 production feature.

- E1 transport and host integration are Rust-product-only responsibilities.
- Token/proof algorithms may use portable vectors or a focused independent
  reference when that adds real cross-language fault-detection value.
- Filesystem publication, Windows identity handling, and transport lifecycle
  are not reimplemented in Python merely for symmetry.
- Python code is added for oracle, fixture, or differential-test value rather
  than as the default first implementation of a production feature.

The Python command remains `uni-edit-reference` throughout the initial move.
Renaming its distribution or import package toward `uni-edit-reference` and
`uni_edit_reference` should be evaluated as a staged compatibility change, but
the directory and executable roles must already remove production ambiguity
before E1 begins.

### Machine-enforced ownership

Directory movement and prose are insufficient. Add checked repository-boundary
rules that fail when:

- a production Rust crate or build script imports or executes reference code;
- an adapter, hook, installer, or host manifest invokes `uni-edit-reference`;
- a native archive contains the Python reference or requires Python at runtime;
- a typed server or tool is implemented under the reference tree;
- a new production feature is added only to Python without an explicit
  oracle/fixture justification;
- a release or host test exercises the reference while claiming product proof.

CI and test names should distinguish roles, for example
`native-product-tests`, `reference-python-tests`,
`differential-product-reference`, and `installed-native-smoke`. The exact names
are decided by the E0-R ADR, but product and reference evidence must remain
immediately distinguishable in local and remote output.

Repository agent guidance must state that new production behavior normally
lands in the Rust product tree. Any Python reference change must explain its
oracle, fixture, compatibility, or differential-test purpose.

### Migration discipline

Perform the separation as a dedicated structural series without typed-tool
feature changes. Preserve file history where practical, update imports and
packaging mechanically, move tests into explicit product/reference groups, and
avoid mixing unrelated safety refactors into relocation commits.

If a full Python distribution or module rename has disproportionate compatibility
cost, stage it behind compatibility aliases. The top-level location, executable
name, manifests, CI labels, and machine checks must still make reference status
unambiguous before E1.

Exit gate:

- repository layout and package metadata visibly identify Rust as the sole
  production implementation and Python as reference/maintainer code;
- product crates, adapters, hooks, installers, and manifests do not depend on the
  Python reference tree;
- installed native product and archive smoke pass with Python absent;
- Python reference tests and differential corpus runs remain independently green;
- CI, docs, manifests, and release checks name product/reference roles honestly;
- agent guidance and automated checks reject reference-first production work;
- the complete existing corpus and release evidence remain valid after relocation.

Commit boundary: repository moves, package/import compatibility, build wiring,
CI/agent guardrails, and documentation only. Do not add E1 transport or proof
features in this stage.

## E1 - Typed tool transport

Do not begin E1 until E0-R has passed its exit gate. Typed server and tool
implementations live in the Rust product tree. The Python reference does not
implement the E1 surface; an optional transition bridge may only frame requests
and launch the native Rust product.

Expose typed operations that map directly onto current public behavior. The
minimum useful surface is:

- policy/explain and doctor diagnostics;
- bounded read by lines and exact find;
- continuation;
- create;
- replace;
- strict patch;
- apply/preview;
- semantic diff and verification diagnostics.

The transport must pass structured parameters without shell quoting and return
structured results without requiring an agent to parse compact stdout. It must
support binary-safe UTF-8 request framing for patch, spec, and new-file content.

The first implementation should prefer a native stdio server using the Rust
library. MCP is the leading candidate because it gives Cursor and other hosts a
portable typed surface, but an ADR must confirm lifecycle, packaging, and host
integration details. A persistent daemon, network listener, or shared mutable
server state is not required.

Host integration must preserve these boundaries:

- typed writes are still recognized as constrained writes by the adapter/hook
  policy;
- native Edit/Write remains blocked for managed files when the host supports a
  hard constraint;
- hosts without typed support continue to use the CLI fallback;
- installed archives ship and certify any required server entry point without
  Python.

Exit gate:

- normal read/create/replace/patch/apply workflows run on Windows without a
  PowerShell or CMD command string;
- all typed results match the corresponding native CLI semantics and errors;
- adapter conformance tests prove no target-file I/O occurs outside the core;
- no typed server or tool implementation resides in or imports the Python
  reference tree;
- repository searches, manifests, and contributor guidance route E1 work to the
  Rust product tree;
- installed native archives pass typed workflow smoke on supported hosts;
- CLI fallback and existing adapters remain green;
- measured transport overhead stays within the E0 budget.

Commit boundary: core typed boundary, transport implementation, host manifest
wiring, and transport conformance tests. Do not include new proof semantics in
this stage.

Follow-on closed by ADR-0058 / A68 (E1.1): typed MCP path arguments and
apply-spec targets are absolute-only. Relative paths fail closed so a host CWD
or jumping agent working directory cannot silently retarget an edit; this is
not a new E-stage.

## E2 - Revision-bound selection tokens

Focused reads and exact find operations may return an opaque selection token in
addition to the existing revision and visible text. The landed `uest1` token
(ADR-0057) binds:

- token format version;
- canonical target path;
- exact byte revision;
- inclusive 1-based line range and exact selected-text digest;
- effective encoding, BOM, and newline evidence;
- effective policy fingerprint (which includes the config root).

Discrete `operation_family`, output/search limit, raw byte-range, and explicit
`trailing_newline` fields are deferred; the selection digest already pins EOF
and trailing-newline shape. A versioned successor may add those fields if
evidence demands it.

Add a typed selection replacement operation whose caller provides only the
selection token and new UTF-8 text. The core revalidates the token, current path,
revision, policy, exact selected bytes, and candidate profile before publishing.
The token removes the need to copy old text, line coordinates, and trailing
newline state; it does not remove optimistic comparison.

A full read may issue a full-file selection token only when the complete content
was actually returned. A truncated result may issue tokens only for complete
returned selections. Partial lines never become editable selections.

Exit gate:

- token-based replacement produces the same exact bytes as strict replace or
  patch for UTF-8, BOM, GBK, UTF-16, CR/LF/CRLF, mixed newline, and EOF fixtures;
- malformed, oversized, cross-path, cross-root, stale, replayed-after-write, and
  policy-drift tokens fail without writing;
- a selected line containing quotes, backslashes, non-ASCII text, CRLF, or no
  trailing newline needs no shell escaping or old-text reconstruction;
- existing read and write output remains backward compatible.

Commit boundary: token format and validation, read emission, one selection
write operation, vectors, corpus cases, and focused fault tests.

Hardening follow-on (A69 / E2.1): document the deferred discrete bindings,
thicken the encoding/EOF/fail-closed conformance matrix, and keep `uest1`
unchanged until a versioned successor is justified.

## E3 - Successor proofs for safe continued editing

A verified write may return a successor proof for the newly committed revision.
The proof is stronger than a bare hash because uni-edit issued it after candidate
publication, reload, exact-byte comparison, and byte-profile verification.

The proof must carry an observation scope. A caller may continue without a new
read only when the next operation is confined to:

- content the agent previously observed through a complete focused/full read;
- content introduced by an immediately preceding verified write; or
- a newly returned changed range whose exact post-write text is included in the
  result.

The proof does not authorize arbitrary edits elsewhere in a file. A focused read
of lines 10-20 followed by a write in that range cannot be used to edit line 500
without another focused read or selection. Full-file observation may carry
full-file scope, subject to bounded token size and result limits.

Write responses should add bounded changed-range results containing exact
post-write text, current line/range metadata, the new revision, and the successor
proof. This removes re-reads whose only purpose is to recover what uni-edit just
verified.

Exit gate:

- `read -> write -> write` succeeds without an intermediate read when both
  writes remain inside valid observed/produced scope;
- an edit outside scope requires a new read and returns an actionable error;
- external modification, policy/config drift, path replacement, proof replay,
  and broken proof chains fail closed;
- proof chains are bounded and cannot grow output without limit;
- a bare revision from inspect or an arbitrary hash cannot substitute for a
  successor proof.

Commit boundary: successor proof semantics, changed-range results, scoped reuse,
and negative/replay tests. Do not add quick replace in this stage.

## E4 - Transactional single-file typed apply

Make one read followed by one multi-edit commit the natural workflow for several
related changes in one file. A typed single-file apply request may combine:

- selection-token replacements;
- exact unique replacements with current read proof;
- strict hunk operations;
- insertion or deletion represented by observed zero-width or exact selections;
- successor-proof-scoped edits from earlier verified results.

The core must preflight every edit against one immutable snapshot, reject
invalid or overlapping ranges, define deterministic edit ordering, construct
one candidate, publish once, and verify once. Line shifts caused by earlier
staged edits must not invalidate later edits because all operations compile to
snapshot byte ranges before candidate construction.

Preview must render the same candidate later committed by the same request and
proofs. This stage does not expand cross-file atomicity or rollback claims; the
existing version 2 batch contract remains separate.

Exit gate:

- three non-overlapping edits in one observed file require one typed read and one
  typed commit;
- overlap, duplicate range, stale token, mixed revision, and invalid ordering
  fail before publication;
- one-file apply preserves exact byte profiles across the full codec/newline
  matrix;
- preview and commit candidate bytes are identical when the revision and policy
  remain unchanged;
- publication and verification occur once per successful request.

Commit boundary: typed request schema, snapshot compilation, overlap/order
validation, one-candidate publication, preview parity, and regression tests.

## E5 - Policy-gated deterministic quick replace

Some edits are fully specified before reading content, such as an exact version
bump or a known configuration value replacement. Add a one-call quick-replace
operation only for explicitly allowed policy scopes.

The operation accepts exact non-empty `old` and `new` UTF-8 text and requires the
old fragment to match exactly once. Internally, uni-edit still:

1. loads and snapshots the current file;
2. proves path and policy scope;
3. finds one exact non-overlapping match;
4. constructs and validates the complete candidate;
5. rechecks the original snapshot at the publication barrier;
6. publishes, reloads, and verifies exact bytes.

Quick replace relaxes explicit agent read-proof requirements, not byte,
identity, concurrency, or profile safety. Its initial rollout should default to
disabled and allow opt-in only for explicit low-risk UTF-8/ASCII policy rules.
Legacy encodings, mixed newlines, ambiguous `encoding = auto`, broad regexes,
and occurrence-based guessing remain excluded until separate evidence justifies
expansion.

Exit gate:

- an opted-in exact unique version bump completes in one typed call;
- zero or repeated matches fail without writing;
- stale publication races and path/config changes still fail closed;
- non-opted-in and risky profiles return an actionable requirement for a normal
  read-proof workflow;
- policy syntax and `explain` clearly report whether quick replace is available
  and why.

Commit boundary: policy schema, one exact operation, explain/diagnostics, strict
negative tests, and narrow rollout documentation.

## E6 - Bounded resolver with a strict committer

Do not add fuzz to `patch`. Instead, add a separate resolver that accepts a patch
proposal whose coordinates may be slightly stale and tries to compile it into a
current strict operation.

The resolver may:

- search within a fixed line/byte window around the proposed location;
- require the complete removed/context text to match exactly;
- return one proven relocation, bounded candidate results, or no match;
- emit a revision-bound candidate token or current strict patch;
- include evidence explaining the original and resolved coordinates.

The resolver must not silently ignore whitespace, normalize Unicode, normalize
newlines, discard context, or choose among repeated candidates. Any optional
normalization mode would require a later explicit proposal and must never be the
default.

Commit remains a strict operation against the resolved current revision and
exact bytes. An implementation may resolve and commit within one typed request
only when both phases use the same immutable snapshot and the normal final
publication barrier still passes.

Exit gate:

- a patch shifted only by unrelated inserted lines resolves to the exact intended
  hunk when there is one complete exact candidate;
- repeated, partial, whitespace-different, newline-different, oversized-window,
  and stale-after-resolution proposals fail or return candidates without
  writing;
- the existing `patch` command remains byte-for-byte and semantically unchanged;
- resolver evidence is bounded and sufficient for preview/audit.

Commit boundary: resolver only, candidate token integration, strict compilation,
and adversarial ambiguity tests. No AST parsing or fuzzy commit behavior.

## E7 - Richer ambiguity selectors and candidate tokens

Landed as E7.0–E7.1 under ADR-0063 / A78. When exact find or resolver
operations identify more than one complete match, return bounded candidates
with opaque candidate tokens and useful previews. A caller selects a candidate
token rather than copying an occurrence number, revision, old text, and
coordinates into a new request.

Candidate narrowing supports exact constraints such as:

- within a line range returned by a prior read;
- after or before an exact observed anchor;
- inside an exact observed enclosing text range;
- matching exact context before and after the target;
- selecting one returned candidate token.

The first release must remain text-structural rather than AST-aware. Symbol,
class, JSON-path, or language parser selectors require a separate proposal with
parser ownership, failure, and compatibility rules.

Candidate tokens bind the same path, revision, policy fingerprint, selected
bytes, and limits as selection tokens. They expire on any relevant change and
never authorize the tool to guess.

Exit gate:

- repeated anchors produce bounded previews and selectable candidate tokens;
- selecting one token changes only its exact bound bytes;
- cross-candidate, cross-file, stale, reordered-file, and policy-drift token use
  fails without writing;
- candidate truncation reports how to narrow the search without returning
  partial anchors;
- occurrence-number behavior remains available for CLI compatibility but is no
  longer required by the normal typed workflow.

Commit boundary: candidate result schema, exact narrowing constraints, token
selection, bounded presentation, and repeated-anchor regressions.

## Shared proof taxonomy

The implementation ADR should define these terms precisely:

| Evidence | Issued by | Scope | Permits |
|---|---|---|---|
| Revision | read/write result | Exact file bytes only | Optimistic comparison when accompanied by required read proof |
| Read proof | bounded/full read | Returned complete content | Edits derived from observed text |
| Selection token | focused read/find | One exact byte selection | Replace that exact selection on the bound revision |
| Successor proof | verified write | Previously observed plus verified produced ranges | Continued edits inside bound scope without mechanical re-read |
| Candidate token | ambiguous find/resolver | One exact candidate | Explicitly select that candidate; never choose automatically |

Tokens should use a versioned self-contained encoding with deterministic
validation and strict maximum size. They are integrity-bound state carriers,
not bearer authorization. Every operation repeats normal root, policy, file
identity, revision, and candidate checks.

## Testing and release evidence

Each stage must add evidence at the appropriate layers.

### Repository ownership conformance

- production crates, adapters, hooks, manifests, and release scripts must not
  import, execute, or package code from the Python reference tree;
- native archives and installed typed workflow smoke run with Python absent;
- CI distinguishes native product, Python reference, and differential jobs in
  names and required checks;
- repository rules and focused tests route new production features to Rust;
- relocation tests prove documentation links, package metadata, corpus paths,
  and maintainer commands remain valid.

### Python reference scope

- Keep the Python implementation independently runnable for differential
  corpus evidence and maintainer diagnostics.
- Do not require it to mirror transports, host manifests, publication state
  machines, or every E1-E7 feature.
- Add reference algorithms only when cross-language independence can catch a
  class of product errors more effectively than portable vectors and Rust
  fault tests.
- Treat shared corpus and vectors, together with accepted ADRs, as the product
  contract rather than treating Python source layout as production ownership.

### Public executable/transport corpus

- Run equivalent workflow cases through the CLI and typed transport.
- Assert structured result parity, exact final bytes, complete workspace state,
  and no staging artifacts.
- Include Windows, Linux, and macOS installed-native smoke.

### Portable vectors

- Token encode/decode and canonical-field ordering;
- scope union/intersection and range transformation;
- candidate ordering and bounded truncation;
- resolver relocation and strict compilation;
- overlap detection and edit ordering.

### Implementation-local faults

- malformed and oversized tokens;
- stale revision and policy/config drift;
- cross-root/path substitution and identity replacement;
- races between resolve, candidate construction, and publication;
- publication, reload, verification, and cleanup failures;
- proof replay and chain limit exhaustion.

### Adapter conformance

- no adapter target-file reads or writes;
- no Python reference fallback;
- correct hook/permission classification of typed calls;
- exact UTF-8 framing for non-ASCII, CRLF, backslash, quote, and EOF content;
- host cancellation and server termination leave no partial edit state.

### Ergonomics metrics

The E0 harness must set fixed budgets and later stages must demonstrate:

- zero shell/heredoc construction in the normal typed workflow;
- two typed calls for context-dependent one-file edits;
- one typed call for explicitly allowed deterministic quick replace;
- one read plus one commit for several same-file edits;
- no mechanical re-read for a valid successor-proof continuation;
- bounded result size and candidate count;
- no material latency regression beyond the approved transport budget.

## Rollout and compatibility

- Complete E0-R before any typed server or host manifest lands.
- Keep product and reference in one monorepo unless a later ADR proves shared
  corpus/version synchronization remains equally reliable across repositories.
- Preserve `uni-edit-reference` as the maintainer command during package/module
  migration, but do not expose it through production adapters.
- Ship typed transport as additive and initially opt-in.
- Keep the CLI as a supported fallback throughout the roadmap.
- Version all tokens from their first release and reject unknown versions.
- Gate quick replace separately from ordinary managed status.
- Preserve current zero-fuzz patch and ambiguous-match behavior.
- Roll out successor-proof scope narrowly before allowing full-file reuse.
- Certify every new installed artifact with Python absent from the child runtime.
- Update the skill/bootstrap only after the typed path is installed and doctor
  can prove it; otherwise continue to document the CLI fallback honestly.

## Dependency and commit discipline

Complete E0 and then E0-R before implementing E1-E7 in priority order. E0-R is
a hard gate: typed transport code must not land while product and reference
ownership remains ambiguous. E2 token primitives may be developed in a separate
Rust product branch while E1 host wiring is reviewed, but E2 must not ship
without typed schemas and compatibility tests. E3 precedes E4 so multi-edit
requests can reuse formally scoped proof. E5 required stable transport and
policy diagnostics and is now landed. E6.0–E6.1 landed under ADR-0062,
completing destination E6. E7.0–E7.1 landed under ADR-0063 for mint/emit/
replace-consume plus exact narrowing and `TxEdit::CandidateToken`, completing
destination E7. A repair and cross-platform acceptance round (2026-09-13,
A79/ADR-0064) then hardened the whole surface: snapshot-span token/proof
replacement, mapped successor scopes with explicit omission, revision-bound
transactional old/new edits, full-strictness transactional patch compilation,
char-boundary-safe E7 with byte-exact narrowing and full-span `within_lines`,
revision-bound pure-insert resolve with whole-diff validation, pre-write typed
result budget enforcement, exact-only quick replace, continuation-derived
selection tokens, reference-path ownership checks, host-portable corpus token
masking, refreshed E0 baseline plus typed-transport call-budget measurement,
and four-target CI certification.

Every stage requires:

- an accepted ADR or explicit amendment;
- active-register and execution-mirror promotion;
- focused unit/vector/corpus/adapter tests;
- repository ownership checks for dependency, manifest, packaging, and path
  changes;
- applicable full Rust, reference, corpus, docs, release, and archive gates;
- a dedicated commit or small independently green commit series;
- completion evidence before any roadmap status is marked done.

## Definition of roadmap completion

This roadmap is complete only when:

- repository layout, package names, CI labels, manifests, and agent guidance
  unambiguously identify Rust as product and Python as reference;
- no production CLI, typed tool, adapter, hook, or archive depends on the Python
  reference tree;
- a supported Cursor workflow performs ordinary managed edits without shell or
  PowerShell command construction;
- selection and candidate tokens remove manual old-text, occurrence, newline,
  and coordinate transfer from the normal path;
- successor proofs eliminate unnecessary same-scope re-reads without allowing
  unseen-scope writes;
- several edits in one file compile to one candidate and one verified
  publication;
- policy-gated deterministic exact replacement safely supports a one-call path;
- stale patch proposals can be resolved only through bounded exact evidence and
  still commit through strict semantics;
- repeated matches require explicit candidate selection and are never guessed;
- all existing encoding, BOM, newline, path, metadata, revision, recovery, and
  post-write verification claims remain certified across supported platforms.

## E8 候选（待讨论，未排期）

以下条目来自 2026-09-18 的 standalone 实测报告（A80），只登记不动代码：

- `diff` 在非 git 目录与会话首次读取快照比较的降级方案。动机：非 git
  工作区现在直接 `not_git_repository`，模型只能整文件重读。风险：会话快照
  的语义与生命周期需要先定义，且可能与 revision 模型产生第二真相源。
- `target_not_found` 的最近邻建议。动机：多缩进、大小写差一类的失误可以
  一次报错就纠正。风险：相似度阈值与响应预算没有现成契约，容易把噪声当
  建议放大误改风险。
- `successor_proof` 与 `selection_token` 瘦身（服务端短引用或压缩）。动机：
  这两串 token 在长路径工作区占据可观的响应预算。风险：短引用需要服务端
  状态或额外撤销机制，与无状态 stdio 设计冲突。测量层已落地（A82 /
  ADR-0067，`docs/telemetry-observability-plan.md`）：边界采样遥测按消费率、
  链式占比、机械重读率与字节占比供数，本条目的去留在数据到位后按该计划的
  决策规则裁定。2026-12 的现场数据（230 个 selection token 零消费）已按
  ADR-0073 裁定：read 的 selection token 改为按需签发（`mint_token`），写结果
  的 `changed_range` 回显超过 2048 字节时只回行号；短引用方案不再推进。
- resolver 窗口可配置或全局搜索模式。动机：偏移超过 10 行的陈旧补丁目前
  只能重写。风险：放宽 ADR-0062 的有界窗口会放大误匹配面，动摇"有界证据"
  的安全论证。
- 面向 MCP 的 `init` 工具，让无配置目录不必回到 shell。动机：
  `config_not_found` 时模型现在无法自愈。风险：配置生成包含扫描与人工审阅
  流程，自动化初始化可能与「提案—审阅」工作流冲突。
- 服务端复合调用（已立项，A83 / ADR-0068）：声明式 `uni_edit_batch` 以步骤间引用在服务端内部
  传递修订凭证，中间读结果与令牌不进模型上下文。动机：原生宿主上链式编辑的凭证往返
  成本实测显著，PTC 实验证实服务端组合可消除该成本但现有宿主均无 PTC。规格与验收见
  `docs/batch-editing-plan.md`。2026-12 按 ADR-0072 改为先在内存里规划全部步骤、
  每个文件只发布一次，`revision_of` 不再带行范围限制。
