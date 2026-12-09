---
type: "Reference"
language: "en"
title: "Discovery and prioritization"
generated: {"by": "agent:codex", "at": "2026-12-09T10:06:16+08:00"}
---

# Discovery and prioritization

## Current workflow

Identify the sponsor, business and process owners, users, approvers, system and data owners, and operational support. Trace triggers, inputs, decisions, pain, workarounds, volumes, exceptions and constraints. Distinguish reported pain from supported deductions about its causes. Attribute conflicting accounts to their sources.

## Outcomes and solution options

Define target outcomes, current baselines, measurement method, owner and observation window. Keep unknown metrics as pending with a measurement plan. Compare process simplification, configuration, manual controls and software changes before selecting a solution.

## Prioritization

Order candidate outcomes by impact, urgency, risk reduction, confidence, effort and dependencies. Record the PO or sponsor's actual trade-off and its scope, exclusions, assumptions, hard constraints and decision owners. Refine the next valuable slice and revisit ordering when evidence changes.

## Procurement example

Synthetic example for authoring. Suppose a PO prioritizes correct routing of high-value purchases and defers notification changes. The BRD links that Decision and gives the goal “Reduce misrouted requests” its own heading. Its Benefit draft links back to that heading and defines the numerator, denominator, data source, owner and observation window with the business owner. Link the draft from the goal. Keep targets and actual values pending until supplied.

| Record | What the author maintains |
|---|---|
| PRD | Describe the requester, first approver and conditional second approval. Link the routing REQ and the selected BRD scenario. |
| REQ | Own the verifiable comparison, monetary basis, threshold and equality behavior. Cite the confirmed policy and version. An unanswered threshold question keeps the dependent rule pending. |
| PBI AC | Link the REQ through satisfies. State the observable result for the slice, such as recording the required approvals in order. Pin the approved baseline when ready. |
| TestCase | Link the REQ. If the confirmed rule is “above T” on integer amounts, instantiate T−1, T and T+1 from that version. Expect the second approval only for T+1. |

When policy changes, revise the REQ through the baseline procedure, inspect the linked scenario and AC, and update the boundary data and expected outcomes for the new version. Preserve earlier executions against their original fingerprints.
