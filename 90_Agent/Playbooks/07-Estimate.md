---
type: "Playbook"
language: "en"
title: "Effort and delivery forecasting"
generated: {"by": "agent:codex", "at": "2026-12-09T20:32:32+08:00"}
---

# Effort and delivery forecasting

Follow the [Vault authoring contract](../../AGENTS.md#project-authoring).

1. Use the [forecast rules](../../06_Delivery/Planning.md) to check estimate basis, capacity and the common `as_of` date. Ask for missing inputs or external commitments and keep the affected forecast pending.
   In delivery-focused mode, when the request is for sequencing, draft the dependencies and milestones from supplied evidence even if a dated forecast is unavailable. Label scenarios and leave unestablished dates and assignments open. Ask for missing estimates or capacity when the requested delivery decision depends on them.
2. Run `plan` and review overload, dependencies, external waiting and deadlines. Explain options for split, scope, date or allocation, including costs and conditions. Before recalculating, retain the prior forecast and its input versions. For a single move, ask the operator to preview it in Planning. For two or more changed alternatives, follow the [Native Chat handoff](../../tools/README.md#retain-a-forecast-and-record-the-choice).

When grouping PBIs for release, check [Planning a release scope](../../agent/Delivery-Workflows.md#planning-a-release-scope) before committing to the grouping.

Check that scheduled estimates have supplied inputs or an explicit evidence-based method, and that remaining effort and availability share a time basis. Record the forecast basis for team review.
