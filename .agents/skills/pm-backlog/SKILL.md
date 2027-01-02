---
name: "pm-backlog"
description: "Split a requirement or technical gap into PBIs, acceptance criteria and dependencies."
pm_agent: {"version": "1", "references": ["../../../90_Agent/Playbooks/06-Backlog.md"]}
---

# Backlog and acceptance

Use the REQ, PRD and applicable baseline or technical question. Read the [Playbook](../../../90_Agent/Playbooks/06-Backlog.md) and apply the [project authoring checks](../../../AGENTS.md#project-authoring).

Hand off typed PBIs with AC mappings, dependencies and explicit readiness gaps.

Include saved or reused draft test cases for eligible AC in this round. For multiple satisfied requirements supply `ac_requirements` on the PBI. Pin the owner and list `covers_ac` on each new case. Check the affected AC mappings with `pm coverage` before handoff.

Use `pm trace ID` on changed inputs. Derive the PRD from an unambiguous satisfied REQ. For technical work inspect the actual origin and define observable acceptance and DoD.
