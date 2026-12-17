---
type: "Reference"
language: "en"
title: "Evidence and clarification policy"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Evidence and clarification policy

Use this policy at every project stage, including direct Skill or Playbook use. Ask the user about every unresolved gap in the task after consulting authorized sources. Keep dependent conclusions and actions pending until evidence resolves the gap.

## Resolve an information gap

1. **Check.** Inspect supplied and authorized sources for an answer. Cite exact locators, retain conflicting accounts and reuse recorded answers only within their scope and version.
2. **Ask and record.** For unclear, missing, conflicting, unreadable or unsupported inputs, ask a specific question or request the exact material. Look up available facts first. In one round ask every in-scope decision whose prerequisites are settled, including independent decisions. Order by impact and keep a stable order for ties. Accept partial replies and deferral. Recompute from actual answers; leave unanswered questions open without repeating them, and wait to ask dependent questions until their prerequisites are answered. For each question, name the source or record inspected, what it establishes, the exact missing detail and the decision it affects. Where supported by evidence, offer a clearly labeled proposal with its rationale, invite a different answer and always offer “pending confirmation”. Record only an explicit user response as evidence. Deferring keeps the gap open. In plain chat, number the current questions so the user can answer or defer them together. Use the [Question template](../80_Templates/Question.md) to record the inspected sources and affected records in the project language. Request an owner or response date when needed and leave fields null until supplied. External contact requires user authorization.
3. **Pause dependencies.** Keep unsupported values pending and continue supported independent work. Keep the Run blocked while an unanswered question affects the requested outcome. Silence, elapsed time, defaults, typical values, model confidence and agent assumptions leave the gap open.
4. **Assess the answer.** Record its source, date, scope and resolution. Resume only when the answer supplies the missing premise. Update affected drafts, repeat relevant checks and follow [baseline rules](../00_Governance/Baselines-and-Changes.md) for approved content.

## Evidence and reasoning

- Cite original passages, user answers, image regions, repository revisions and lines, or actual execution records. For repository identity, revision and ownership, cite the registration note or snapshot metadata.
- Distinguish attributed claims, observations, verified facts and deductions. Give the premises, method and limits of each deduction or calculation. Ask about unsupported premises.
- Attribute stakeholder-supplied assumptions and record their confirmation state. Label requested scenarios and fixtures explicitly. Require supplied or evidenced inputs for estimates, availability, commitments, acceptance thresholds and observed outcomes. Keep unknown effort distinct from zero.

## Completion

Map each factual assertion to a source passage or supported deduction. Check inherited BRD or PRD claims against original evidence as well as the upstream record. For a required measurement, ask for a baseline and method when absent; apply the project clarification mode before requesting optional measurements. An enforced validation rule alone cannot establish an observed KPI. Confirm deployment before making current capability or absence claims from static code. Require inventory evidence for claims of dependency completeness. Use templates and exception checklists to identify questions. Treat placeholders and test fixtures as non-project data.

Before Agent draft writes, [automated source-to-claim review](../agent/Grounding.md) raises scoped questions for unresolved claims. Review actual sources and outputs after automated checks. Verify that required questions were presented and relied-on answers have provenance. List unresolved questions, dependent work and completed independent work in the English Run and user response.

## Project clarification mode

Read `clarification_mode` in project Settings before selecting gaps. Absent or `full` uses the standard process. `delivery-focused` applies this rule to every stage and directly invoked Skill. In delivery-focused mode, ask only when the missing premise changes the requested requirements, system analysis, acceptance/evidence, or an actual delivery decision. Name the affected decision and scope; keep supported independent work moving. Use supplied management facts and honor explicit operator requests. Leave incidental internal assignments, KPI, benefits and tracking ownership unknown without asking or blocking. An actual refund authorization or required release sign-off is material even when it names a person. Without effort and capacity evidence, offer a clearly labeled draft of dependencies and milestones. Label scenario assumptions separately; never infer committed dates, capacity, approval or a formal forecast. Existing unanswered questions retain their history. Unknown scopes and unclassified legacy questions retain their existing gates.
