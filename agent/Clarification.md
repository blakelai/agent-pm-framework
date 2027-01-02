---
type: "Reference"
title: "Scoped clarification and independent work"
language: "en"
---

# Scoped clarification and independent work

Missing information stays unknown. The application records which work a question blocks so that supported independent work can continue. This enforces recorded relationships; it cannot determine whether an answer is semantically sufficient.

## Ordinary Chat

Use F12 to review pending questions in the originating conversation. F8 cycles choices and free text. Ctrl+D defers and Ctrl+U marks withdrawal. Ctrl+S submits. F5 exports a Markdown questionnaire and F6 imports answers for review. F7 opens Chat actions including batch withdrawal, corrections and recovery. Check the previous answer and affected drafts before confirming a replacement. Use the interaction ID from the saved Chat JSON event in a terminal script.

The author may consolidate actual answers in one scoped summary. Review the exact proposal alongside its evidence and open remainder. Denial leaves the questions open. Correct the interpretation using the original replies. Publish only an interpretation you authorize. Treat estimates as limited to their exact question, PBI revision and exclusions. Publication and downstream edits are separate.

A single answer may affect several documents. A partial decision retains every target and leaves the original Question open for the remainder. If no part is settled, keep the Question open without publishing. Reject a proposed summary that treats uncertainty as a decision, even if its text mentions the uncertainty. Continue independent work and distinguish planning assumptions from confirmed policy.

## Compatibility with older sessions

The older controls and staged workflows below apply only to saved legacy sessions. Browse, clarification records, questionnaire file format and evidence checks still apply across sessions.

## Ask and pause

`ask_clarification` persists a project-language question and displays its requested information. It always pauses the run and discards later calls in the same model response, including parallel writes. The user sees the question before any continuation.

Look up available facts first. In one round ask every in-scope decision whose prerequisites are settled, including independent decisions. Order by impact and keep a stable order for ties. Explain the evidence, gap and affected work for each. Offer a labeled suggested answer with reasons only when supported. Accept partial replies and deferral. Recompute from actual answers; leave unanswered questions open without repeating them, and wait to ask dependent questions until their prerequisites are answered. The first item and optional `related` array retain their wire format. All items appear in the same answer form and questionnaire. Native Chat preserves the supplied order. The author identifies impact and prerequisites from evidence. Grounding checks the bounded draft packet and retains findings that name an unresolved prerequisite for later review. If a packet exceeds the existing source, byte or line limits, narrow the draft and review the remaining material separately; packet size is independent of decision readiness.

New questions use the `clarification-v1` profile:

| Property | Meaning |
|---|---|
| blocking_scope | `project` by default; `records` only when evidence establishes a bounded scope |
| affected_ids | Existing managed document IDs; a missing or ambiguous root makes the gate unavailable |
| affected_paths | Exact managed Markdown paths, including explicitly planned files; no directories or patterns |
| workflow_status | Starts as `open`. Assessment of an actual response can record `resolved`. Explicit user withdrawal records `withdrawn`. |
| owner / due_date | Null until supplied |

Project scope requires empty target lists. Record scope needs at least one target, with at most 100 explicit targets. Question text must explain the scope, inspected evidence and requested materials. Narrowing scope to evade a missing premise is prohibited.

## Continue or answer

In Chat, `/continue-independent` resumes local evidence-backed work without creating an answer asset or resolving a question. CLI: `chat --session SESSION-ID --independent`.

Use `/answer QUESTION-ID TEXT` to associate actual input with one question. CLI: `chat --session SESSION-ID --answer QUESTION-ID "Actual response"`. An exact question path is also accepted. Resume the originating session before answering its question. A manually authored open scoped question without a session can be associated with the current session through this explicit answer action.

For a compound Question scoped to one or more records, `partial_decision` stages a narrow conclusion and names the remaining scope in `unresolved`. Check both parts in the preview. Confirm the digest only if the conclusion preserves the reply’s exact scope and conditions. Confirmation publishes a resolved sibling with its own ID and the original scope and citations. The original Question remains open for the remainder. Deferring it again keeps that narrower scope. Pin both the original Question and its published sibling for provisional BRDs and advisory plans. In a standalone advisory plan, state each outstanding premise in visible prose and link to its Question with a visible label containing a letter or number. Use Markdown or Wiki links and keep raw HTML out of the required line. The raw reply stays in session history. Sizing uses its own dispositions. Legacy questions without an explicit record scope keep their existing gates.

