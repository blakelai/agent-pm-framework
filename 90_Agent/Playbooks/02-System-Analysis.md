---
type: "Playbook"
language: "en"
title: "System and integration analysis"
---

# System and integration analysis

Apply [Evidence and Clarification Policy](../Evidence-and-Clarification-Policy.md) whenever information is unclear, missing or conflicting. Ask the user for clarification or relevant material; keep dependent conclusions pending and continue only supported independent work. This condition also applies to the completion criteria below.

1. Read Settings and Language Policy. Start with the [document-first research interface](../../tools/README.md#document-first-system-research). Inspect relevant SYS, Evidence, contracts and captured Wiki excerpts. Check the question, bounded context, scope and snapshot before reusing a finding. Cite its ID and source version.
2. For a remaining implementation gap, define a question, the missing fact, research steps, repository snapshot and files. Delegate each independent question to a research worker. Check registration, exclusions, revision and unfinished Wiki generation. Request a new capture only when the required version or scope is missing. Resume analysis from the worker's saved draft Evidence, or carry its unresolved gap forward. Keep documented behavior, implementation observations, test definitions and executed results distinct.
3. Trace normal, rejected, duplicate, timeout, partial-success and manual-recovery paths. Use the [integration checklist](../../03_Systems/Integration-Review.md) for cross-repository responsibilities, data and state changes.
4. Record current behavior and gaps in SYS. Express desired product behavior in PRD/REQ. Record Wiki/code contradictions as questions rather than assuming the newer-looking description is correct.

Complete when important current-state claims are located, affected repositories have explicit responsibilities and interfaces, and unknowns have a verification approach. Run validate.
