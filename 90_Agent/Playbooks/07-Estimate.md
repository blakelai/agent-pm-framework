---
type: "Playbook"
language: "en"
title: "Effort and delivery forecasting"
generated: {"by": "agent:codex", "at": "2026-12-09T20:32:32+08:00"}
---

# Effort and delivery forecasting

Record supported role O/M/P estimates and dependencies even when owner is unknown. Keep owner and sprint null until actual assignment. A role is not an owner. Put suggested iterations, dependency order, capacity checks and unresolved prerequisites in a separate advisory plan. Scenario comparison is simulation only.

Apply the [project authoring checks](../../AGENTS.md#project-authoring) to the resulting records.

1. Use the [forecast rules](../../06_Delivery/Planning.md) to check estimate basis, capacity and the common `as_of` date. Ask for missing inputs or external commitments and keep the affected forecast pending.
   In delivery-focused mode, when the request is for sequencing, draft the dependencies and milestones from supplied evidence even if a dated forecast is unavailable. Label scenarios and leave unestablished dates and assignments open. Ask for missing estimates or capacity when the requested delivery decision depends on them.
2. Run `plan` and review overload, dependencies, external waiting and deadlines. Explain options for split, scope, date or allocation, including costs and conditions. Before recalculating, retain the prior forecast and its input versions. For a single move, ask the operator to preview it in Planning. For two or more changed alternatives, follow the [Native Chat handoff](../../tools/README.md#retain-a-forecast-and-record-the-choice).

When grouping PBIs for release, check [Planning a release scope](../../agent/Delivery-Workflows.md#planning-a-release-scope) before committing to the grouping.

For every scheduled item, show the supplied estimate or evidence-based calculation. Check remaining effort against availability at the same forecast date. Hand off the basis, conditional options and unscheduled work for team review.
