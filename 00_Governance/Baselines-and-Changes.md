---
type: "Reference"
language: "en"
title: "Baselines and change"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Baselines and change

## Capture and approve

1. Select the applicable BRD, PRD, REQs and glossaries. Run `baseline` to capture exact copies and a manifest under a new immutable ID.
2. Have decision-makers review the captured scope, evidence and differences. Use the [baseline decision template](../80_Templates/Baseline-Decision.md) to record an actual decision with `decision_type: baseline_approval`, the matching `baseline_id` and `baseline_sha256`, `decided_by`, `decided_at` and `decision_evidence`. Mark `workflow_status: accepted` after the approval occurs.
3. Set `doc_status: approved` and `baseline_id` when current content matches the approved copy. The semantic hash covers properties, version and body, excluding workflow annotations.

## Revise approved content

For substantive edits or translation, preserve the baseline, create a new versioned draft and [Change](../80_Templates/Change.md), and run `impact`. Move existing PBIs to another baseline only after an explicit decision.

`BASELINE_INVALID` flags changed content still marked approved. `NEWER_DRAFT` flags a draft that differs from an execution pin. Review which claims the changes actually affect. Immutable copies stay outside the active catalog. Link organizational approval records when required for identity or signature evidence.
