---
name: "pm-intake"
description: "Register new or changed Inbox material, inspect an extraction gap or locate a source claim."
pm_agent: {"version": "1", "references": ["../../../90_Agent/Playbooks/01-Intake.md"]}
---

# Material intake and evidence

From the Vault root run `pm-agent --vault . pm intake`; in native Chat call `pm` with command `intake` and an empty args object. Inspect each file result within the authorized scope. Read the [Playbook](../../../90_Agent/Playbooks/01-Intake.md) and apply the [project authoring checks](../../../AGENTS.md#project-authoring).

Hand off source IDs, located claims and extraction or review gaps. Placement records source intake; claims need independent review.
