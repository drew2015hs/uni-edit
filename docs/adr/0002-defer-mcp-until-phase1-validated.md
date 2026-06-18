# Defer MCP until Phase 1 plugin is validated

Phase 1 delivers Claude Code hard constraints through plugin hooks plus the Bash `./uni-edit` write path. Phase 2 would add an MCP server as a nicer alternative to Bash, not a replacement for hooks.

We will install and dogfood the plugin first, collect feedback, fix hook and workflow issues, and only then implement MCP. Bash remains the supported write path during this validation window.

MCP and hooks are not duplicates: hooks enforce which paths are allowed; MCP only changes how the allowed path is invoked after the gate.