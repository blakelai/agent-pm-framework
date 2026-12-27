---
type: "Reference"
language: "en"
title: "Skills and Playbooks"
generated: {"by": "agent:codex", "at": "2026-12-09T07:30:12+08:00"}
---

# Skills and Playbooks

Select the row whose handoff answers the request. Stop there unless another deliverable was requested. Use the [charter](../00_Governance/Project.md) to identify the actual decision-maker when a decision is due.

| When to use | Skill and method | Minimum handoff | Who acts next |
|---|---|---|---|
| Work crosses stages | [pm-workflow](../.agents/skills/pm-workflow/SKILL.md) · [Lifecycle](../00_Governance/Workflow.md) | Checked outcome, remaining decisions and affected IDs | Owner of the next decision |
| A lookup or named PM command answers the request | [pm-agent-tools](../.agents/skills/pm-agent-tools/SKILL.md) · [Tool manual](../tools/README.md) | Cited answer and gaps, or command result | Requester uses the result |
| New source material arrives | [pm-intake](../.agents/skills/pm-intake/SKILL.md) · [Intake](Playbooks/01-Intake.md) | Source, located claims used and review gaps | Reviewer checks the cited scope |
| Current behavior or an interface is uncertain | [pm-system-analysis](../.agents/skills/pm-system-analysis/SKILL.md) · [System analysis](Playbooks/02-System-Analysis.md) | Versioned finding or bounded gap | System or data owner resolves disputed behavior |
| A term changes meaning across contexts | [pm-language](../.agents/skills/pm-language/SKILL.md) · [Language](Playbooks/03-Language.md) | Context definition and evidence or open meaning | Domain owner confirms disputed meaning |
| Business value or scope needs definition | [pm-brd](../.agents/skills/pm-brd/SKILL.md) · [BRD](Playbooks/04-BRD.md) | BRD scope, outcomes and measurement basis or plan | Business owner sets outcome, PO orders work |
| A business need requires product behavior | [pm-prd](../.agents/skills/pm-prd/SKILL.md) · [PRD](Playbooks/05-PRD.md) | PRD and linked, verifiable near-term REQs | Product owner resolves behavior trade-offs |
| Work needs an executable slice | [pm-backlog](../.agents/skills/pm-backlog/SKILL.md) · [Backlog](Playbooks/06-Backlog.md) | Typed PBI, acceptance criteria and dependencies | Team assesses readiness, PO orders items |
| Effort, capacity or dates have changed | [pm-estimate](../.agents/skills/pm-estimate/SKILL.md) · [Forecast](Playbooks/07-Estimate.md) | Forecast and options, or missing inputs | Team confirms effort, resource owner decides allocation |
| Change, iteration, release or benefits need review | [pm-review](../.agents/skills/pm-review/SKILL.md) · [Review](Playbooks/08-Review.md) | Findings, affected work and decision needed | Follow the decision role for the selected review |

Skills live under `.agents/skills`. If the host omits a Skill, open its linked file directly. In native Chat, select one or more methods with leading `$skill-name` tokens for the current task. The session stage supplies the default when no Skill is selected. Use a new, explicitly scoped task for prerequisite writes, then resume the original session. For a selected decision draft, use its published decision and exact target only. Keep prerequisite writes separate. Check adoption per target against the current reviewed save. Formal approval requires its own event.
