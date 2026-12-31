---
name: "pm-prd"
description: "Draft a PRD and atomic requirements from business needs, or assess a PRD revision."
pm_agent: {"version": "1", "references": ["../../../90_Agent/Playbooks/05-PRD.md"]}
---

# Product requirements

Read the applicable BRD version, SYS/EVD, glossary and decisions. Read the [Playbook](../../../90_Agent/Playbooks/05-PRD.md) and apply the [project authoring checks](../../../AGENTS.md#project-authoring).

Hand off a linked PRD and verifiable REQs with unresolved constraints.

Include grounded test scenarios with preconditions, actions and expected results. In the same round, save or update draft cases for eligible existing PBI/AC and shared REQ records under the [Backlog procedure](../../../90_Agent/Playbooks/06-Backlog.md#same-round-test-design).

For inherited scope or a new constraint, apply the [direct dependency table](../../../00_Governance/Schema.md#direct-dependencies-and-claims). Trace each REQ to its PRD and each PRD to its BRD.
