---
type: "Playbook"
language: "en"
title: "Product requirements"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Product requirements

Follow the [Vault authoring contract](../../AGENTS.md#project-authoring).

1. Inspect the BRD, SYS, Evidence and relevant glossaries. Model scenarios and target workflows. Compare process changes, existing configuration and custom integration.
2. Keep overall behavior in the PRD. Use the [record schema](../../00_Governance/Schema.md#pbis-and-verification) to write atomically verifiable REQs with evidence and links to supported designs and contracts.
3. Check normal, rejected, timeout, duplicate, partial-success, compensation and manual paths against evidence. Raise unspecified behavior as questions. Use a timeboxed Spike for unresolved technical questions and [Baselines and changes](../../00_Governance/Baselines-and-Changes.md) for approved content.

Check that near-term REQs are verifiable, significant exceptions have supported handling, and business purpose and system responsibility are traceable. Surface missing PBIs or tests in coverage.
