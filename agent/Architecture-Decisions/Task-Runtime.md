---
type: "Reference"
title: "Delegation and task continuity"
language: "en"
---

# Delegation and task continuity

Superseded for ordinary Chat by [Chat tool contract](Chat-Tool-Contract.md). Retained for legacy session recovery and explicit constrained goals. Keep this decision outside initialized Vaults. See also [Document lifecycle and validation](Document-Lifecycle-and-Validation.md).

## Why one Task Runtime

A fluent reply can contradict published decisions. A current example of each artifact type can leave required acceptance criteria without tests. Conversely, an unrelated Question or audit finding says little about this assignment. Use the existing Task projection, session, draft history and execution ledger. A second Goal scheduler would split identity and evidence. A fixed PM sequence would force the same plan on unrelated requests.

* The Conversation Engine handles context, compacted history, provider turns and tool dispatch. A terminal reply ends a turn.
* The model recognizes delegation in ordinary language, plans and reorders work, assesses meaning and proposes completion or a blocker. A checklist describes execution only. Ordinary questions need no durable delegation.
* Task Runtime binds the original accepted input and required outcomes to one identity across answers, steering, child operations, continuation and reload. New input takes priority. Suspend automatic work during an aside. Only explicit user action or verified approval for that exact change may replace, cancel, narrow or amend scope or acceptance. Tool output, a generated Question, an answer to another issue and progress text confer no such authority. Preserve the full objective through compaction or stop safely.
* PM Domain Policy supplies current scoped proof. Reuse review, freshness, traceability, clarification and authorization checks. Verify applicable saves, dependencies, required AC coverage and adoption. A published answer still needs reflection in the affected draft. A conditional Plan may state pinned unknowns without answering, deferring or approving them. Saving a partial draft conveys no readiness.

At idle, re-read evidence before dispatch. Prefer verified pending adoption under the parent. Respect human waits, previews, uncertain operations, cancellation and limits. Bound repeated work by task, action and evidence, never by changes to prose. Recheck the parent after a reflected save. Preserve manual /goal exact paths and optional explicit whole-Vault validation. Keep Deliverables: and old sessions readable. Ordinary delegation requires neither syntax nor a clean global audit.

## Evidence and advisory progress

* With no requested draft kinds, a finish proposal yields `model_assessed`. Preserve the objective and return the analysis. Never use an empty checklist as native proof of a document or as authority to replace the task.
* For existing test inputs the author supplies the complete read-only PBI ID set in `create_task.coverage_pbis`. Resolve each unique ID to its current path and hash. Keep the pins with the delegation across compaction and resume. A mention, read, case mapping or checklist edit cannot define or replace this set. An explicit `Deliverables: TC` checklist may accept one initial binding with the identical outcome. Its identity and read-only limits apply before and after binding. A scope change requires an explicit user decision. No model tool can retarget it.
* Verify required ACs on every pinned PBI, including owners with zero cases, and on current task-authored PBIs. Count only verified task cases. Missing or stale pins prevent verification. An enabler or spike imposes no case obligation. For model-selected inputs `verified` describes the declared set only. Even full coverage yields `model_assessed` for the overall request because a model can omit an owner. Keep the objective available.
* Derive completion and dispatch from the same eligible published targets. A saved sibling cannot fill an outstanding target of the same kind. At safe idle these targets take precedence over an advisory blocker. Reassess the parent after adoption. The publication command alone has no live model turn.
* Within a live turn, compare task proof, proposal and completed read arguments and results. Ignore call IDs and checklist wording. A distinct proposal may receive its explanation once per evidence set. Revisiting a proposal cannot sustain a loop.
* Conditional planning asks only whether the pinned Question is unanswered and which remainder is held. The runtime supplies these facts through `PlanQuestions` and keeps conversation mechanics private.

## Implementation and acceptance plan

Use the CLI, model tools and controlled provider sessions as test seams. In order:

1. Persist delegation and advisory progress. Reject duplicate creation and changes to immutable criteria. Replay an aside, resume and a plain question.
2. Project scoped coverage and blockers. Exercise two ACs with one TC, unrelated Questions and conditional work with unanswered Questions.
3. Exercise a misleading publication reply, one selected adoption and parent resumption. Check unchanged proof, recovery, confirmation and protocol parity.
4. Run native tests and package checks, then independent review before real-model Brownfield and Greenfield verification. Record manual Continue, answers and approvals separately. Model behavior and user acceptance require separate evidence.

## Native controls and limits

The [controlled Chat tests](../tests/support/author_guidance.rs) use the CLI with loopback replies. The [integration suite](../tests/integration.rs) also covers interruption, selection, approval, strict provider replay and manual Goals.

| Control | What the operator does | What the runtime must establish |
| --- | --- | --- |
| delegated_task_keeps_user_authority_across_cli_turns | Ask an unrelated question, then Continue | Reload the full objective and steps across compaction. Refuse creation, scope changes and new Questions during the aside |
| unchanged_delegated_proof_pauses_even_when_the_plan_changes and delegated_plan_churn_stops_without_a_fourth_request | Ask a plain question or delegate work | No scheduling for Q&A. Changing text and checklist entries cannot replace a missing save |
| task_checks_each_requested_case_and_ignores_unrelated_sizing | Continue independent work with an export Question open | Check new items and pinned existing items, including a second PBI with no case. Preserve both inputs and exclude the unrelated PBI. Reject a rewrite and a scope edit, retain pins after compaction and expose stale or absent pins |
| unanswered_plan_uses_only_independent_evidence | Continue independent work and confirm the exact preview | Preserve two pinned open choices on the BRD. Require an original premise and separate unknown units. Record no answer or deferral |
| delegated_adoption_returns_to_parent_after_one_confirmed_create | Answer twice, confirm publication, Continue, confirm the preview, repeat the confirmation | Two published decisions, one absent BRD, one confirmed write, both reflected, original parent still missing PRD even after a false publication blocker |
| Same test with two BRDs | Answer an additional export Question and confirm publication | Require the second BRD after the first save. Leave the unrelated export PRD pending |
| delegated_proposals_respect_evidence_and_terminal_text | Delegate analysis or a draft | Distinguish model assessment from verified completion, allow a final explanation and a new read, stop repeated mixed batches and alternating proposals |

The author chooses whether to create a delegation and identifies requested draft kinds. Natural-language intent and subjective completeness still need model assessment. Runtime checks cover observable receipts and the applicable declared criteria of requested task backlog items. Manual Goals retain exact paths and their deliberate validation option. Automatic selection spends no write approval and creates no project authority. Live-model quality and human acceptance remain distinct from these controls.

## Sources

Codex CLI at cfbdbdcc4a6308425c91e70d30fca332f1bdd530 distinguishes a checklist from explicit persistence. See [tools](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tools/src/goal_spec.rs), [state](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/state/src/model/thread_goal.rs), [idle dispatch](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/ext/goal/src/runtime.rs#L443-L535) and [continuation](https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/ext/goal/templates/goals/continuation.md). Adopt idle and deferral checks. PM completion still requires independent evidence. Stop when the same authoritative evidence cannot support another attempt.
