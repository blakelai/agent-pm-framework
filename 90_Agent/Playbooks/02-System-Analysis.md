---
type: "Playbook"
language: "en"
title: "System and integration analysis"
generated: {"by": "agent:codex", "at": "2026-12-05T13:40:33+08:00"}
---

# System and integration analysis

Follow the [Vault authoring contract](../../AGENTS.md#project-authoring).

1. Start with [document-first research](../../tools/README.md#document-first-system-research). Inspect authorized SYS, Evidence, contracts and Wiki passages. Reuse findings only when question, context, scope and snapshot match. Cite the Evidence ID and source version.
2. Check registration, exclusions, revision and Wiki generation status. Request a new capture when the required scope or version is missing. For restricted sources, [analyze the permitted files directly](../../tools/README.md#analyze-restricted-sources-directly). For remaining gaps after a permitted Vault-wide lookup, use the research interface to scope an assignment and resume from its saved Evidence or unresolved gap.
3. Use the [integration checklist](../../03_Systems/Integration-Review.md) to trace responsibilities, data and state transitions. Keep test definitions distinct from executions. Record current behavior and gaps in SYS, desired behavior in PRD or REQ, and Wiki and code contradictions as questions.

Check that current-state claims have locators, ownership and interfaces are explicit, and each unknown has a verification approach.
