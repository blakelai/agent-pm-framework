---
type: "Reference"
title: "Chat tool contract"
language: "en"
---

# Chat tool contract

Accepted design for ordinary Chat, 2026-12-30. This supersedes [Delegation and task continuity](Task-Runtime.md) here. [Document lifecycle and validation](Document-Lifecycle-and-Validation.md) still governs every draft. The examples specify the intended contract. Verify implementation coverage separately.

## Ownership

Repeated attempts to infer work from prose, checklist categories and model status left gaps between actual receipts and scheduled work. Use one loop. Capture user input, prepare bounded context, call the model, then return final text or execute tools, persist their results and call the model again. The model selects work, sequencing, independent work before a blocking question and any later adoption. Only the user may change scope, acceptance criteria, replace or cancel the objective. Preserve steering and original instructions across compaction. A final message ends this turn. Neither prose nor a checklist certifies delivery.

Chat owns provider transfer, budget, cancellation, steering, compaction, generic interaction and recovery. Domain tools own typed inputs, permissions, evidence, validation, review and effects. No Deliverables parser, implicit goal, task projection, stage, scheduled revision, automatic decision dispatch or parent/child adoption belongs in Chat. Skills supply guidance. Offer only the following seven built-ins plus authorized configured MCP tools. Reserve submit_grounding_review for the isolated reviewer. Defer optional research delegation.

## Session methods

A new PM conversation starts with the lightweight pm-workflow router. Answer ordinary questions directly. Method choice follows the requested outcome without inferring task boundaries from prose. Leading `$name` tokens and repeatable `--skill` flags replace the operator selection and reset the model specialist. Follow-ups, steering, Continue, answers, preview, reopen and compaction retain both. Rewind restores the input checkpoint and parses the edited prefix. `/skills clear` disables the router and specialist selection until explicit user selection or a new conversation.

`read` with `{"target":{"kind":"skill","name":"pm-brd"}}` replaces the single specialist for subsequent requests. Choosing pm-workflow retires it. User selections are independent. The result carries status ok, kind skill, name and the effective skills with versions and SHA-256 file stamps. No source_ref, evidence, tool grant, approval or change to the user objective follows from activation. Historical receipts describe earlier selections. Current instructions determine the active methods.

Resolve pm_agent.requires and relative references from registered project Skills. Only method text under .agents/skills and 90_Agent/Playbooks qualifies. Declare Playbooks explicitly. Reject cycles and invalid references before switching. Deduplicate dependencies and shared files, bound the set to 32 methods and 120 KB of instructions. Every call in a response retains the originating request’s selection and file stamps through approval, review and dispatch. A skill read records the requested selection for the next author request. The last successful selection wins. Reopening or replaying a receipt cannot rebind sibling calls to unseen instructions. Restore changed files or discard unexecuted work. The reviewer receives its own policy and packet independently. No interactive session migration is required.

## Author contract

Examples pair a request with a result. Paths and handles illustrate values supplied by the workspace.

### search

`{"query":"print","scope":"current","filters":{"kind":"BRD"},"limit":5}` →
`{"status":"ok","items":[{"id":"BRD-1","kind":"BRD","path":"BRD-1.md","title":"Print","snippet":"..."}],"next_cursor":null}`.
Discover current documents, history, sources, authorized repository files and OpenWiki. Continue with cursor and unchanged query. Return typed locators for sources. Empty items succeeds. Snippets confer no evidence. Require exact selection on ambiguity.

Document filters are kind and context. Repository and OpenWiki filters are repo (bare key) and context. For source discovery use an empty query, then select source_id and an optional path prefix in query. Only a registered REPO- source accepts snapshot_id. Pass the returned item.locator directly as read.target. A locator contains the exact Vault path and SHA-256. A repository source_path is relative to its capture and is for pm evidence, never a substitute for the read locator. Binary originals that need an extraction have no text locator.

### read

`{"target":"BRD-1","start_line":10,"end_line":12}` →
`{"status":"ok","document":{"id":"BRD-1","path":"BRD-1.md","version":2},"source_ref":"R1","range":{"start_line":10,"end_line":12},"content":"10 ...\n11 ...\n12 ..."}`.
Accept exact ID, path or typed locator. Bound and number physical lines, support paging, preserve current versus historical identity, version, hash and code authorization. A temporary handle pins exact bytes and returned range. Re-read stale references.