In terminal Chat, the answer form opens for a new round. Tab and Shift+Tab move between questions. Type an answer, use Ctrl+R to copy and edit a suggestion, Ctrl+D to keep the question pending confirmation, or Ctrl+U to mark the question for withdrawal. Ctrl+S saves the round locally and then resumes the Agent. Esc returns to the composer and F12 reopens the form with its unsent answers during the session. If a write fails midway, Chat identifies the saved answers. The open form refreshes when the Vault changes. When a question version changes, review the new text and scope and use Ctrl+K to confirm your current choice, Ctrl+D to defer it, or Ctrl+Y to accept an imported answer when offered. On reopening, retrying and finishing a partial round, Chat checks each saved answer against its question version and captured source. A changed question or source returns to the form for confirmation. Older sessions that recorded only question paths also require confirmation. Chat messages give separate instructions. In the CLI, when exactly one question is open in a paused session, an ordinary reply answers that question. Multiple open questions require explicit selection. A task message in a session blocked by another session's question does not become that question's answer.

### Edit a Markdown questionnaire

1. In the F12 clarification form, press F5 and enter the export path, or use the Chat command `/questionnaire export exports/rollout questions.md`. Use a new `.md` path relative to the Vault or an absolute path.
2. Open the file in a Markdown source editor. Fill in the answer fields and leave unanswered items blank. Keep the HTML comments and move whole question sections if reordering.
3. In the originating conversation, press F6 in the form and enter the edited file path, or use `/questionnaire import exports/rollout questions.md`. Import loads draft answers into the form. Review them and press Ctrl+S to save the selected replies and resume work. A blank answer with a matching question version or an omitted answer is deferred when there is no existing choice.

The import matches question identities independently of their order. A changed Vault question or edited question wording opens review even when the imported answer is blank. An imported answer also opens review if it conflicts with an unsent answer or a staged withdrawal. Ctrl+Y uses a nonblank imported answer. Ctrl+K keeps the existing choice or defers when there is no existing choice. Ctrl+D explicitly defers the question. An imported change to question wording is review context. Add any clarification you want the Agent to consider to the answer field. The Agent assesses the submitted answers through the normal clarification workflow.

For a coding agent in another host, the same Markdown handoff can use a heading with a stable ID for each independently answerable question, its context and an empty **Answer** field. Return the edited file or paste its contents into the originating conversation. Ask the agent to match replies by ID, surface any changed or unresolved questions and continue the work supported by the replies.

### Answer records

During a clarification phase, Chat keeps each reply in the originating transcript. CLI `--answer`, an ordinary reply to a single pending question, F12, and an imported questionnaire use the same phase. Submitting a round resumes work; it does not publish answers or close the phase. A reply can guide subsequent questions. The Agent stages a concise supported decision with `resolve_clarification`. Independent drafts can proceed; formal writes relying on an unresolved premise still require evidence.

When ready, use `/finish-grilling` in Chat or `chat --session ID --finish-grilling` in the shell. Read the entire preview. Check the scope, sources, decision text and the separate unresolved section. To change a tentative reply, answer its question again and review a fresh preview. To publish, repeat the command with the displayed digest. This writes one Markdown conclusion for the phase and links each confirmed question to its own section. Other questions stay open. A suggestion, a blank field, silence, closing Chat or completing another turn does not confirm anything. Confirmation records the clarification only and grants no business approval.

When Chat resumes, current publication receipts supersede earlier staging notices. Chat displays the application status separately from the assistant reply. For JSON consumers use `turn.finished.clarification_receipts` when present. Only a `published` receipt identifies a confirmed decision. In the originating Chat, use `read_document` with `path` set to `question` and `expected_sha256` set to `question_sha256`. For the decision alone use `path` set to `answer_path`, `expected_sha256` set to `answer_sha256` and `section` set to `question_id`. The digest pins the entire conclusion. Cite the question with its hash so the reviewer can follow the verified answer. The application updates matching staging notices only in the outgoing context. Stored messages and historical tool results stay intact. Other questions in the same publication may still be open. A changed question, conclusion or linked source requires rechecking before relying on the decision.

