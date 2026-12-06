# Security policy

## Supported versions

Security fixes are made on the latest release.

## Reporting a vulnerability

Report it privately through GitHub:
<https://github.com/drew2015hs/uni-edit/security/advisories/new>.
Please do not open a public issue for a vulnerability.

Include the version (`uni-edit --version`), the platform, and the smallest
input that shows the problem. The project has one maintainer, so there is no
guaranteed response time.

## What counts

uni-edit writes files on behalf of AI agents. These are security problems:

- a write that lands outside the configured project root, through a symlink
  or any other path;
- a write to a managed path that succeeds without the `expect_hash` of the
  revision it replaces;
- input that makes a command overwrite or delete a file other than its target;
- a native write that the Claude Code hooks are documented to block and do not.

These are documented limits, not vulnerabilities:

- The shell hook recognizes write commands by heuristics. It is a guardrail,
  not a sandbox.
- Concurrent modification is detected in user space, which narrows the race
  window and does not remove it.
- Telemetry is off unless `UNI_EDIT_TELEMETRY` is set. It records no file
  content and stays on the local machine.
