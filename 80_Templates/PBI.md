---
id: "PBI-NEW"
version: 1
type: "pbi"
doc_status: "draft"
owner: null
contexts: []
evidence: []
parents: []
sprint: null
depends_on: []
delivery_status: "proposed"
work_type: "feature"
satisfies: []
ac_requirements: []
basis: []
language: "en"
title: "Product backlog item"
---

# Product backlog item

Before test design, verify the current requirement or issue and pin its Vault path and file SHA256 in `sources`. The agent manages versions and source pins on reviewed drafts. Use the actual positive revision for manual work.

Use the [work-type table](../00_Governance/Schema.md#pbis-and-verification) to choose the origin fields. For a feature or migration, link the requirements in satisfies. Omit parents when those requirements identify one PRD. Otherwise supply the exact matching PRD parents. For a bug, enabler or spike, add origins linking the actual source of the work. For multiple satisfied requirements map each AC once, e.g. `AC-01=REQ-FIRST`. A single issue origin can support bug regression without REQ credit. For an origin-only enabler, specify an inspectable outcome and plan acceptance and DoD evidence instead.

## Outcome and value

## Acceptance criteria

- AC-01: Given ..., when ..., then an observable outcome.

## Dependencies and external readiness

## Estimates and assumptions

| Role | O | M | P |
|---|---:|---:|---:|

Keep the header in English. Use the exact local role name from People, including for zh-TW projects. For the localized row example, run `pm plan --help`. For in-progress/blocked work add a `| Role | Remaining O | Remaining M | Remaining P |` table. Unknown is blank, not zero. For a spike, add research_question and numeric timebox_days to Properties. Describe the measurable learning outcome under acceptance criteria.

Synthetic spike Properties excerpt. Replace the example with the actual question link and agreed timebox when drafting. A matching learning outcome would be a cited comparison identifying which export format preserves timestamps.

```yaml
work_type: "spike"
origins: ["QUESTION-EXAMPLE"]
research_question: "Which export format preserves timestamps?"
timebox_days: 1
```

## Readiness, acceptance and DoD evidence

At ready, add ready_by, ready_at and readiness_evidence. Feature and migration also need an approved baseline_id covering the PRD, requirements and applicable glossaries. At done, supply acceptance_evidence and dod_evidence. For feature, migration and bug, map each numbered criterion through covers_ac on the TC naming this PBI and exact AC. Preserve existing legacy ac_coverage only.
