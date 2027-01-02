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
3. Cover confirmed normal and exception behavior with AC and linked test designs before resolving sizing. Prefer one product item for one outcome. Missing estimate inclusion does not make behavior unknown. Keep separate proposed work unestimated and unassigned when necessary. Never infer a missing behavior from an estimate.
4. Record dependencies and external readiness. For supported role O/M/P estimates include estimator, date and assumptions. Leave unknown effort explicit and retain completed designs. Use [Planning](../../06_Delivery/Planning.md) for unscheduled work and unknown effort.

If only a PBI’s REQ mapping changed, rerun `coverage` and inspect the affected REQ and AC links. Confirm that near-term work is understandable, estimable and verifiable, with justified types, origins and dependencies.

## Same-round test design

1. Run `pm coverage`. Check `pbi_design` by PBI ID. Resolve each AC through the PBI’s `ac_requirements` or single satisfied requirement. An origin-only enabler has no applicable product TC; verify its technical outcome with acceptance and DoD evidence at completion. Do not invent satisfies or a requirement to fill a report. For each in-scope PBI, compare its current numbered AC and mapped REQ with the report’s `acceptance_criteria` entries. Read mapped cases: a link alone cannot show that a changed expectation is still tested.
2. Reuse a matching design. For an uncovered or changed grounded AC, save or update a draft [TestCase](../../80_Templates/TestCase.md) in this round. Specify preconditions and data, actions and observable expected results. One case may exercise several AC. For each applicable flow record initial values, compare preserved fields after each action and check for forbidden side effects against the original state. Trace cross-flow expectations to a supporting REQ for that scope. Report uncovered behavior even if all IDs match. List the owning criteria on the TC, e.g. `covers_ac: ["PBI-001#AC-01"]`. Pin the current PBI. Omit derived requirements. Cite originals for new claims. Keep preview and approval gates for each write.
3. Rerun `pm coverage` after saving. Hand off the actual PBI/AC → TC IDs; report eligible work still missing a saved case as incomplete. Keep existing PBI-side legacy mappings intact. Never add reverse links just to fill the report. A designed case supplies no execution, acceptance or release evidence.
4. For an unresolved expectation, identify the affected AC and missing decision; continue independent designs. Test issue-only bugs against their actual AC and report zero REQ coverage. Do not invent a REQ, an expected result or a forward link. Design gaps do not block unrelated provisional documents or conditional planning.

Use `satisfies` as the direct product link. Omit a uniquely derived PRD. For a bug, enabler or spike, inspect the actual typed origin and record measurable acceptance and DoD. Use a regression case for a bug. An origin-only technical outcome confers no requirement coverage.
