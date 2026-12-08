---
type: "Reference"
language: "en"
title: "Skills and Playbooks"
generated: {"by": "agent:codex", "at": "2026-12-05T07:53:52+08:00"}
---

# Skills and Playbooks

Skills live under `.agents/skills` and use the complete Vault. Discovery depends on the host. If a Skill is missing from the host's catalog, open its `SKILL.md` directly.

Choose the Skill that matches the requested outcome. Follow the [Vault authoring contract](../AGENTS.md#project-authoring) when writing project records.

| Task | Skill | Canonical method |
|---|---|---|
| Coordinate project work across stages | [pm-workflow](../.agents/skills/pm-workflow/SKILL.md) | [Workflow](../00_Governance/Workflow.md) |
| Look up evidence or run a deterministic Vault command | [pm-agent-tools](../.agents/skills/pm-agent-tools/SKILL.md) | [Tool manual](../tools/README.md) |
| Import and review materials | [pm-intake](../.agents/skills/pm-intake/SKILL.md) | [Intake](Playbooks/01-Intake.md) |
| Document current systems and integrations | [pm-system-analysis](../.agents/skills/pm-system-analysis/SKILL.md) | [System analysis](Playbooks/02-System-Analysis.md) |
| Define project terminology and code mappings | [pm-language](../.agents/skills/pm-language/SKILL.md) | [Ubiquitous Language](Playbooks/03-Language.md) |
| Define business goals and scope | [pm-brd](../.agents/skills/pm-brd/SKILL.md) | [BRD](Playbooks/04-BRD.md) |
| Specify product behavior and atomic requirements | [pm-prd](../.agents/skills/pm-prd/SKILL.md) | [PRD](Playbooks/05-PRD.md) |
| Split work and define acceptance criteria | [pm-backlog](../.agents/skills/pm-backlog/SKILL.md) | [Backlog](Playbooks/06-Backlog.md) |
| Estimate effort and forecast delivery | [pm-estimate](../.agents/skills/pm-estimate/SKILL.md) | [Forecasting](Playbooks/07-Estimate.md) |
| Review changes, project status or release readiness | [pm-review](../.agents/skills/pm-review/SKILL.md) | [Review](Playbooks/08-Review.md) |

Edit the visible Playbooks in Obsidian; avoid duplicating methods inside Skills. See [usage examples](https://github.com/blakelai/agent-pm-framework/blob/main/90_Agent/Working-with-Agents.md) and [evaluation method](https://github.com/blakelai/agent-pm-framework/blob/main/90_Agent/Evals/Evaluation-Method.md).
