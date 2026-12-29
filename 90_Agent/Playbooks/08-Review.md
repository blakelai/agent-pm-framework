---
type: "Playbook"
language: "en"
title: "Change and delivery review"
generated: {"by": "agent:codex", "at": "2026-12-09T10:06:16+08:00"}
---

# Change and delivery review

Apply the [project authoring checks](../../AGENTS.md#project-authoring) to the resulting records. Choose the review that answers the request. Report any decision needed, its owner, the needed date when known and the delivery impact of waiting.

| Trigger | Inspect and act | Finish when |
|---|---|---|
| A requirement or approved scope changes | Compare the proposed change with original evidence and the [baseline](../../00_Governance/Baselines-and-Changes.md). Recheck inherited claims, measures, absence claims and exceptions. Sync changed sources as needed. Run `impact` and `coverage`, identify PBI execution pins and identify affected estimates and allocations. | The change owner has the options and differences in scope, effort and dates. For a requested revision, record the Change and update affected planning inputs. Record actual decisions when supplied. |
| Weekly status or Sprint inspection is due | Run `status`. Inspect AC/DoD evidence, unfinished work, overdue items, risks and external waits. For a carryover, update remaining effort and availability at the same forecast date and run `plan` when inputs change. | The PO can inspect the increment and decide ordering. The team can see each blocker, next action and any outstanding owner or date. |
| Business acceptance or a deployment decision is due | Use `delivery` and the [acceptance procedure](../../08_Verification/Acceptance-and-Release.md). Check the selected scope, pinned tests, UAT, cutover, rollback and handover against the requested gate. | The business owner can decide acceptance or the release owner can decide deployment. Identify missing evidence and record each actual event separately. |
| An outcome measurement is due | Compare the BRD target and measurement plan with release scope, observations, costs and external influences using the [benefits procedure](../../09_Operations/Benefits-and-Costs.md). | The business owner has the measured variance or a specific missing input, and can decide the follow-up action or backlog priority. |

For a carryover with a failing test, keep the PBI unfinished. Link the case to its AC and the blocker to the agreed Action. Record supplied owner, due date and remaining estimate at the forecast date. At the next inspection, check the Action and new execution against that PBI.

For a status request, present decisions due first. When coverage lists a draft REQ as unreleased, record it as later work during requirements review. For a release request, assess UAT and release evidence against the pinned scope. Keep external communication within the user's authorization.

Check `pm trace ID` for the affected links. Compare each new claim with its original locator and challenge missing proof on the affected unit. For a release check [candidate and history](../../agent/Delivery-Workflows.md#candidate-and-history).
