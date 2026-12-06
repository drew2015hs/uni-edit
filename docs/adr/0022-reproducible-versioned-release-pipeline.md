# ADR-0022: Gate releases on one version and reproducible package artifacts

## Status

Accepted (2026-07-24; amended 2026-12-06 for the build-backend pins, A106)

## Context

Audit item A33 found that the repository had no CI before S3.0.1, no license or
release contract, a minimally described Python package, ignored-output gaps,
and five manually duplicated version declarations.

The project has two distribution shapes:

- a Python wheel/sdist containing the `uni-edit` CLI;
- repository/plugin sources containing Claude, Cursor, and OpenCode adapters.

Adapter manifests require literal versions, so eliminating every mirror is not
practical. Leaving all values authoritative would allow silent drift.

The current remote does not establish a public package-registry policy or
credentials. Publishing to a registry as a side effect of adding CI would be a
separate product and security decision.

## Decision

Use `src/uni_edit/__init__.py::__version__` as the one authoritative version.

- Setuptools reads that value dynamically for wheel and sdist metadata.
- `package.json`, the Claude plugin/marketplace manifests, and the Cursor
  manifest remain required mirrors.
- `scripts/release_checks.py` rejects mirror drift, a static Pyproject version,
  invalid package contents, an inexact tag, or non-reproducible repeat builds.
- `uni-edit --version` exposes the authoritative value to users and smoke tests.

Adopt MIT licensing and complete the Python metadata with supported Python,
audience, operating-system, topic, and typing classifiers. Pin the PEP 517
backend, wheel builder, quality tools, and release tools used by CI. Include a
`py.typed` marker, keep repository-only tests out of distribution artifacts,
and ignore local cache/build outputs.

Use one GitHub Actions workflow:

1. quality runs Ruff, strict Mypy, and unit tests on Python 3.12;
2. package smoke installs and invokes the wheel path on Linux, macOS, and
   Windows at the supported Python floor;
3. build creates wheel and sdist twice with the commit timestamp as
   `SOURCE_DATE_EPOCH`, normalizes nondeterministic sdist owner/time archive
   metadata, compares hashes, inspects contents, runs Twine, and installs and
   smokes both artifact types;
4. release runs only for an exact `v<authoritative-version>` tag, after every
   preceding job succeeds, and attaches the checked artifacts to a repository
   release.

The workflow does not publish to PyPI or another package registry.

## Consequences

- A version bump has one authoritative edit and four checked manifest mirrors;
  drift fails locally and in CI.
- Builds are inspectable and repeatable under a pinned toolchain, fixed epoch,
  and deterministic sdist archive metadata.
- The minimum supported platform claim is exercised by installed-package smoke
  tests rather than assuming the development runner works on every shell.
- Creating a repository release is explicit: a matching tag must be pushed.
- Registry publication can later be proposed with ownership, namespace,
  signing, and credential decisions rather than being silently enabled.

## Alternatives considered

### Use Git tags as the only version source

Rejected. It would require an additional runtime/build dependency such as
setuptools-scm and would make plugin development archives harder to version.

### Generate and overwrite all manifests during release

Rejected. A release script that directly rewrites managed repository files
would conflict with uni-edit's own controlled-write policy. Checked mirrors are
safer and reviewable.

### Publish to PyPI from the first release workflow

Deferred. Trusted publishing is preferable to long-lived credentials, but the
package namespace and public-release intent have not been established.

### Claim reproducibility after a single successful build

Rejected. S3.0.2 builds twice with a fixed epoch and compares artifact names
and SHA-256 hashes before release.

## Amendment (2026-12-06, A106)

The pinned build backend was `setuptools==69.5.1` with `wheel==0.43.0`. Those
versions are affected by five published advisories (GHSA-cx63-2mw6-8hw5,
GHSA-5rjg-fvgr-3xxf, GHSA-h35f-9h28-mq5c, GHSA-xmj3-9gf7-h52w for setuptools;
GHSA-8rrh-rw8j-w5fx for wheel). The vulnerable paths - easy_install downloads,
`PackageIndex`, the `wheel unpack` command line - are not used here: the
backend builds the reference package in an isolated environment and its output
is a test oracle, not the product. The pins still appear in the dependency
graph that every visitor's security tooling reports.

The pins are now `setuptools==84.2.1` and `wheel==0.48.0`. The project
metadata did not change: setuptools 84 accepts the `license` table form and
the MIT classifier, the wheel metadata still carries `License-File: LICENSE`,
and the license text moved from the wheel root into
`<dist-info>/licenses/LICENSE`, which the member checks already match by
suffix. A local double build with a fixed epoch produced identical hashes.
