---
type: "Reference"
language: "en"
title: "Project document contract"
---

# Project document contract

Read Settings and Language Policy before authoring. Flat Obsidian Properties hold stable identifiers and machine fields; detailed rules and tables belong in Markdown. Project IDs are stable application identifiers, separate from OKF path-based concept IDs.

| Object | Core fields | Meaning |
|---|---|---|
| source | id, type, workflow_status, review_status, sha256, asset | Original-material review is separate from business approval |
| evidence | id, type, workflow_status, locator, assertion_type, source_sha256 | Set workflow_status:verified only after source review |
| material_review | id, workflow_schema, workflow_status, target_id, target_sha256, source_id, source_sha256, coverage, locator, reviewed_by, reviewed_at, review_method, outcome | Version-bound human review; separate from business approval |
| brd / prd / requirement | id, type, version, doc_status, owner, contexts, evidence, language | Business intent, product behavior and atomic assertions |
| glossary | id, type, context, version, doc_status, language | Authoritative meaning within one bounded context |
| pbi | id, type, work_type, delivery_status, owner, contexts, sprint, depends_on, language | Executable work; sprint may be null |
| testcase | id, type, requirements, language | Test design, separate from execution |
| test_run | id, type, cases, result, executed_at, executed_by, environment, build, evidence, requirement_versions | Actual execution evidence |
| release | id, type, workflow_status, items, test_runs, baseline_id | Release scope and outcomes |
| risk / issue / action / question | id, type, workflow_status, owner, due_date | Open management follow-up |
| decision | id, type, workflow_status, decided_by, decided_at, decision_evidence | Decisions that actually occurred |

`doc_status` is draft, in_review, approved or retired. `version` is a positive integer. `delivery_status` is proposed, ready, in_progress, blocked, done or cancelled. `workflow_status` carries other project-process states; OKF `status`, when supplied, only describes knowledge lifecycle. Structural checks do not enforce an unbypassable approval system.

| work_type | Required origin | Completion basis |
|---|---|---|
| feature / migration | parents: PRD; satisfies: REQ | AC and DoD, plus reconciliation/rehearsal for migration |
| bug | origins: issue or requirement | Reproduction, fix and regression evidence |
| enabler | origins: system analysis, design, decision, requirement or question | Inspectable technical outcome |
| spike | origins: question; research_question; positive timebox_days | Timeboxed findings, evidence, options and next step |

Every PBI has numbered ACs. Ready work records ready_by, ready_at and readiness_evidence. Executing feature/migration PBIs pin a baseline containing applicable PRD, REQs and glossaries. Done work records acceptance_evidence and dod_evidence; feature/migration/bug work maps each AC with `AC-01=TC-001` entries in ac_coverage.

A requirement is one verifiable assertion, linked to its PRD and evidence, with kind FR, NFR, INT, DATA or TR. A test case links requirements. A test run records `ID@version:hash` tokens from fingerprint; simulation:true never qualifies as an actual pass. Source review verifies fidelity, not business approval.

See [baseline/change procedure](Baselines-and-Changes.md), [Planning](../06_Delivery/Planning.md) and [OKF profile](../90_Agent/OKF-Profile.md).

The project tools parse the entire frontmatter of a working record as flat Properties. Write nested values as JSON inline, including optional OKF metadata. For example, a working record can use `generated: {"by": "process:example", "at": "2026-12-04T00:00:00Z"}`.

The OKF bundle checker accepts standard YAML, including a block mapping:

```yaml
generated:
  by: process:example
  at: "2026-12-04T00:00:00Z"
```

Existing project property names and identifiers remain part of the working record contract. Use the `x-<producer>-<name>` convention for new OKF extension keys.

## Delivery workflow extension

New change, uat, release and benefit records use workflow_schema: delivery-v1. [Delivery workflows](../agent/Delivery-Workflows.md) defines their states, required fields, evidence gates, event-time rules and editing locations. Templates are [Change](../80_Templates/Change.md), [UAT](../80_Templates/UAT.md), [Release](../80_Templates/Release.md) and [Benefit](../80_Templates/Benefit.md).

Drafts preserve unknown values. Accepted/rejected decisions, actual releases/cancellations and measured benefits are historical; corrections use a new ID and previous_records links. The profile uses explicit actual actors and RFC3339 times, approved requirement versions for UAT, matching acceptance/release scopes and supplied measurement inputs. Native validate and TUI saves share these structural checks. Their success is not proof of an actual event or semantic completeness.

Older Change/Release records without the extension retain their legacy contract and are explicitly marked legacy in the Delivery view. They are not silently upgraded or editable through the new forms. Unknown schema versions fail validation. No baseline approval or project outcome is manufactured by migration.

## Material review extension

Material review records use workflow_schema material-review-v1 under 01_Sources/Reviews. [Material reviews](../agent/Material-Reviews.md) defines draft/recorded states, version bindings, review facts, full/partial coverage, outcomes and explicit predecessor links. The TUI uses preview followed by a separate save; recorded outcomes are historical. Full current verified reviews can satisfy source-review checks without rewriting source/evidence notes. Conflicting, partial, negative or stale records do not establish verified fidelity. Legacy fields remain supported only when there is no new recorded review history. This profile does not authenticate events or grant business approval.

## Scoped clarification profile

New application questions use `clarification_schema: clarification-v1`, `workflow_status: open|resolved`, `blocking_scope: project|records`, `affected_ids` and `affected_paths`. Project scope uses empty lists; record scope needs at least one existing ID or exact managed Markdown path. Missing scope is never inferred as independent work. Owner and due_date remain null until supplied.

Captured responses record `session_id`, `answer_path`, `answer_sha256`, `answer_source`, `answer_received_at` and `answer_for_sha256`. Resolution additionally requires `resolution` and `resolution_at`. The fingerprint binds the original metadata and question body to the actual response; changed questions or source assets require a fresh response. See [clarification behavior](../agent/Clarification.md) for gates, legacy compatibility and manual questions. Structural validity does not prove semantic sufficiency.

## Reusable system research

A research finding is a draft `evidence` record with one conclusion. The optional `x-pm-research-plan` stores its original document query, objective, gap, steps and captured file scope. Existing repository evidence fields describe the primary quotation. Each consulted file has a `sources` entry with its path and SHA-256. Subsequent analysis can reference the Evidence ID and inspect its file-level applicability through the [research interface](../tools/README.md#document-first-system-research).
