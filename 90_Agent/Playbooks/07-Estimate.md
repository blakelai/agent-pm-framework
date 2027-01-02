---
type: "Playbook"
language: "en"
title: "Effort and delivery forecasting"
generated: {"by": "agent:codex", "at": "2026-12-09T20:32:32+08:00"}
---

# Effort and delivery forecasting

Use the Estimates and assumptions section with the exact header `| Role | O | M | P |` even for zh-TW (copy role values from the actual capacity table, see `pm plan --help` for a localized example). Use `| Role | Remaining O | Remaining M | Remaining P |` for remaining work. Record supported role O/M/P estimates and dependencies even when owner is unknown. Keep owner and sprint null until actual assignment. A role is not an owner. Put suggested iterations, dependency order, capacity checks and unresolved prerequisites in a separate advisory plan. Scenario comparison is simulation only.

For a discussion of nominal capacity, cite the project's People rows and the Planning formula together. Include the Project charter ID. Separate traceably confirmed inputs from scenario assumptions. Cite the applicable confirmation with its scope. Use pm plan to check the calendar and assignments. Source demand separately, including omissions and unestimated roles.

Apply the [project authoring checks](../../AGENTS.md#project-authoring) to the resulting records.

Keep the original estimate scope and conditions visible. A re-estimation condition applies only if triggered. Never infer an incremental estimate, including zero. Save a discussion plan for supported packages and leave full cost, commitment and dependent work pending. If an existing decision covers the exact new plan and a future PBI, only request a scoped advisory with a published sibling decision for that PBI. Pin both questions and original evidence, set advisory_only to true, use one heading followed by sourced conditional lines, then inspect the preview before saving. This does not allocate a Sprint.

1. Use the [forecast rules](../../06_Delivery/Planning.md) to check estimate basis, capacity and the common `as_of` date. Ask for missing inputs or external commitments and keep the affected forecast pending.
   In delivery-focused mode, when the request is for sequencing, draft the dependencies and milestones from supplied evidence even if a dated forecast is unavailable. Label scenarios and leave unestablished dates and assignments open. Ask for missing estimates or capacity when the requested delivery decision depends on them.
2. Run `plan` and review overload, dependencies, external waiting and deadlines. Explain options for split, scope, date or allocation, including costs and conditions. Before recalculating, retain the prior forecast and its input versions. For a single move, ask the operator to preview it in Planning. For two or more changed alternatives, follow the [Native Chat handoff](../../tools/README.md#retain-a-forecast-and-record-the-choice).

Show total effort only for compatible, non-overlapping packages with established applicability. Compare each role’s demand with its capacity in the same period, quantify shortfalls and explain feasible alternatives. Without configured iterations, report the unavailable forecast and keep supported sequencing advisory. Separate design choices from gates for real data, pilot and rollout. Record supported decision roles and latest decision points, leaving gaps explicit.

When grouping PBIs for release, check [Planning a release scope](../../agent/Delivery-Workflows.md#planning-a-release-scope) before committing to the grouping.

For every scheduled item, show the supplied estimate or evidence-based calculation. Check remaining effort against availability at the same forecast date. Hand off the basis, conditional options and unscheduled work for team review.

For a BRD-only discussion, identify the BRD in `parents` and cite the actual premises for each effort, period and capacity assertion. Leave unsupported inputs pending. Link PBIs only when the work exists.

For a discussion, leave scheduled items and assignment unset. Cite the inputs for a proposed sequence. Use optional planning_refs only to identify documents under discussion. A reference cannot price the work. Keep each separately estimated subset and remaining unknown visible. Use the Document Authoring Standard calculation slots for native results. Review the assumptions and cited source statement immediately above each slot.
