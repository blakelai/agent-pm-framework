---
name: "pm-agent-tools"
description: "Query Vault context and evidence, inspect pinned records, or run a specific deterministic pm-agent command."
---

# PM Agent tools

Use the target Vault root and the actual topic, record ID or requested command. Use native tools when exposed by the host. For a coding host, run `pm-agent --vault <vault> …`, using the built binary under `agent/target/debug/` when needed.

- **Requirements and evidence.** For a Vault-wide lookup, use native `query_context` or `pm-agent --vault <vault> context "<ID or short literal phrase>"`. `context` filters starting notes and `repo` filters captured-file search. Both may return material or related records outside that filter. Use `--include-code` (native `include_code`) for a captured implementation identifier. Check the match basis and relationships, cite supporting paths, hashes and line locators, and surface returned gaps. Reopen only the needed passage with its returned path, hash and coordinates. See [context query](../../../tools/README.md#read-only-context-query).
- **Restricted sources.** For one permitted source or repository, use its registered ID in [source discovery](../../../tools/README.md#agent-source-discovery), then read the permitted paths at their hashes. If only specific files are permitted, read those known paths and verify their hashes directly.
- **Current system behavior.** For a Vault-wide lookup, start with document-only `system_context` or the default CLI context query. Reuse applicable Evidence. For an unresolved implementation question, use the [research interface](../../../tools/README.md#document-first-system-research) within the authorized scope and resume from the saved Evidence ID.
- **Named PM operation.** Use the native `pm` tool with `command` and `args`, or `pm-agent --vault <vault> pm <command>`. Use `args: ["--help"]` or CLI `--help` for one command’s arguments. Use the [command reference](../../../tools/README.md#native-pm-commands) to check arguments and write effects. For registered materials, use [source discovery](../../../tools/README.md#agent-source-discovery).

For a lookup, return the cited findings and gaps and stop. Standalone CLI lookups run without a Chat session or Run. PM Agent Chat keeps its selected stage and normal execution records. For project authoring, follow the [Vault authoring contract](../../../AGENTS.md#project-authoring) and the relevant capability.
