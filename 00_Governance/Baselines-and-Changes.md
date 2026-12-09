---
type: "Reference"
language: "en"
title: "Baselines and change"
generated: {"by": "agent:codex", "at": "2026-12-09T10:06:16+08:00"}
---

# Baselines and change

## Capture and approve

1. Select the applicable BRD, PRD, REQs and glossaries. Run `baseline` to capture exact copies and a manifest under a new immutable ID.
2. Have decision-makers review the captured scope, evidence and differences. Use the [baseline decision template](../80_Templates/Baseline-Decision.md) to record an actual decision with `decision_type: baseline_approval`, the matching `baseline_id` and `baseline_sha256`, `decided_by`, `decided_at` and `decision_evidence`. Mark `workflow_status: accepted` after the approval occurs.
3. Set `doc_status: approved` and `baseline_id` when current content matches the approved copy. The semantic hash covers properties, version and body, excluding workflow annotations.

## When approval is withdrawn

When the authorized decision-maker withdraws approval, preserve the accepted decision and the captured files. Record the actual withdrawal in a separate decision with a new ID, decision_type `baseline_approval`, the original baseline_id and manifest hash, workflow_status `rescinded`, the actor, event time and decision evidence. Link the earlier decision and state the reason and scope. A recorded withdrawal invalidates approval for that entire baseline ID.

For example, if a routing rule loses approval during implementation, find PBIs whose baseline_id equals the withdrawn ID, including ready and in-progress work. Run `validate`, inspect the linked tests, UAT and releases with `delivery`, and identify which pending decisions depend on the rule. Report affected historical records with their original pins. Keep dependent acceptance and release decisions pending.

If work needs a replacement execution basis, follow the change procedure below, capture a new baseline ID and obtain approval for its exact manifest. Record the explicit decision authorizing each affected PBI to move. Recheck AC mappings, version-matched test evidence, coverage and release scope after the move.

## Revise approved content

For substantive edits or translation, preserve the baseline, create a new versioned draft and [Change](../80_Templates/Change.md), and run `impact`. Move existing PBIs to another baseline only after an explicit decision.

`BASELINE_INVALID` flags changed content still marked approved. `NEWER_DRAFT` flags a draft that differs from an execution pin. Review which claims the changes actually affect. Immutable copies stay outside the active catalog. Link organizational approval records when required for identity or signature evidence.