### write_draft

Use the [shared rules for inclusive endpoints, replay and context readiness](Document-Lifecycle-and-Validation.md#evidence-coordinates-and-replay). An invalid reviewer response with no write returns `review_failed` and the candidate digest. The author may proceed on independent work. Provider failure and unknown effects retain their recovery boundaries.

`{"target":"PRD-1.md","base_ref":null,"metadata":{"type":"prd","title":"Booking","parents":["R0123456789abcdef0123"]},"content":"# Booking","citations":[{"source_ref":"R0123456789abcdef0123","start_line":10,"end_line":11}]}` →
`{"status":"saved","document":{"id":"PRD-1","path":"PRD-1.md","version":1,"ref":"R2"},"review":"supported","readiness":"ready","findings":[],"affected_documents":[]}`.
**Structured authorship (standard v14).** Ordinary Chat sends only the Markdown body. Create at a canonical path with type, title and required relationships. The filename stem supplies the ID, except that a glossary uses its context. Native submission also accepts a complete Markdown note. Both compile into the same candidate, policy, locked recheck and save. The application owns identity, language at creation, version, proof, review, approval and readiness. Existing human extensions survive revisions.

On revision send the complete new body and a metadata patch. An empty object retains editable properties. Supplied arrays and nested values replace whole values. Remove allowed optional properties with `"remove":["due_date"]`. Null, identity changes, managed keys and conflicting operations fail. Domain requirements still apply to the result. Omitted citations reuse exact prior evidence ranges only if the sources still match. Replace stale citations explicitly. A full draft read exposes editable_content with calculation slots, editable_metadata, preserved_fields and stale_citations. A preserved relation without a current handle stays stored. Read its target before replacing the list.

Use read by ID or path for discovery. Its session source_ref pins bytes and an inclusive range. Use that handle in relationship arrays, including contexts (glossary), and pair it with the local AC key for covers_ac and ac_requirements. A claim evidence_ref and a published decision_ref have separate authority and belong only in citations. A link in prose such as `{{link:R0123456789abcdef0123|Booking}}` becomes a relative Markdown link. Omitting the label selects the title or path. Code, literal examples and existing Markdown links remain intact. A link is navigation only. Raw text may be cited without qualifying as a named project relationship. Use planning_refs only for machine-readable discussion context, never to schedule work.

At handoff compare the user's original goal and steering with committed IDs, versions, hashes, proof state and adoption per decision target. An earlier save does not prove the requested revision. A material unasked choice remains open. Ask before repeating dependent attempts and continue unaffected work. Checklist status cannot establish acceptance.

For revision use the current target read as base_ref. Never cite the target as independent support. Null is for creation only. The application owns hashes, version, approval and reviewer arguments. Resolve inclusive intervals to canonical path, source version, hash and coordinates. Persist reviewed unit-to-range evidence. Legacy unknown coordinates stay unknown. Reordering or rotating handles alone returns unchanged with stale findings visible. Material content or basis changes increment once.

For unchanged bytes, report `review: supported` only when current evidence and policy verify and the task-independent packet basis matches the recorded save. For a task-free native submission the full digest already represents that basis. Review, approval and commit still bind the full packet, including any task request. A prior valid receipt with a different contract or digest yields `review: historical`, the recorded `review_contract` and partial readiness. Missing proof yields `unverified`. Neither grants current review authority. An unchanged submission performs no write or review. A subsequent operation needing current support must establish it under the current contract.

Preflight type properties, lineage and AC-first TC mapping. Apply scoped policy including approved data safeguards. Report safe partial drafts with explicit dependent blocks. Unrelated validation failures do not veto a save. Review new and substantive revisions against pinned evidence in isolation, without author history or write tools. The reviewer maps units. Distinguish supported, revise_draft and needs_clarification from invalid review or transport failure. Return material findings to the author without opening questions. Skip redundant review for unchanged or purely operational status changes while enforcing policy. After required confirmation or requested preview, save atomically, record compact proof before enrichment and expose affected stale downstream documents without rewriting them.

For BRD creation and revision, scoped review can preserve an explicit session deferral, a captured answer explicitly retained by an unresolved-only proposal, or the open remainder of a verified split. Require original support and an independently reviewed unknown unit linked to each current pinned Question. Derive `pending_decisions` at save. Report `PENDING_DECISIONS` as partial readiness. Audit broken BRD pins as errors. An open dependency grants no approval and cannot support dependent assertions. See [Grounding](../Grounding.md) for the line contract.

The isolated [document review contract](Document-Lifecycle-and-Validation.md#document-review-v3) receives one status per unit and returns every required action against the corresponding line. An issue identifies a correction or a material decision. Check both even when a decision takes priority. A rejected candidate with `revision_required` needs correction or additional cited evidence. A `decision_required` finding identifies a choice. The author can ask or preserve uncertainty and continue independent work. Neither action creates a Question or publishes a decision.

### ask_clarification

`{"questions":[{"id":"reprint","header":"Reprint","question":"Allow reprinting with missing numbers?","options":[{"label":"No","description":"Fill gaps first"},{"label":"Yes","description":"Keep gaps"}]}]}` →
`{"status":"answered","answers":{"reprint":{"answer":"No — Fill gaps first","answer_ref":"A-001","question_ref":"Q-001","kind":"selection","scope":"Allow reprinting with missing numbers?"}}}`.
Prefer one material question with two or three exclusive choices, recommended first, or omit options for open input. UI adds free text, defer and decline. Suspend the original call until real input. Record per-question deferral explicitly, e.g. `{"status":"deferred","question_ref":"Q-002"}`, and cancellation as denied. Resume at the unanswered item. Bind immutable answers to the session and call, never trust local IDs as proof. Keep answers in session evidence. A reply does not publish a decision. Preserve selectable text, links, multi-file browsing, keyboard and mouse. Only dependent operations check unresolved scope.

A runtime `question_ref` binds session, call, Question path and revision. A local ID only indexes the answers in that call. A deferral carries a question reference without answer authority. Typed text such as `/defer` or `undecided` remains text. Only legacy recovery interprets prose as a hold.

The completed input tool result carries the operator’s reply once. Never synthesize a user message or use a transcript position to authorize Chat publication. Bind the private capture to the session, input execution, Question revision, typed reply and affected target pins. A confirmed correction replaces the answer reference without rewriting the original receipt. Recheck the previous reference even if the text later returns to its earlier value.

Every author request refreshes decision state from this session’s captures, current Questions and verified publication and adoption receipts. Formal `pm questions` output can show a null answer while a private answer is available. Use `captured_unpublished` references for a new interpretation. Keep deferred, declined, held and stale scope distinct. Published decisions identify their confirmed section and each pending or reflected target. Recheck evidence after changes. Historical tool errors and model prose confer no authority. If compaction removed the original reply, include the current answer once in the snapshot. Forks inherit no private answer authority.

Verify the Question and all pinned inputs before projecting private replies. Only a current unpublished capture can appear in the outgoing answer history or its compacted replacement. Preserve original receipts privately. If the project inventory cannot be checked, show `unavailable` in Chat and CLI receipts and allow independent conversation. Plain text, JSON, TUI and model requests share this display rule. Publication and writes still require their normal strict checks.

A proposed interpretation can quote a private answer in any field. In request history, retain the proposal call ID, name and outcome, including public document and impact receipts. Omit its arguments and private references. Use the live projection for open scope. Apply the same filter after protocol conversion and before extracting checkpoint references, with no private answers eligible for archival. Preserve the exact local transcript and user messages.

When resuming a partially answered call, bind the whole batch to its original pending execution. For older open captures without references, verify the saved Question revision and session, then match the original answer or deferral to one completed input in the session ledger. A correction retains the original Question identity. Missing or ambiguous evidence requires renewed clarification before preview. Never infer an execution from the current proposal or drop a deferral from the publication receipt.

### propose_decision

`{"title":"Printing","decisions":[{"kind":"decision","scope":"reprint","conclusion":"Block missing numbers","answer_refs":["A-001"],"affected":["04_Requirements/BRD-1.md"]}],"unresolved":[{"question_ref":"Q-002","scope":"first print"}]}` →
`{"status":"published","document":{"id":"D-1","version":1},"affected_documents":["04_Requirements/BRD-1.md"],"unresolved_questions":[{"question_ref":"Q-002","scope":"first print"}]}`.
A conclusion can interpret several actual replies together. For example, two answers about numbering and audit can support `{"kind":"decision","scope":"Reprints","conclusion":"Require a number and audit each reprint","answer_refs":["A-1","A-2"],"affected":["04_Requirements/PRD-PRINT.md"]}`. Use exactly the union of the captured paths. Validate current Question, session, reply, target versions and unresolved scope before publication. A header grants no authority. Keep first print open unless answered separately. Never guess semantic equivalence from text.

The operator sees the proposed interpretation, original replies, paths, remaining gaps and exact publication. Approving this immutable preview authorizes that interpretation only. Deny an unsupported expansion and request a revised summary using the same evidence. Keep the captured text and answer IDs in private provenance. Separate Question locators can reference a single confirmed paragraph. Grounding resolves those locators to its actual lines. Corrections supersede the previous reference after impact review. Denied, deferred, stale and foreign answers confer no authority. Only subsequent separately reviewed edits adopt a publication.

Require the original pin for every affected path, including captured absence. Explicitly selected unresolved captures have the same pin requirement as confirmed conclusions, alone or in a mixed proposal. Verify them when computing membership and again under the publication lock. A previously published split follows the verified sibling and its pinned original through adoption. It cannot grant another decision. Older sessions can reuse a verifiable single-PBI digest. Ask again when evidence is missing. Reject local IDs or ambiguous, stale and foreign references in `unresolved`. Listing a cited question reference splits the confirmed decision from the original open remainder, including for expected-only effort. A distinct deferred Question stays separate. Return the open captures from the saved publication, using the persisted remainder or original question, even when the proposal omitted a deferral.

Decision scope and document impact are independent. A fresh answer cited in a decision is complete unless its Question also appears in `unresolved`. In that case publish only the confirmed portion under one resolved sibling. Preserve the original open Question, reference and remaining scope. Both records retain the complete bounded impact declaration, including planned paths. Validate ID and path declarations separately even if they identify the same record. Every affected draft still needs its own adoption evidence. A shared summary appears once with independently verifiable section locators. Estimate authority remains limited to the original single work package.

With no confirmed content, send `{"title":"Eligibility","decisions":[],"unresolved":[{"question_ref":"Q-002","scope":"Eligibility"}]}`. Return `{"status":"unresolved","published":false,"unresolved_questions":[{"question_ref":"Q-002","scope":"Require eligibility review?"}]}` using the verified inventory and original wording or previously pinned remainder. No approval, publication or new authority follows. For a text answer, record that exact capture digest as explicitly open. Keep its typed disposition and original reference. Correction, withdrawal or changed Question bytes invalidate the binding. This permits discussion of risk and a proposed decision point while the rule stays unknown. It supplies no evidence for the rule, an assignment or a deadline. A planning risk can remain open. A typed deferral cannot authorize a conclusion. For free text the operator checks the interpretation against the captured reply and rejects any unwarranted promotion. No language heuristic can verify that judgment.

Existing published assets, private captures, stable references and in-flight write journals require no migration. Recheck current pins at confirmation and reject a changed preview. Never regenerate a historical asset from a new interpretation.

Select the operation from the pending proposal’s answer and Question references. Recompute it under the writer lock. Include shared and transitive target dependencies in either direction, checking both the original declaration and the current record. Sharing a glossary alone does not select a sibling. Check identity, capture, pins and known absences before accepting a conclusion. A stale relevant Question stops publication. A disjoint unselected answer stays private and separately actionable. Changing it cannot change the authorized conclusion. A malformed inventory still stops mutations.

Each publication uses one ordered inventory for its preview, saved text, journal digest and receipt. Carry current explicit deferrals and verified open split remainders forward for continuity. A confirmed batch may contain unresolved Questions. Keep a prior split under its original Question reference, verify the narrower sibling and its original publication, and carry only the outstanding scope into later summaries. Its confirmed portion keeps its own locator and adoption history. An unrelated publication grants no new authority over that target.

Estimates retain their narrower contract. Bind one PBI revision, the question with exclusions and the actual expected effort. A documentation estimate cannot become whole-package effort. Never infer bounds, QA or sibling estimates.

### update_plan

`{"steps":[{"id":"inspect","description":"Read evidence","status":"in_progress"}]}` →
`{"status":"updated"}`. Allow pending, in_progress and completed. Replace the advisory snapshot independently of transcript and include the latest snapshot after reload and compaction. Refinement within user scope needs no permission. No plan is required, even for writes. No step grants authority or triggers continuation.

### pm

`{"command":"validate","args":{}}` →
`{"status":"completed","result":{"valid":false,"errors":1,"warnings":0,"findings":[...]}}`.
Expose only `intake` for Inbox processing, `evidence` for source capture, `validate`, `coverage`, `plan`, `trace`, `impact`, `status`, `delivery`, `questions`, `materials`, `inspect` and `fingerprint` for checks, reports and forecasts. The same positive list controls schema and dispatch. New commands default to operator-only. Keep repository registration and sync, external imports, settings, exports, preparation, execution and baseline authority with the operator. Configured MCP tools cannot replace built-ins.

A completed audit can fail validation. Derive operation-specific argument and permission checks from the native registry. Preserve separate rights for reports, imports, settings and export. Never accept shell commands. Keep direct /pm and distinguish computed plan from commitment.

### Record identity and replay

`{"command":"evidence","args":{"mnemonic":"BOOK-PRINT-NEED","source":"SRC-17","locator":"page 3","claim":"Print receipts."}}` →
`{"status":"completed","result":{"exit_code":0,"id":"EVD-BOOK-PRINT-NEED","locator":{"path":"01_Sources/Evidence/EVD-BOOK-PRINT-NEED.md","sha256":"…"}}}`.

Use either a material source ID and locator or a bare repository key, relative path and positive integer start and end lines. The capture operation assigns the ID under the Vault writer lock. A mnemonic contains 1–60 uppercase ASCII letters, digits and separating hyphens, without the EVD- prefix. Use the unsuffixed ID when available, then -02, -03 and so on. Reserve occupied IDs even at different paths, and never overwrite an existing destination. Direct CLI --id remains available to existing scripts with the same ownership check. Ordinary Chat cannot choose a full Evidence ID, including via a new draft.

The source locator describes where a claim came from. Multiple claims may cite the same place. Only a persisted session execution identifies a replay. Return its recorded result even when a later allocation would differ. After an interrupted dispatch without a receipt, reconcile before proceeding. A new call or a new CLI invocation is a new operation. Existing valid record names, source digests, repository keys, baseline identities and links stay intact.

### Identity checks by entry point

Use a disposable Vault. These examples describe attempts to make two records own one ID.

| Entry point | Reproduction and boundary |
| --- | --- |
| Native evidence in `sources.rs` and `pm_command.rs` | Supply an existing SRC ID as --id, or move an Evidence note and repeat its --id. Both fail. With a mnemonic the allocator skips a cross-folder owner and an occupied destination. |
| Ingest and Inbox in `sources.rs` and `sources/inbox.rs` | Move a source note then reimport its bytes, or change only the ID at the original path. Both fail before reuse. A matching canonical note, asset digest and format retain the content-derived ID. Inbox also checks its receipt and extraction. |
| Registration and sync in `sources.rs` | Preoccupy REPO-demo and register demo. Registration fails. The registration must have type repository and match both REPO-{key} and the bare repo_id. A moved registration retains its identity. Check this before sync, evidence capture or reading a snapshot. Look up the full generated ID even for an 80-byte bare key. |
| Drafts in `workspace.rs` and `runtime/chat/draft.rs` | Copy the ID into another draft or change it during revision. Both fail. An ordinary Chat draft cannot create an Evidence record in another folder. Structured editing in `validation.rs` checks active and identifiable invalid records. |
| Legacy research in `research/mod.rs` | Occupy its ID at a different path. New materialization fails. Existing identical bytes can be reused. This tool is outside ordinary Chat. |
| Forecast in `planning.rs` | Occupy REPORT-PLAN at another path. Calculation cannot publish a second owner. Reports under 90_Agent/Reports are generated views outside the managed record index. They never reserve a record ID. Search and read expose the stored label as view_id with a null id. Use the returned path and hash locator for the view. Bare IDs always select managed records. No stored ID or historical content is rewritten. |
| Other identifiers | Baseline folders in `baselines.rs`, scenario files in `scenarios.rs`, Question and publication records in `runtime/chat/interaction.rs` and `runtime/grilling.rs` retain their own identity and recovery rules. Trace, inspection, materials and coverage consume existing record identities. A checklist or local question key cannot allocate a Vault record. |

## Interaction and recovery

A confirmation request is an intermediate UI event. Show the exact diff or proposal. Recheck candidate, source pins and authority at execution. Consent applies once to that operation alone. Finish the original call with the operation result, `{"status":"denied"}` or e.g. `{"status":"rejected","findings":[{"code":"stale","field":"base_ref","path":"PRD-1.md","reason":"Target changed. Read it again."}]}`. Include affected scope and lines where relevant. Rejection and denial have no effect. Bound repeated identical failures against unchanged proof. Never automatically resend a denied proposal or retry a paid failure.

Before dispatch cancellation leaves no write. After replacement and before receipt, recover by exact proof or pause with `{"status":"failed","outcome":"unknown","operation_id":"op1"}` and reconcile the original operation. Known non-application uses outcome not_applied. After receipt replay the receipt alone. Never replay uncertain effects.

Use the ordinary command catalog for /new, /sessions, /resume [ID], /delete-session ID, /rewind, /exit, /continue, /steer TEXT during a turn, /status, /budget, /language, /probe, /probe last, /help, /skills, /skills clear, /attach PATH, /pm and /search. Keep $ for Skills and @ for file selection. /session and /quit are hidden aliases. Status reports the saved conversation, pending interaction and advisory plan.

F12 restores input. F7 opens local actions including export/import, corrections and withdrawal. The confirmation picker covers exact permission, publication and draft previews. Recovery displays the original operation. Only undispatched work can be discarded. Retain completed receipts and require an observation for an uncertain dispatch. No bare approval or recovery slash command in ordinary Chat.

Under the workspace writer lock, bind each version 1 request to the saved session, operation, wire call, queue and exact presentation including Question hashes or draft preview. Both adapters verify the current request ID before acting. A partial reply rotates the ID. Reject stale or duplicate input without another model call. Use `chat --json --session ID --inspect` locally. The schema 2 final event includes the current `interaction` and latest ledger `receipt` when available. See [CLI examples](../README.md#stream-chat-execution-events). Request kinds are `request_input`, `request_confirmation` and `recovery`. A response to one kind cannot apply to another.

Rewind forks conversation only. Drop future calls and previews, preserve Vault history and avoid unrelated question gates. Keep Browse and direct CLI. Isolate legacy session recovery including constrained Goal paths, validation requirements and historical receipts. Never silently widen rights, migrate uncertain operations or erase evidence. Ordinary Chat has no /goal, /stage, /continue-independent, /decision-draft or /finish-grilling control.

## Design references and verification

Borrow the [turn boundary][turn], [tool orchestration][tools], [blocking interaction][input] with its [spec][spec] and [wire types][wire], and [compaction seam][compact]. Codex [PlanHandler][handler] emits a UI event and returns Plan updated for the [checklist][plan]. [Explicit Goal][goal] is separate. Independent durable snapshots, domain lifecycle, provenance and confirmed publication are local decisions.

Exercise both provider protocols through offline CLI and TUI. Cover plain Q&A, reload and compact, stale pins, unchanged and changed evidence, partial readiness, review failures, bounded retries, denial, interruption windows, scoped answers, partial estimates, nonzero audits, links and constrained legacy recovery. Track live model trials and human acceptance separately.

[turn]: https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/core/src/session/turn.rs#L624-L894
[tools]: https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/core/src/tools/orchestrator.rs#L179-L209
[input]: https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/core/src/tools/handlers/request_user_input.rs#L75-L103
[spec]: https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/core/src/tools/handlers/request_user_input_spec.rs
[wire]: https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/protocol/src/request_user_input.rs
[compact]: https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/core/src/compact.rs
[handler]: https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/core/src/tools/handlers/plan.rs#L67-L97
[plan]: https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/protocol/src/plan_tool.rs
[goal]: https://github.com/openai/codex/blob/cfbdbdcc4a6308425c91e70d30fca332f1bdd530/codex-rs/tools/src/goal_spec.rs#L37-L65

## Authoring and handoff

The write_draft contract exposes the packaged [Document Authoring Standard](Document-Lifecycle-and-Validation.md#document-authoring-standard-v1) independently of Skill selection. Maintain one version of the shared rules. The evidence policy owns the author's handoff check. Reassess requested outcomes and exceptions before dependent work, after an answer and before reporting completion. A reviewer decision on submitted lines cannot verify an omitted outcome. Keep unresolved effects visible and ask the most consequential material question while independent work continues. No stage transition, automatic answer, inferred permission or extra provider turn follows from this guidance.

[Standard v2](Document-Lifecycle-and-Validation.md#conditional-plans-and-document-authoring-standard-v2) binds the authoring version and selected digest before review. Capacity comparisons require original evidence and the published condition. Package calculations require the exact confirmed input. Read the applicable clauses before preparing citations. Proposal markers grant no scheduling authority.

### Claim handles and external authors

A source_ref identifies a session read window. An evidence_ref selects one
current supported claim within that window. A decision_ref selects a published
conclusion paired with its verified Question. The latter two replace the
entire citation object, never an edit base. Native submission uses the same
read and write_draft tools, review and exact confirmation as ordinary Chat.
There is no claim editing tool. See [document claims](Document-Lifecycle-and-Validation.md#document-claims-and-evidence-resolution).

### Confirming nominal capacity inputs

For conditional planning, cite current settings and label them as assumptions. Ask only when the user needs to confirm those inputs. Use an explicit premise on the existing question and a matching kind on the proposed decision. For example, with the returned answer reference and the same exact target,

```json
{"questions":[{"id":"inputs","header":"Capacity","question":"Use these allocation inputs for the pilot scenario?","premise":"allocation_capacity","affected":["09_Operations/PLAN-PILOT.md"]}]}
```

```json
{"title":"Pilot inputs","decisions":[{"kind":"allocation_capacity","scope":"Pilot capacity","conclusion":"Use the displayed allocation inputs for nominal capacity only.","answer_refs":["A-001"],"affected":["09_Operations/PLAN-PILOT.md"]}],"unresolved":[]}
```

The program displays the exact inputs in the Question and approval preview. Publish only with operator approval. Keep business choices in separate decision entries, even in the same proposal. A changed input invalidates that premise. A user can defer it and continue with an evidenced scenario. See the [allocation authority rules](Document-Lifecycle-and-Validation.md#explicit-allocation-authority-standard-v10).

## Handoff and reported progress

Keep one session-owned instruction history, advisory checklist and operation ledger. Only actual input and steering append user intent. A step may declare outputs as exact Vault paths. For example, a step can be {"id":"spec","description":"Draft the specification","outputs":["04_Requirements/PRD-BOOK.md"],"status":"completed"}. The description and reported status are the author's plan. Reordering, adding work or switching focus cannot rewrite instructions, waive an outcome, confirm a decision or authorize a new scope.

### Receipt window and replanning

Each ordinary user input sets an observation boundary in retained history. This is a provenance marker, not a guess that the user has switched tasks. Answers, confirmations, steering, resumption and compaction preserve that boundary. Prior instructions and the latest checklist remain visible. The model decides whether earlier work still applies. Only the user can waive a requested outcome.

A successful update_plan replaces the complete advisory checklist. Limit the current plan to 512 distinct paths and 64 KiB. Prior tentative paths remain in history only. Count expected writes from the latest checklist updated in this window. Without such a list, report not_enumerated and a null missing count. A verification step need not declare an output. Completing or removing a step proves nothing about delivery.

Join completed operations to their recorded history positions. Show up to 32 documents, prioritizing targets and recorded inputs. Keep the last save separate from the latest submission. Report a current save only for a write in the window with matching current proof. An unchanged submission may verify existing bytes even in a fresh session. It cannot credit an amendment. Show stale proof, unknown units, recorded readiness and rejected attempts for reassessment. An unavailable ledger cannot establish completeness.

Resolve the attempted path before dispatch. For an ID, require that the base pin captured that unique identity and hash at read or save. Record the path in the rejected operation receipt. Later pin replacements, ambiguous rereads and reassigned IDs cannot change it. Attribution grants no authority to write. Current identity and freshness checks still govern every mutation.

Keep earlier question states visible separately. Bring recorded dependencies and applicable adoption targets into the check. Impact alone does not establish a dependency. Compare each requested outcome against the actual revisions and applicable decisions, including earlier work and unanswered exceptions. Respect deferral, decline and stop. Report gaps honestly. The check never grants acceptance, forces another turn or schedules work.

### Revising evidence

A create supplies a citation array. On revision omission keeps exact pins. Use `citations: {"add":[...],"remove":["C…"]}` to change just selected ranges. Each removal key comes from existing_citations in the exact base read and expires with that read. An array or `{"replace":[...]}` replaces the entire basis. Only an unversioned legacy document with no managed proof or evidence metadata starts with an empty basis. Adding its first citations still requires adequate support. Missing managed ranges, malformed data and stale retained ranges block incremental edits. Only current canonical pins reach Markdown.

A link or planning_refs entry supplies navigation. A citation selects evidence. A typed parent, item, AC or assignment keeps its own obligations even if the record also supplies evidence. A typed consumer selecting current supported lines need not assume all unresolved choices on an incidental source. Unknown, stale or missing support cannot narrow impact. A discussion can reference evidenced work without scheduling it. Reviewed decisions still require the applicable published scope and unresolved choices remain visible.

Offer aggregate demand only when one role and person-day label covers every interval. Check recognized units and registered roles independently across the cited ranges and any trailing dimension corrections. Offer no handle for incomplete labels. An explicit comparison can supply an unspecified role for independent review. It cannot override a role or convert conflicting units. Reapply the same checks during audit. A source estimate requires a Markdown table with Scope, Role, O, M and P in that order (localized scope and role headers are accepted). The contract measures these estimates in person-days. A reviewed native PBI table keeps its whole-package scope. Recheck the source schema and values at selection and audit.

For a saved comparison use `{"name":"balance","operation":{"op":"compare","capacity_ref":"<capacity operand_ref>","demand_ref":"<interval or PERT operand_ref>"}}` in metadata.calculations. Use `{"name":"load","operation":{"op":"pert","operand_ref":"<estimate operand_ref>"}}` for expected effort. Put each slot alone below its qualitative role and scope premise. Read the source to check eligibility. A pm plan report with zero scheduled demand does not estimate unscheduled work.

### Execution plans and handoff evidence

The user owns scope through instructions and steering. The model may reorder work, track substantial tasks with update_plan and ask about a material choice even if it has no Question yet. Explicit stops, deferrals and declines take precedence. No plan is required to write or finish. With no declared outputs the inventory is not_enumerated and missing counts are unknown. Attribute ID-addressed attempts through the operation receipt bound to the verified base identity at dispatch. No preceding save in that Chat is required. Later reads and catalog changes cannot rebind the receipt. For each saved path the handoff reports its latest committed version, hash and current proof separately from later completed submissions, including unchanged and not_applied. This observation cannot establish that the user's requested revision was delivered. Check instructions, remaining choices and per-document adoption before reporting completion. No new goal record, inferred scope change or automatic continuation is created.

### Navigating review evidence

For a current reviewed claim, read may return up to six original_ranges with paths, digests and inclusive lines. These are navigation hints from public proof, never new pins. Read the original before selecting a range. An existing evidence_ref is still limited to eligible lineage and unit scope. Review failures distinguish a background citation from a misplaced Reviewer locator. Correct the assertion or select appropriate original evidence explicitly. No selection automatically refreshes a stale citation.

### Structured estimate and scenario edits

For a PBI, submit e.g. `metadata.estimates = [{"role":"QA","optimistic":0.5,"likely":1,"pessimistic":1.5}]`. Put `{{estimates}}` alone under the estimate heading. A revision omits the field to retain all rows, supplies the full replacement array to edit or removes the field and slot together. The editable view projects the slot after checking the stored table. An untouched legacy table can stay unchanged.

Read the original declared estimate including its conditions, or read a reviewed PBI. Use `pm plan` or read People. The bounded `comparison_templates` list pairs currently selectable operands from recent reads. Copy the desired operation into a named calculation after checking its periods, scope and assumptions. When no matching pair appears, check both reads, the whole estimate scope and role. Leave unsupported demand unestimated. A missing template never means zero. Date labels and source quantities belong in the applicability statement when useful. Keep derived results in the generated rows.

## Located decisions in document review

The v18 review packet includes the latest explicit Chat instruction when available as `task_request`, plus public Question titles and hashes for `impact_only` paths. These are private review context, outside the numbered evidence inventory. Never forward the transcript, private clarification answers, Author methods or permissions. Neither field changes the task or authorizes a claim.

For `decision_required`, include an eligible obligation locator in the unit's evidence or an exact `reason.request_quote`. The Author receives the checked location in `scope_anchor`. A missing or invented anchor fails the review contract. The Author uses the existing clarification interface only for a material unresolved choice, respects deferral and continues independent work. A proposed extension does not block the current scope.