After an interruption, reopen the originating session and repeat the same confirmation. A changed question or changed cited source requires review. Older per-answer assets and existing source references remain readable; recovery can reconcile an old interrupted write.

Chat refreshes saved question state from the Vault when a session opens and when monitored question files change. F12 is offered for the current answer form or recovery work. In Browse, F9 shows the scope and status of other questions affecting the session. Ordinary Chat instructions and live corrections stay in local session history.

Withdrawal records `withdrawn_by`, `withdrawn_at`, `withdrawal_reason` and `withdrawal_operation_id` and releases the question’s recorded blocks. The original question, scope and any captured response remain available. Its missing information stays unknown and can be requested again if needed. The session stores the confirmed withdrawal plan before publishing its questions. After an interruption, F12 retries confirmed versions. If a note has changed, F12 opens a recovery review even when the answer form is empty. Confirm current withdrawals to finish the batch when all withdrawals can be verified, or discard the remaining withdrawal operations. Both choices preserve the current Vault notes. Open questions keep blocking their dependent work and remain available in the answer form.

Confirmed session deletion first recovers any unfinished answer receipt. It retains verified linked answers and cleans up verified unsubmitted assets. A conflicting answer receipt keeps the session available for recovery. Deletion withdraws open questions with the reason `session_deletion_requested`. The session and tool ledger stay available until all reviewed withdrawals are verified. Reopen the deletion review to see partial progress and finish the operation.

### Force-withdraw a blocking question

If an unusable question keeps drafts blocked, use its exact Vault-relative Markdown path. In Chat, enter `/force-withdraw-question PATH` and confirm the question shown. This operation can run without resuming the question's originating session.

The shell command can also recover an identifiable question when malformed properties prevent Chat or the question list from loading. Close the TUI for that Vault first. Preview the withdrawal, then use the hash printed by the preview.

```sh
pm-agent --vault /path/to/vault questions force-withdraw "07_Decisions/QUESTION-123.md"
pm-agent --vault /path/to/vault questions force-withdraw "07_Decisions/QUESTION-123.md" --expect REVIEW_SHA256
```

Confirmation preserves an exact copy of the old file in `07_Decisions/Snapshots/Question-Withdrawals/` and records `operator_forced_withdrawal` on the question. A malformed file needs an identifiable question type. The preview shows when properties need repair or when a missing, invalid or duplicate ID needs replacement. The withdrawal releases that question's blocks and preserves captured answer files. The missing information stays unknown. Other questions and normal draft checks still apply. If the question changes before confirmation, preview it again. For an interrupted answer-form withdrawal, use F12 to review the current round after recovery.

If a linked answer was interrupted before it reached Chat history, F12 and session deletion can recover it from the version-pinned withdrawal snapshot and the captured answer file. The saved Chat labels the recovered answer as historical input for a withdrawn question. A verification error keeps the pending receipt available for recovery.

## Gates and compatibility

All versioned questions in the workspace apply to Agent draft writes across sessions. The gate checks explicit targets and recorded downstream Wiki links, glossary contexts, repository/material evidence relationships and exact citation paths. Current and proposed draft references are checked, so removing a link or changing the filename does not erase an existing dependency. Unresolved references in the target draft prevent establishing independence. These are conservative structural checks, not semantic dependency discovery.

An invalid scoped question contract blocks Agent writes until the question is repaired or withdrawn. Baseline capture checks every included document before creating a candidate directory. Use the question workflow to create, answer or withdraw questions.

Local reads, source analysis and deterministic reports remain available. MCP tool invocations are blocked while open questions remain because their independence cannot be established from local record paths. The connection may still initialize and discover its configured tools. Once the open questions clear, the normal exact-call MCP decision applies.

Legacy questions without this profile retain the original session-wide draft block. No cross-session scope or answer fingerprint is invented for them. Existing serialized sessions remain readable. Human editing in Obsidian remains available; repairing a question requires preserving actual provenance. The application uses optimistic file checks, not a filesystem transaction or tamper-proof audit.

