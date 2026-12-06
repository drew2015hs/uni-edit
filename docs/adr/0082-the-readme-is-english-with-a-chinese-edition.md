# ADR-0082: The README is English, with a Chinese edition

## Status

Accepted (2026-12-06)

## Context

The repository was published on 2026-12-05 with a README written in Chinese.
`README.md` is the page that GitHub, MCP registries, skill and plugin
directories and readers arriving from a link show first, and it is also the
`README.md` inside every native archive. A reader who does not read Chinese
could not tell what the project does or how to install it.

The README also lacked what a first-time reader needs to try the product:
the MCP server entry, the Claude Code plugin commands, and a trial that takes
less than a minute. Several figures in it had gone stale.

## Decision

`README.md` is English. `README.zh-CN.md` is the Chinese edition with the
same sections in the same order, and each links to the other in its first
lines. A change to one is made to the other in the same commit.
`scripts/docs_checks.py` treats both as current documents.

Both open with `docs/assets/demo.svg`, a figure built from a recorded
session: a one-line edit of a GBK file with CRLF line endings, once through a
UTF-8 round trip and once through uni-edit. The figure shows real command
output, shortened only where an ellipsis marks it.

The native archives keep carrying `README.md` only.

Other documents stay in the language they were written in. The ADRs, the
register and the skills are English; the integration guide and the
architecture notes are Chinese. `CONTRIBUTING.md` and `SECURITY.md` are
English.

## Consequences

- The two READMEs can drift. Nothing checks that they say the same thing.
- A reader of the English README who follows a link into the integration
  guide lands on Chinese text; the README says so at the link.
- The Chinese edition is no longer part of the archives.

## Alternatives considered

### Keep the Chinese README and add `README.en.md`

Rejected. Directories and registries read `README.md`, and a visitor who
cannot read the first screen does not look for a second file.

### One bilingual file

Rejected. Each reader would scroll past the half they cannot use.
