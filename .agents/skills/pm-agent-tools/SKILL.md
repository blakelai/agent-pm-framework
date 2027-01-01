---
name: "pm-agent-tools"
description: "Query Vault context and evidence, inspect pinned records, or run a specific deterministic pm-agent command."
pm_agent: {"version": "1"}
---

# PM Agent tools

Identify the target Vault, requested topic or record ID, and authorized source scope first. Use native tools when exposed by the host. For a coding host, run `pm-agent --vault <vault> …`, using the built binary under `agent/target/debug/` when needed.

In ordinary Chat, use search and read with exact returned locators. Call pm with a typed argument object from its exposed schema. Leave settings, imports from external locations, repository changes, sync, baselines, exports and execution records to the operator. No delegated research tool is available in ordinary Chat.

Use document-first lookup within the permitted scope. Cite originals directly or reuse current Evidence after checking its original passages. Submit extraction lines for document archives. Inspect authorized repository snapshots through exact search locators. For restricted files use only the permitted paths. For standalone CLI usage see the [command reference](../../../tools/README.md#native-pm-commands).

For a lookup, return the cited findings and gaps and stop. Standalone CLI lookups run without a Chat session or Run. PM Agent Chat keeps normal execution records. For project authoring, follow the [Vault authoring contract](../../../AGENTS.md#project-authoring) and the relevant capability.

Use `pm trace ID` for direct dependencies, derived lineage and pin diagnostics. Check `pm delivery` for recorded decisions and `pm coverage` for current applicability.

For a reviewed draft from a coding host, use [native document submission](../../../tools/README.md#native-document-submission). Read exact pins, submit complete Markdown and show the returned preview for human confirmation. Never author or edit claim JSON. A read requires no model generation. A write can charge the configured independent reviewer.
