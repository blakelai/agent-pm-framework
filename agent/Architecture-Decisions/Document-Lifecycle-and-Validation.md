---
type: "Reference"
title: "Document lifecycle and validation"
language: "en"
---

# Document lifecycle and validation

Accepted target design for contributors. This decision stays outside Vault governance and model instructions. The existing draft lifecycle, trace graph and grounding checks implement parts of it. The migration matrix distinguishes this change from future work.

## Lifecycle

Use the existing Draft Lifecycle for BRD, PRD, REQ, PBI, TC, Plan (Delivery Plan) and version-managed glossary, design and contract documents. Specialize content constraints only. Start at v1. The program rejects stale predecessors and advances the version exactly when effective content or supporting basis (including evidence) changes. Preserve approved immutable history, exact pins, review history and receipts. Determine confirmation by operation risk and authority across document types. Always enforce mandatory confirmation. Publish new upstream versions independently and flag consumers for reassessment without cascading edits or automatic repinning. Preserve current operational status and sprint field behavior pending a separate decision.

## Validation and execution

One deterministic validation module owns shared predicates and typed diagnostics. Its interface answers separate questions about saving, review and downstream readiness. A partial or conditional draft can be safe to save while lacking readiness or approval. Report the affected artifact, field or material decision, stage and exact repair operation. Check structure, identity, scope, predecessor, provenance, protected state and freshness even for partial work. The independent pm validate audit applies the same predicates across the whole Vault including external Obsidian edits. Unrelated existing errors must never become global write blockers.

A rule needs an operation scope, proof basis and enforcement action. Changing severity alone cannot turn historical evidence into current proof.

| Rule | Operation scope | Proof basis | Enforcement |
| --- | --- | --- | --- |
| Whole-Vault health | All records, including external edits | Recorded, with a separate freshness assessment | Report historical validity and current reassessment independently |
| Candidate readiness | Proposed record in the overlay | Current inputs and pins | Reject stale proof for new work |
| Upstream revision | Other records before and after the overlay | Recorded, with a snapshot of previously valid inherited consumers | Compare diagnostics by file, code, message and occurrence count. Allow a newly stale inherited link to remain for reassessment without rewriting it. Never excuse a newly introduced unrelated error or promote pre-existing invalid proof |
| Completion | Recorded done state versus a new transition to done | Historical execution evidence versus currently applicable proof | Preserve recorded completion and require current valid execution and freshness for the transition |

1. Receive the candidate, operation scope and exact pins.
2. Preflight before spending a reviewer request. Code enforces deterministic invariants. Derive canonical hold IDs, scopes and rendering from verified sources. Never infer authority or silently rewrite substantive statements.
3. When required, independent semantic review assesses meaning, evidence and authority. Return supported, revise_draft for author correction, or needs_clarification for a material authority decision. Invalid responses are execution contract errors. Correct only the affected units and bound retries to unchanged candidate, policy, evidence and execution identity. Keep exact evidence checks. A supported statement and an unknown held issue can coexist when genuinely disjoint.
4. Apply existing preview and confirmation rules, recheck exact pins and commit atomically under guards.
5. Persist exact receipt, version and freshness. Publication alone does not establish adoption. Task Runtime verifies pending relevant targets, schedules work, hands off context, verifies completion and resumes the original Workflow Goal. Never report completion for missing work.

Use one traceability graph. Declare immediate typed edges and cite claims by source_id with inclusive line ranges. Link TC to AC first, derive REQ and BRD through the graph and require recorded execution proof. Preserve historical semantics and read-only legacy records where proof is missing.

## Implemented in the v0.2.10 candidate

For a BRD with an empty evidence list, preflight returns possible EVD records when an exact original pin identifies a unique claim or the author already cites a matching claim. Read the claim before linking its ID in `evidence` and pin both records. Original bytes alone cannot prove which claim applies. Partial saves, including drafts that omit evidence or lack a project glossary, can report `readiness.status = partial` and the fields to repair. Run `pm validate` for the full audit.

For a conditional delivery plan based on an existing BRD, keep each outstanding scope visibly separate from its Question link and from supported decisions. A `PLAN_HOLD_SCOPE` result gives the verified scope and path to use before review. In a reviewed packet, `plan_holds` identifies linked candidate units. If the reviewer incorrectly accepts an unresolved scope, the existing single contract repair allowance applies to the same pinned packet.

## Migration and acceptance matrix

| Routes | Scope | Proof |
| --- | --- | --- |
| Ordinary write_draft and selected decision create/revise | Share targeted metadata and held Plan checks now | Incomplete versus ready lineage, stale pins, independent holds and exact receipts |
| pm validate | Reuse targeted predicates now, retain full audit | External edits and unrelated prior errors |
| PBI New/Edit in editing.rs | Later, share equivalent write and version contract | Editor parity and unchanged revisions |
| Source renewal, forecast input, decision scope/adoption | Later, share applicable predicates | Authority, freshness and resumption |
| Trace, impact, inspect and fingerprint | Later, converge remaining graph consumers | Historical proof and downstream reassessment |
| Actual material reviews, decision publication, TestRun, UAT, Release, Benefit and computed pm plan reports | Keep domain authority separate, share safe primitives only | Protected routes and compatibility |

Require stable offline replay through both provider protocols, independent review and then real Brownfield and Greenfield acceptance. A universal writer and migration of every adapter are outside this slice. Deviations require an explicit design decision and regression proof.
