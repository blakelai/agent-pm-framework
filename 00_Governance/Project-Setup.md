---
type: "Reference"
language: "en"
title: "Project setup"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Project setup

## Set up the workspace

1. Copy or clone the complete starter to a dedicated project workspace, including `.agents`.
2. Choose the [project language](Language-Settings.md) and complete the [charter](Project.md) with confirmed facts and explicit open decisions.
3. Register and capture permitted repositories using [OpenWiki integration](../03_Systems/OpenWiki-Integration.md). Review local repository paths after moving the workspace.

## Establish the first project records

1. Use the [intake Playbook](../90_Agent/Playbooks/01-Intake.md) to review materials and update the [source index](../01_Sources/Source-Index.md).
2. Create the project glossaries and [context map](../CONTEXT-MAP.md). Use the [Skills index](../90_Agent/Skills-Index.md) and `80_Templates` to draft the BRD, PRD, atomic requirements and first verifiable PBIs.
3. Set `as_of` in [Planning](../06_Delivery/Planning.md). Supply actual [iterations](../06_Delivery/Iterations.md) and remaining [people allocations](../06_Delivery/People.md), including allocations to other projects.

## Review the first delivery scope

Run `validate` and `coverage`, then `plan` once its inputs exist. Review gaps with accountable owners. Use [Baselines and changes](Baselines-and-Changes.md) for candidate capture and actual approval decisions.

Keep project data, Runs under `90_Agent/Runs` and generated reports under `90_Agent/Reports` or `06_Delivery/Plan-Report.md` in the project workspace. Framework contributions contain reusable changes and tests.
