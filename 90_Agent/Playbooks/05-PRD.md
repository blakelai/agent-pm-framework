---
type: "Playbook"
language: "en"
title: "Product requirements"
generated: {"by": "agent:codex", "at": "2026-12-09T20:32:32+08:00"}
---

# Product requirements

Apply the [project authoring checks](../../AGENTS.md#project-authoring) to the resulting records.

1. Inspect the BRD, SYS, Evidence and relevant glossaries. Model scenarios and target workflows. Carry forward the linked BRD decision. Compare process, configuration and integration options when the choice is open or its evidence or constraints change.
2. Save the [first PRD](../../80_Templates/PRD.md) with plain scenario labels, without provisional REQ IDs or future links. Once saved, link from each REQ via parents and supply its evidence. Existing links remain valid. Do not add a reverse link just for traceability: actual local links can introduce clarification dependencies. Use the [record schema](../../00_Governance/Schema.md#pbis-and-verification) to write atomically verifiable REQs with evidence and links to supported designs and contracts. For an example of how a rule is shared across records, see the [procurement example](../../00_Governance/Discovery-and-Prioritization.md#procurement-example).
3. Check normal, rejected, timeout, duplicate, partial-success, compensation and manual paths against evidence. Raise unspecified behavior as questions. Use a timeboxed Spike for unresolved technical questions and [Baselines and changes](../../00_Governance/Baselines-and-Changes.md) for approved content.

For each near-term REQ, identify its business purpose, responsible system and observable result. Check each material exception against evidence. Report missing PBI or test links from the coverage result.

Describe each grounded scenario with its starting conditions, action and observable outcome. If stable PBI/AC and shared REQ records already exist in scope, follow [same-round test design](06-Backlog.md#same-round-test-design). Otherwise keep scenarios in the PRD draft until those records exist. Do not create placeholder IDs or links.
