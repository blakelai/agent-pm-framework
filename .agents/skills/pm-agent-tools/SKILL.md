---
name: "pm-agent-tools"
description: "Query Vault context and evidence, inspect pinned records, or run a specific deterministic pm-agent command."
---

# PM Agent tools

Identify the target Vault, requested topic or record ID, and authorized source scope first. Use native tools when exposed by the host. For a coding host, run `pm-agent --vault <vault> …`, using the built binary under `agent/target/debug/` when needed.

In ordinary Chat, use search and read with exact returned locators. Call pm with a typed argument object from its exposed schema. Leave settings, imports from external locations, repository changes, sync, baselines, exports and execution records to the operator. No delegated research tool is available in ordinary Chat.

For other hosts and legacy sessions with the corresponding tools, use the following routes.

- **Restricted sources.** [Analyze the authorized files directly](../../../tools/README.md#analyze-restricted-sources-directly). Use the registered source and snapshot for a permitted repository. For individual-file scope, use known paths and hashes. Read permitted documents before implementation files, cite versions and lines, and report gaps. This route uses pinned reads in the parent session.
- **Requirements and evidence.** For a Vault-wide lookup, use native `query_context` or `pm-agent --vault <vault> context "<ID or short literal phrase>"`. `context` filters starting notes and `repo` filters captured-file search. Both may return material or related records outside that filter. Use `--include-code` (native `include_code`) for a captured implementation identifier. Check the match basis and relationships, cite supporting paths, hashes and line locators, and surface returned gaps. Reopen only the needed passage with its returned path, hash and coordinates. See [context query](../../../tools/README.md#read-only-context-query).
- **Vault-wide system behavior.** Start with document-only `system_context` or the default CLI context query. Reuse applicable Evidence. For an unresolved implementation question after a permitted Vault-wide lookup, use the [delegation procedure](../../../tools/README.md#delegate-after-a-vault-wide-document-lookup) and resume from the saved Evidence ID.
- **Named PM operation.** Use the native `pm` tool with `command` and `args`, or `pm-agent --vault <vault> pm <command>`. Use `args: ["--help"]` or CLI `--help` for one command’s arguments. Use the [command reference](../../../tools/README.md#native-pm-commands) to check arguments and write effects. For registered materials, use [source discovery](../../../tools/README.md#agent-source-discovery).

For a lookup, return the cited findings and gaps and stop. Standalone CLI lookups run without a Chat session or Run. PM Agent Chat keeps normal execution records. For project authoring, follow the [Vault authoring contract](../../../AGENTS.md#project-authoring) and the relevant capability.

Use `pm trace ID` for direct dependencies, derived lineage and pin diagnostics. Check `pm delivery` for recorded decisions and `pm coverage` for current applicability.
