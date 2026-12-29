---
name: "pm-workflow"
description: "Coordinate project work across stages and select the relevant project-management Skill for each outcome."
---

# Project workflow entry point

Start from the requested decision or deliverable. Use the [charter](../../../00_Governance/Project.md) for scope decisions and the latest relevant Run when resuming tracked work.

- **Current-state lookup.** Use [pm-agent-tools](../pm-agent-tools/SKILL.md). Finish a standalone lookup with the cited answer and remaining gaps.
- **New business scenario.** Review new materials with intake when needed, then use BRD for the outcome, scope and measurement plan. If discovery is the requested deliverable, stop after checking the BRD and surfacing open decisions. Continue to PRD or backlog when the request includes that work.
- **Change to an approved requirement.** Start with review of the affected baseline and evidence. For an impact assessment, finish with affected IDs, execution pins, options and the decision owner. For a requested revision, follow the [baseline and change procedure](../../../00_Governance/Baselines-and-Changes.md).

For other outcomes, select the relevant row in the [Skills index](../../../90_Agent/Skills-Index.md). Load the selected Skill and Playbook plus the evidence needed for the current decision. At handoff, account for each requested deliverable, its applicability, checked content, saved version and unresolved dependencies. Continue independent drafts while a decision blocks other work. Apply [authoring checks and Run rules](../../../AGENTS.md#project-authoring) to project work. Use the [lifecycle](../../../00_Governance/Workflow.md) when decision ownership or exit evidence is unclear.

When evidence leaves a decision open, use the [clarification round procedure](../../../90_Agent/Evidence-and-Clarification-Policy.md#resolve-an-information-gap).

After a published decision, continue the original request within its authorized targets. For each directly affected draft, read the pinned Question, answer section and independent sources. Verify a current saved revision and an applied review unit for that target before reporting adoption. For indirect dependents, recheck the current upstream revision, EVD and applicable AC. Save each authorized draft independently through its normal review and confirmation gates. Check `pm validate` and `source_review` before using affected dependents. Preserve their historical pins until reassessed. Never reopen a published Question solely because a draft advanced. Keep pending siblings visible. For a partial reply, use only the published section for the confirmed scope. Keep any wider inference separate and continue independently supported deliverables. Use the decision picker for an explicit single-target preview. Leave formal approval and delivery status to governed operations.

For PRD or Backlog delivery, include test design in the same round. Save the first PRD with plain scenario labels, no future IDs or links. Then create evidenced REQs with the saved PRD in parents; no backlink required. Derive TC scope from exact AC mappings. An issue-only bug can have regression cases without REQ credit. An origin-only enabler needs inspectable evidence at completion, not a product TC. For grounded scenarios, once in-scope PBIs have grounded numbered AC, apply the [Backlog test-design procedure](../../../90_Agent/Playbooks/06-Backlog.md#same-round-test-design) before handoff. Report saved case IDs and remaining gaps.
