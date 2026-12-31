---
name: "pm-workflow"
description: "Coordinate project work across deliverables and select the relevant project-management Skill for each outcome."
pm_agent: {"version": "1"}
---

# Project workflow entry point

For ordinary questions, answer directly. For project work choose a registered method for the requested outcome. In native Chat call `read` with a skill target. In other hosts open the linked Skill in the [Skills index](../../../90_Agent/Skills-Index.md). Follow its Playbook and [authoring checks](../../../AGENTS.md#project-authoring). Use only authorized evidence.

Use pm-agent-tools for lookups, pm-intake for new materials, pm-system-analysis for current behavior and pm-language for terms. Choose pm-brd for business scope, pm-prd for product behavior and REQs, pm-backlog for PBIs, AC and test design, pm-estimate for forecasts or pm-review for impact. Switch when the work changes. Stop at the requested outcome.

Before dependent work and handoff, apply the [completion check](../../../90_Agent/Evidence-and-Clarification-Policy.md#completion). Check the confirmed section, affected targets and per-target review receipts before reporting adoption. Preserve unresolved scope and historical evidence. For requested test design, map each case to the actual AC. Report saved versions and remaining gaps.
