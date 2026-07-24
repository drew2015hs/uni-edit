# Defer MCP until Phase 1 plugin is validated

## Status

Superseded (2026-07-24 by ADR-0020)

Phase 1 delivers Claude Code hard constraints through plugin hooks plus the Bash `./uni-edit` write path. Phase 2 would add an MCP server as a nicer alternative to Bash, not a replacement for hooks.

We will install and dogfood the plugin first, collect feedback, fix hook and workflow issues, and only then implement MCP. Bash remains the supported write path during this validation window.

MCP and hooks are not duplicates: hooks enforce which paths are allowed; MCP only changes how the allowed path is invoked after the gate.

## Outcome

The plugin was installed, dogfooded in real repositories, and the observed hook,
workflow, output, and onboarding issues were addressed through ADR-0003 through
ADR-0019. The validation condition is therefore satisfied.

ADR-0020 supersedes the scheduling consequence: passing this gate makes MCP
eligible for a separate proposal, but does not approve it or give it priority
over the productization baseline and demand-backed A30-A32 work.