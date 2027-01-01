---
type: "Reference"
language: "en"
title: "Project document contract"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Project document contract

Follow the [Vault authoring contract](../AGENTS.md#project-authoring). Store stable application IDs and machine fields in Properties, and detailed rules and tables in Markdown. See the [OKF profile](../90_Agent/OKF-Profile.md#standard-and-local-rules) for frontmatter syntax and bundle identity.

## Core record fields

| Object | Core fields | Meaning |
|---|---|---|
| source | id, type, workflow_status, review_status, sha256, asset | Original-material review is separate from business approval |
| evidence | id, type, workflow_status, locator, assertion_type, source_sha256 | Set workflow_status:verified only after source review |
| material_review | id, workflow_schema, workflow_status, target_id, target_sha256, source_id, source_sha256, coverage, locator, reviewed_by, reviewed_at, review_method, outcome | Version-bound human review; separate from business approval |
| brd / prd / requirement | id, type, version, doc_status, owner, contexts, language | Optional evidence lists selected EVD IDs. Business intent, product behavior and atomic assertions |
| glossary | id, type, context, version, doc_status, language | Authoritative meaning within one bounded context |
| pbi | id, type, work_type, delivery_status, owner, contexts, sprint, depends_on, language | Executable work; sprint may be null |
| testcase | id, type, covers_ac, language | Test design, separate from execution. Agent writes require `doc_status: draft` in addition to any `workflow_status`. Existing manual cases need no migration. |
| test_run | id, type, cases, result, executed_at, executed_by, environment, build, evidence, requirement_versions, execution_scope | Actual execution evidence |
| release | id, type, workflow_status, items, test_runs, baseline_id | Release scope and outcomes |
| risk / issue / action / question | id, type, workflow_status, owner, due_date | Open management follow-up |
| decision | id, type, workflow_status, decided_by, decided_at, decision_evidence | Decisions that actually occurred |

`doc_status` uses `draft`, `in_review`, `approved` or `retired`. Set `version` to a positive integer. `delivery_status` uses `proposed`, `ready`, `in_progress`, `blocked`, `done` or `cancelled`. Use `workflow_status` for other project states and OKF `status` for knowledge lifecycle.

## PBIs and verification

| work_type | Required origin | Completion basis |
|---|---|---|
| feature / migration | satisfies: REQ, derive the unique PRD or supply matching parents | AC and DoD, plus reconciliation/rehearsal for migration |
| bug | origins: issue or requirement | Reproduction, fix and regression evidence |
| enabler | origins: system analysis, design, decision, requirement or question | Inspectable technical outcome |
| spike | origins: question; research_question; positive timebox_days | Timeboxed findings, evidence, options and next step |

- Number each PBI's ACs. Ready work requires `ready_by`, `ready_at` and `readiness_evidence`. Executing feature and migration PBIs pin a [baseline](Baselines-and-Changes.md) with the applicable PRD, REQs and glossaries.
- Done work requires `acceptance_evidence` and `dod_evidence`. Feature, migration and bug work needs a case per AC. Declare `covers_ac: ["PBI-001#AC-01"]` on the test case and cite the owning PBI at its current hash. The pin fixes the PBI version and AC text. An older PBI-side `ac_coverage` entry remains readable for legacy cases and must agree with explicit TC coverage.
- For PRD or Backlog delivery, inspect current in-scope AC coverage. Save or update grounded draft cases in the same round, then rerun `pm coverage` and report saved TC IDs and any blocked AC. Reuse valid cases. Before stable links exist, describe test scenarios in the PRD. Ask which missing decision would change the expected result for this AC. If none, save the grounded AC and draft TC now. List unavailable representative data, environment, access or scheduling as execution prerequisites and leave execution pending. If the expected behavior itself is undecided, defer only its dependent design. Never infer a pass, available resources or approval.
- Link each independently verifiable REQ to its PRD. Apply the direct evidence rules below. Use kind `FR`, `NFR`, `INT`, `DATA` or `TR`. For one satisfied REQ, infer the AC mapping. For multiple REQs put one entry per AC in the PBI, e.g. `ac_requirements: ["AC-01=REQ-FIRST", "AC-02=REQ-REPRINT"]`. Each target ID must appear in `satisfies`. Split compound criteria into separately testable outcomes. Missing or ambiguous mappings leave coverage unresolved. A bug with one issue origin and no REQ can have regression cases with zero REQ credit.
- New cases omit `requirements`. Existing manual cases without AC retain explicit requirements. With both fields the sets must agree exactly. Resolve conflicts through review. Keep existing pins until re-evaluation. Enablers and spikes with a genuine satisfies link may have optional cases. Without it, retain their actual origins and record inspectable acceptance and DoD evidence at completion. Never manufacture a link. Use `pm execution-scope` at execution to freeze TC, criterion, REQ, build and proof. Preserve legacy runs as recorded. Exclude `simulation: true` from actual passes. See [Planning](../06_Delivery/Planning.md) for scheduling.

## Delivery workflow extension

New Change, UAT, Release and Benefit records use `workflow_schema: delivery-v1`. Use [delivery evidence gates](../agent/Delivery-Workflows.md#workflow-checks) for required fields, actual actors and event times, approved versions, matching scopes and measurements. Correct a historical outcome with a new ID and `previous_records`. Existing Change and Release records without the profile retain their [legacy contract](../agent/Delivery-Workflows.md#agent-access-validation-and-compatibility).

Templates include [Change](../80_Templates/Change.md), [UAT](../80_Templates/UAT.md), [Release](../80_Templates/Release.md) and [Benefit](../80_Templates/Benefit.md).

## Material review extension

Material reviews use `workflow_schema: material-review-v1` under `01_Sources/Reviews`. Verification requires a single current recorded review with full coverage and verified outcome. Use the [verification contract](../agent/Material-Reviews.md#record-and-verification-contract) for version pins, correction history, conflicts and legacy flags.

## Scoped clarification profile

New application questions use `clarification_schema: clarification-v1` and `workflow_status: open|resolved|withdrawn`. Use empty target lists for project scope and at least one existing ID or exact managed Markdown path for record scope. The [question contract](../agent/Clarification.md#ask-and-pause) governs scope and pending values.

Bind an actual response via `session_id`, `answer_path`, `answer_sha256`, `answer_source`, `answer_received_at` and `answer_for_sha256`. Record `resolution` and `resolution_at` after assessing sufficiency. Changes to question scope, original metadata, body or answer bytes require a fresh response. See [answer handling](../agent/Clarification.md#continue-or-answer).

Explicit user withdrawal records `withdrawn_by`, `withdrawn_at`, `withdrawal_reason` and `withdrawal_operation_id`. Use `user_withdrew` for withdrawal in the answer form and `session_deletion_requested` for a confirmed session deletion request. Records written before withdrawal batches may carry `user_withdrew` or `session_deleted` without an operation ID. The question retains its original scope and response provenance. A valid withdrawal clears the question’s recorded blocks.

## Reusable system research

A research finding is one conclusion in a draft `evidence` record. Repository evidence fields locate the primary quotation. Pin each consulted path and SHA-256 in `sources`. Optional `x-pm-research-plan` stores the query, objective, gap, steps and captured file scope. Use the [research interface](../tools/README.md#document-first-system-research) to check applicability by Evidence ID.

## Direct dependencies and claims

Use a unique ID or exact Vault path for each typed reference. A scoped document link uses a unique stable block such as `PRD-PRINT#^first-print`. Record direct pins in `sources` with the exact resource path and SHA256. The hash binds the target ID, type, version and content. Agent writes generate these pins from citations. Run `pm trace ID` to inspect direct and derived links, then resolve any missing, ambiguous, cyclic, stale or unverified basis before relying on it.

| Consumer | Direct fields and eligible targets |
|---|---|
| EVD | One source_id or repo_id with original digest and exact locator |
| Glossary, SYS, design, contract | Applicable evidence and decisions |
| BRD | Cite original passages directly and include applicable decisions. Omit evidence or use [] when no EVD is selected |
| PRD, REQ | parents to BRD and PRD respectively. Cite evidence for new claims. Inherit through current pinned parents only when the original claims have verified reviews |
| PBI | satisfies for product requirements, origins for technical work, depends_on for actual predecessor PBIs. Retain legacy parents when consistent |
| TC | covers_ac to the exact owning PBI criterion. Legacy manual requirements remain explicit |
| Plan | parents to BRD or scoped work, items and depends_on to applicable PBIs, specific estimate and capacity inputs |
| Change | affected_records, impact_evidence and decision_evidence |
| UAT and release | items and test_runs, UAT requirements and cases, release uat_records, decision and operational evidence |
| Benefit | releases to actual released scope, data_sources and measurement_evidence |

A bare typed ID identifies the unique record even after a file rename. A file path or wiki link identifies the named document. Append `#^block` for an exact, unique block. An alias changes the display only. Keep retired block references on earlier consumers for review. Never substitute a different block during publication.

EVD is optional synthesis. Pin each declared EVD directly. Review its original bytes using exact citations or verified transitive pins. When revising a document that retains the same repository claims, follow their immutable source captures into review. Recheck the latest capture and reject changed evidence.

Use `basis` for a directly used glossary, system_analysis, design, contract, accepted decision, change or issue. For decision or change authority, require an accepted outcome with an identified actor, timestamp with timezone and actual decision evidence. Its affected_records must include the consumer or its applicable direct scope. Pin each plan item as well as its parents. Identify the affected assertion and cite its supporting passage. Follow the published Question procedure for clarifications. A navigation link supplies no evidence. Preserve old notes until explicitly revised.

### Conditional planning

Reserve items for scheduled work. A discussion delivery_plan uses advisory_only true and one BRD parent. Optional planning_refs record the specific documents and scopes being discussed without treating them as accepted costs or commitments. Keep other open conditions visible. For derived values supply calculations and standalone slots using the Document Authoring Standard. The program owns calculation_proofs and the resulting lines. Review changes through the document submission path.
