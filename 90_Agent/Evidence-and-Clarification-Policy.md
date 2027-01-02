---
type: "Reference"
language: "en"
title: "Evidence and clarification policy"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Evidence and clarification policy

Read the [project clarification mode](#project-clarification-mode) before deciding which gaps matter, including in directly invoked Skills.

## Resolve an information gap

1. Inspect authorized sources. Cite the passage, version and scope. Keep conflicting accounts visible; reuse prior answers only for the premise they establish.
2. Identify every in-scope decision whose prerequisites are settled. In native Chat prefer one material question at a time. Group independent questions when a questionnaire helps. Give each independently decidable matter one stable Question ID in that round. Use the same question text only for the same decision. Order by impact with stable ties. For each, state the evidence, precise gap, affected work and exact material needed. Offer a labeled suggestion and rationale only when supported. Allow another answer or pending confirmation.
3. In plain chat, number the questions. Use the [Question template](../80_Templates/Question.md) in the project language. Record actual replies and their source, date and scope. Request an owner or date only when needed; leave unknown fields null. Obtain authorization before contacting anyone externally.
4. Compare each part of the Question with the actual reply. Preserve every explicit choice, condition and qualification. If the operator explicitly addresses both cases, retain both. If only one is addressed, leave the other open. Accept partial replies and deferral. Reassess after each answer. Keep unanswered questions open without repeating them. Ask a dependent question when its prerequisite is answered. Continue supported independent work and keep the Run blocked while the requested outcome depends on a missing decision. Silence, elapsed time and model confidence supply no evidence.
5. In native Chat, keep actual replies in the originating session. Summarize related confirmed points with propose_decision. Show the original replies, affected scope and unresolved gaps in the preview. Publish only after explicit confirmation of the reviewed digest. See the [native clarification procedure](../agent/Clarification.md). Other hosts use their available recording workflow.
6. Resolve only when the reply supplies the required premises. For an insufficient reply, keep the original Question open and seek only the one remaining material clarification when needed. Never infer approval from uncertainty. Update affected drafts, repeat relevant checks and apply [baseline rules](../00_Governance/Baselines-and-Changes.md) to approved content.

## Evidence and reasoning

- Cite original passages, user answers, image regions, repository revisions and lines, or actual execution records. For repository identity, revision and ownership, cite the registration note or snapshot metadata.
- Distinguish attributed claims, observations, verified facts and deductions. Give the premises, method and limits of each deduction or calculation. Ask about unsupported premises.
- Attribute stakeholder-supplied assumptions and record their confirmation state. Label requested scenarios and fixtures explicitly. Require supplied or evidenced inputs for estimates, availability, commitments, acceptance thresholds and observed outcomes. Keep unknown effort distinct from zero.

## Completion

Before dependent work, after each answer and at handoff, check every requested outcome and documented exception against saved evidence. If two plausible answers change scope, acceptance or delivery order, ask the highest-impact open question now. Ask before repeating dependent writes, even when no Question exists yet. State what depends on it. Continue independent work. Recheck the rest after each answer. Compare each requested revision with the saved version and per-target adoption receipt. Report remaining gaps as partial. Distinguish not asked from deferred or declined. A note about an unknown or a successful review does not settle it.

Map each factual assertion to a source passage or supported deduction. Check inherited BRD or PRD claims against original evidence as well as the upstream record. For a required measurement, ask for a baseline and method when absent; apply the project clarification mode before requesting optional measurements. An enforced validation rule alone cannot establish an observed KPI. Confirm deployment before making current capability or absence claims from static code. Require inventory evidence for claims of dependency completeness. Use templates and exception checklists to identify questions. Treat placeholders and test fixtures as non-project data.

Before Agent draft writes, [automated source-to-claim review](../agent/Grounding.md) raises scoped questions for unresolved claims. Review actual sources and outputs after automated checks. Verify that required questions were presented and relied-on answers have provenance. List unresolved questions, dependent work and completed independent work in the English Run and user response.

## Project clarification mode

Read `clarification_mode` in project Settings before selecting gaps. Absent or `full` uses the standard process. `delivery-focused` applies this rule to every method. In delivery-focused mode, ask only when the missing premise changes the requested requirements, system analysis, acceptance/evidence, or an actual delivery decision. Name the affected decision and scope; keep supported independent work moving. Use supplied management facts and honor explicit operator requests. Leave incidental internal assignments, KPI, benefits and tracking ownership unknown without asking or blocking. An actual refund authorization or required release sign-off is material even when it names a person. Without effort and capacity evidence, offer a clearly labeled draft of dependencies and milestones. Label scenario assumptions separately; never infer committed dates, capacity, approval or a formal forecast. Existing unanswered questions retain their history. Unknown scopes and unclassified legacy questions retain their existing gates.

## Test design evidence

A derived unit translates the exact reviewed AC into a title, purpose, sample preparation, action or observation. Check the mapped requirement and original evidence through the pinned lineage. Cite the reviewed AC for that unit. New data claims, operational capabilities, constraints, choices and runtime assertions need independent direct sources and applicable published decisions. Reading a file supplies context only. Keep an unresolved reprint choice open while testing first print independently.

If a comparison cannot establish the AC, return `revise_draft` with a wording finding. Equal counts can conceal a deletion and an addition. Compare the identifiers and inspect creation events over the interval. Only a missing product choice warrants clarification. Recheck the revised method before saving.

## Claim citations and lineage

Apply the [direct dependency table](../00_Governance/Schema.md#direct-dependencies-and-claims). Pin only immediate inputs and independently used sources. Verify inherited assertions through those links. Cite the original inclusive physical lines or captured locator for a new fact, externally imposed constraint or premise. A direct design link cannot establish new policy. Check the exact published decision and affected unit before adoption. Reads, navigation, model review and estimates supply no execution or approval credit.
