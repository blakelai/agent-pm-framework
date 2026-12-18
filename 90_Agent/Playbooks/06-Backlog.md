---
type: "Playbook"
language: "en"
title: "Backlog and acceptance"
generated: {"by": "agent:codex", "at": "2026-12-09T07:20:26+08:00"}
---

# Backlog and acceptance

Apply the [project authoring checks](../../AGENTS.md#project-authoring) to the resulting records.

1. Split vertically by verifiable outcome, including required integration, authorization and testing. Have the team confirm that near-term items fit a Sprint.
2. Use the [work-type and acceptance contract](../../00_Governance/Schema.md#pbis-and-verification) for origins, status evidence and execution pins. Start at `proposed`. Use the [PBI template](../../80_Templates/PBI.md) when drafting. Give each item stable AC IDs and each Spike a measurable learning outcome.
3. Record dependencies, external readiness and role O/M/P estimates with estimator, date and assumptions. Use [Planning](../../06_Delivery/Planning.md) for unscheduled work and unknown effort.

If only a PBI’s REQ mapping changed, rerun `coverage` and inspect the affected REQ and AC links. Confirm that near-term work is understandable, estimable and verifiable, with justified types, origins and dependencies.

Test designs record PBI-scoped acceptance links in TC front matter: `covers_ac: ["PBI-001#AC-01"]`. Use `pm coverage` to inspect reverse coverage without editing the PBI. Execution evidence is still required for completion.
