---
type: "Reference"
language: "en"
title: "Acceptance, release and operations"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Acceptance, release and operations

## Verification and UAT

Trace each requirement through its PBI, numbered AC, test case and actual execution. Use [Schema](../00_Governance/Schema.md#pbis-and-verification) for test versions and evidence. Business owners define UAT scenarios, measures and how to handle remaining defects. Check migration totals, rejected records, repeatability and rehearsal. Match security, access and integration evidence to their risks.

## Cutover and handover

Plan the release window, owner, dependencies, cutover steps, checkpoints, communications and go/no-go decision. Define rollback triggers, procedure, data impact and owners. Hand over monitoring, support, runbooks, incident escalation, training and known limitations.

## Recorded outcome

Use the [delivery evidence gates](../agent/Delivery-Workflows.md#workflow-checks) to record actual scope, PBIs and test runs. Keep done, UAT acceptance and release distinct. Review post-release incidents and outcome measures and feed the findings into the backlog.

For a test-design request during PRD or Backlog work, use [same-round test design](../90_Agent/Playbooks/06-Backlog.md#same-round-test-design). Design grounded cases even when samples, access or an environment are unavailable. Record what the operator will need before running them and leave execution pending. For an execution or release review, inspect the actual run evidence separately.
