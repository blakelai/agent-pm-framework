---
type: "Reference"
language: "en"
title: "Project management lifecycle"
generated: {"by": "agent:codex", "at": "2026-12-09T07:20:26+08:00"}
---

# Project management lifecycle

Advance by business scenario or vertical outcome. Refine work as it approaches delivery. Use the [Skills index](../90_Agent/Skills-Index.md) for methods and the [evidence policy](../90_Agent/Evidence-and-Clarification-Policy.md) for gaps that affect a stage.

```mermaid
flowchart TD
 A[Project intent and stakeholders] --> B[Sources and current-state evidence]
 B --> C[BRD outcomes and scope]
 C --> D[PRD and atomic REQ]
 S[OpenWiki and code] --> T[System analysis and contracts]
 T --> D
 L[Context glossary] --> C
 L --> D
 D --> P[Typed PBIs and estimates]
 P --> F[People and remaining-work forecast]
 F --> I[Implementation and tests]
 I --> U[UAT cutover operations]
 U --> V[Benefits and learning]
 V --> C
 X[Risks decisions changes] -.review.-> D
 X -.review.-> F
```

## Stage ownership and exit evidence

| Stage | Agent artifacts | Accountable decision | Exit evidence |
|---|---|---|---|
| Discovery | Interviews, current/target workflow, value options | Sponsor/business owner sets outcomes; PO orders work | Goals, owner, scope and measurement plan |
| Requirements | BRD, PRD, REQ, evidence and terminology | Business, product and technical owners decide trade-offs | Verifiable near-term needs and explicit unknowns |
| Design | Repository impact, contracts, data and state rules | System/data owners confirm interfaces | Normal/error/recovery behavior and responsibilities |
| Planning | Work slices, assumptions, dependencies and forecast | Team estimates; TPM integrates capacity | Capacity, external windows, deadlines and [UAT scope](../agent/Delivery-Workflows.md#planning-a-release-scope) reviewed for planned releases |
| Iteration | Work updates, test evidence, risks and variance | Team checks AC/DoD; PO inspects outcome | Usable increment and explicit unfinished work |
| Release | UAT, cutover, rollback, reconciliation and handover | Business accepts; release owner decides deployment | Acceptance and executable operations plan |
| Benefits | Adoption, outcome measures and cost variance | Business owner chooses further improvements | Actual benefits inform the backlog |

## From acceptance to execution

For each testable outcome, check the [AC mapping](Schema.md#pbis-and-verification) and follow the [test design procedure](../90_Agent/Playbooks/06-Backlog.md#same-round-test-design). Recheck coverage after publishing an upstream change. Review affected cases and keep independent designs moving. Publish a new downstream version only for an actual revision.

At execution, capture the observed build and proof using the [Test-Run template](../80_Templates/Test-Run.md). Preserve the recorded scope when expectations change. A prior result cannot establish a changed design.

## Review cadence

- Review new source material on arrival. Use the [Vault authoring checks](../AGENTS.md#project-authoring) after project changes.
- Review open risks, issues, decisions and actions weekly. Update remaining availability and effort each Sprint.
- Review test, UAT, data, cutover and operations evidence for each release, then check outcomes in the defined measurement window. Keep external communication within the user's authorization.

Record done, business acceptance and actual release as separate events. Use the agreed project practices for readiness, baselines and any required sign-offs.

## Follow one outcome

Start with [direct dependencies](Schema.md#direct-dependencies-and-claims). Publish the changed source first. Use `pm impact ID` to identify downstream work, `pm trace ID` to examine its actual basis and `pm coverage` to check each affected criterion. Review a changed dependency before reuse. Keep independent work moving. A BRD and evidenced assumptions can support a conditional plan before a PRD or PBI exists. Leave missing effort, calendar and capacity unknown. A forecast grants no commitment.

Review the candidate against its actual test builds. Keep historical acceptance and release records intact when newer observations arrive. Use [delivery gates](../agent/Delivery-Workflows.md#candidate-and-history) for each new decision.
