---
name: "pm-workflow"
description: "Coordinate project work across stages and select the relevant project-management Skill for each outcome."
---

# Project workflow entry point

Use the complete Vault three levels above this file. Follow [AGENTS](../../../AGENTS.md) for project authoring, evidence, checks and Run records.

1. Identify the requested outcome and affected records. Read the [project charter](../../../00_Governance/Project.md) for scope decisions and the latest relevant Run when resuming tracked work.
2. Select the next capability from the [Skills index](../../../90_Agent/Skills-Index.md). Load its Skill and Playbook, then retrieve only the upstream evidence and downstream records needed for that outcome. Switch capabilities when the work crosses a stage boundary.
3. Check each requested artifact and record the outcome using the Vault's authoring contract. Use the [lifecycle](../../../00_Governance/Workflow.md) when the work depends on stage criteria or decision ownership.