## Browse questions

F9 or Questions in a document context menu opens a read-only view of scopes, affected documents, captured responses and resolution checks. Enter focuses details; Esc returns to the list and then Browse. O or right-click opens the note. R refreshes; mouse wheel and the scrollbar navigate Markdown details. F6 toggles emoji. Existing chat drafts remain intact.

`pm questions` and `/pm questions` expose the same current data without contacting a model or creating a report. Background refresh includes explicitly cited user-answer assets; invalid or changed responses become visible. No question is resolved by browsing.

See [schema](../00_Governance/Schema.md), [question template](../80_Templates/Question.md) and [evidence policy](../90_Agent/Evidence-and-Clarification-Policy.md).

For a bounded decision before its first draft exists, use record scope with the exact planned managed Markdown path. Project scope takes no target list. Chat returns an invalid question scope for correction before saving any question in the round and closes other tool calls from that response.

## Delivery-focused projects

Edit `clarification_mode` in `00_Governance/Settings.md` and check the effective value with `pm-agent --vault VAULT pm settings`. The starter and projects without the property use `full`. With `delivery-focused`, a classroom deposit rule can hold the large-room requirement while small-room requirements and tests proceed on their own evidence. A missing KPI tracker can remain unknown. A refund approver who determines a system permission still affects the design.

In delivery-focused mode, `pm validate` reports an unknown administrative owner as a warning on a versioned draft BRD, PRD or requirement, or an unscheduled proposed PBI. Leave `owner` null until an actual assignment exists. Domain contexts still need real glossary records. Review, sprint assignment, team readiness and approval retain their ownership and authority requirements. `pm validate --strict` also fails on warnings.

Direct questions declare their decision impact and scope. Explicitly requested management work can proceed; a question using that exception quotes the operator’s request. Use the smallest evidenced scope. Existing notes explicitly classified as incidental management stay open and answerable; switching back to full restores their ordinary scope. Older questions without an impact classification retain their recorded gates. Inspect their affected records and use **Continue independent work** when appropriate. A new mode does not cancel an already-started durable question operation or supply answers.

Without effort or capacity, a planning draft may show, for example, requirements confirmation → booking implementation → acceptance testing. Label it a **dependency/milestone draft**, leave dates open and record any supplied scenario assumptions separately. Formal scheduling still uses the normal evidence and capacity checks.

### Leave one question outside the current task

Inspect permitted source documents and existing-system evidence first. Ask only if different replies change an identifiable current deliverable. State which decision changes, and which item depends on it. Omit incidental details and bring future decisions to their own gate.

In paused Chat use `/exclude-question QUESTION-ID`. In F12 press Esc to return to the composer first. From the shell use `pm-agent --vault VAULT chat --session SESSION --exclude-question QUESTION-ID`. This explicit operator action records the scope choice in the originating session. The Vault question and its dependencies stay open. Use `/continue-independent` (CLI: `--independent`) for supported work. A changed question version is eligible again; a new operator task can have a different scope. Use `/answer QUESTION-ID TEXT` to explicitly answer later. Ctrl+D in F12 defers an answer for one round; Ctrl+U stages an actual withdrawal. Esc returns without submitting.

### Review an execution-only design scope

When an older record-scoped Question names a draft path, it still blocks that path and dependent records. If the operator verifies that **only execution** needs the missing environment, data, access or time, review the known behavior and each intended design path. Leave genuine behavioral decisions open and blocking. Exit the active Chat writer before confirming in another terminal.

    pm-agent --vault VAULT questions execution-scope QUESTION_PATH --target DRAFT_PATH --evidence EVIDENCE_PATH

Inspect the question, evidence and target. Repeat the command with `--expect REVIEW_SHA256` and type the displayed confirmation at the controlling terminal. Repeat separately for each exact REQ, proposed PBI or draft TC path. Use an archived content-addressed Markdown original, or the **resolved Question path** for a published answer (the tool checks its decision section and cited bytes). Resume the originating Chat with `chat --session SESSION --independent`; include the reviewed evidence path and its current SHA in the draft citations. If the draft already changed, preview the new scope before another edit.

The private receipt records the operator action, time and pinned scope. This is a local terminal interaction, not identity authentication. The Question stays open. Exclusion suppresses repetition only. A classification supplies no answer, test result, formal acceptance or permission for a different target; other questions and ordinary grounding, write and approval checks still apply.

A reply can be a decision, a deferral, or ambiguous. Classify it with resolve_clarification. A negative answer can decide scope. Instructions to track a pending decision do not settle it. An operator can prefix a reply with `/defer ` in an answer field or `--answer QUESTION "/defer reason"` to keep it open. Check the complete /finish-grilling preview. Only confirm the supported subset shown as decisions. Other entries remain open and provide no answer evidence. Use a fresh reply to correct the classification before confirming. Reuse the same deferred Question path for equivalent wording with unchanged scope. Never suppress a different decision. On an existing joint BRD and plan scope, cite the published sibling and the open Question. Update the linked draft plan with the current BRD parent first, then refresh its pin if the BRD changes. Keep dependent behavior and deployment gated.

### Check whether a draft applies a published decision

Chat shows each explicitly affected record under its published Question. In `chat --json`, inspect `clarification_receipts[].adoption[]`. For an isolated Brownfield session, `eval observe --case brownfield --fixed` exposes the same rows under `questions[].adoption[]`. Project-wide decisions have no individual targets.

- `pending` means the application lacks current evidence of adoption. `cited: true` means the document pins the current Question. The draft may still leave its policy undecided.
- `reflected` reports an automated reviewer's judgment that a supported unit applies the decision in full, with no contradiction elsewhere in the draft. The reviewer optionally lists the Question ID in that assessment's `applies_decisions`. The application checks the cited decision section, matching session save, review packet, file digest and current sources. The row identifies the unit and packet for inspection.

A missing judgment, an older review, or changed source or draft bytes leave adoption unverified. A changed publication must pass the ordinary Question checks again. Review the relevant text before relying on the result. These observations never rewrite a draft, close other questions, or grant approval.

### Revisit a decision after a draft advances

For Questions opened by a Reviewer, publication verifies the reviewed record path, record-only scope, empty ID list and original source versions. An imported document requires both the original file and its registered extraction. If an older open Question lacks the reviewed versions, obtain a fresh review. Editing the Question or adding a link cannot restore that evidence.

If a reviewed source changes before you answer, the preview can mark the Question **Needs fresh review**. The Question stays open and its evidence is excluded. You can still confirm an independent decision when the affected records, their dependencies and the cited sources are disjoint. A shared source or overlapping scope blocks confirmation.

For existing managed draft targets, list the complete affected scope in `draft_context` and `affected_paths`. Link independent evidence in the Question body. A body link to an affected draft binds the exact publication revision. Before confirmation, any drift invalidates the preview. After confirmation, Chat can reconstruct that historical link from the original bytes and the verified chain of reviewed revisions. This grants no approval of the new text. Unrelated citations keep their strict pins.

A publication may cover several targets. Check the original source pins of those drafts to separate common evidence from sources used only by a sibling. Unmapped citations remain common. Where the original partition cannot be verified, retain all independent pins. If the Question and conclusion still match but publication evidence cannot be verified, `historical_publication` calls for reassessment. Keep the decision on record. Revisit a changed premise explicitly before relying on it again.

Check each **Draft context (scope only)** entry in the conclusion preview before confirming. The version and digest stay in the Question and conclusion. A changed draft before confirmation invalidates the preview. After publication, a later version at the same path with the same record ID and kind needs its own saved review. Cite the Question and original supporting material in each revision. Read the decision section and check the complete draft against it. Inspect each target with `eval observe --case greenfield --fixed`. A pending sibling, real signup or login, production data access, release approval and formal scheduling still need their own evidence or authorization.

A whole Question or conclusion pin cannot independently support adoption. This includes nested Questions and resolved Questions. A verified decision section establishes what was decided. Include separate, readable supporting evidence in the original question body and the reviewed draft’s sources. Adding a source only at review time cannot change the published evidence.

For fixed Greenfield observation, `questions` is `null` with zero or multiple stored sessions. With one session it contains that session’s receipts, possibly an empty list. The BRD and delivery plan checks still run independently. Fixed Brownfield observation retains its single-session limit.
