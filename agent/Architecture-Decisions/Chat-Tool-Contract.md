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

## Author contract

Examples pair a request with a result. Paths and handles illustrate values supplied by the workspace.

### search

`{"query":"print","scope":"current","filters":{"kind":"BRD"},"limit":5}` →
`{"status":"ok","items":[{"id":"BRD-1","kind":"BRD","path":"BRD-1.md","title":"Print","snippet":"..."}],"next_cursor":null}`.
Discover current documents, history, sources, authorized repository files and OpenWiki. Continue with cursor and unchanged query. Return typed locators for sources. Empty items succeeds. Snippets confer no evidence. Require exact selection on ambiguity.

### read

`{"target":"BRD-1","start_line":10,"end_line":12}` →
`{"status":"ok","document":{"id":"BRD-1","path":"BRD-1.md","version":2},"source_ref":"R1","range":{"start_line":10,"end_line":12},"content":"10 ...\n11 ...\n12 ..."}`.
Accept exact ID, path or typed locator. Bound and number physical lines, support paging, preserve current versus historical identity, version, hash and code authorization. A temporary handle pins exact bytes and returned range. Re-read stale references.

### write_draft

`{"target":"PRD-1.md","base_ref":null,"content":"<complete Markdown including domain properties>","citations":[{"source_ref":"R1","start_line":10,"end_line":11}]}` →
`{"status":"saved","document":{"id":"PRD-1","path":"PRD-1.md","version":1,"ref":"R2"},"review":"supported","readiness":"ready","findings":[],"affected_documents":[]}`.
For revision use the current target read as base_ref. Never cite the target as independent support. Null is for creation only. The application owns hashes, version, approval and reviewer arguments. Resolve inclusive intervals to canonical path, source version, hash and coordinates. Persist reviewed unit-to-range evidence. Legacy unknown coordinates stay unknown. Reordering or rotating handles alone returns unchanged with stale findings visible. Material content or basis changes increment once.

Preflight type properties, lineage and AC-first TC mapping. Apply scoped policy including approved data safeguards. Report safe partial drafts with explicit dependent blocks. Unrelated validation failures do not veto a save. Review new and substantive revisions against pinned evidence in isolation, without author history or write tools. The reviewer maps units. Distinguish supported, revise_draft and needs_clarification from invalid review or transport failure. Return material findings to the author without opening questions. Skip redundant review for unchanged or purely operational status changes while enforcing policy. After required confirmation or requested preview, save atomically, record compact proof before enrichment and expose affected stale downstream documents without rewriting them.

### ask_clarification

`{"questions":[{"id":"reprint","header":"Reprint","question":"Allow reprinting with missing numbers?","options":[{"label":"No","description":"Fill gaps first"},{"label":"Yes","description":"Keep gaps"}]}]}` →
`{"status":"answered","answers":{"reprint":{"answer":"No","answer_ref":"A-001"}}}`.
Prefer one material question with two or three exclusive choices, recommended first, or omit options for open input. UI adds free text, defer and decline. Suspend the original call until real input. Record per-question deferral explicitly, e.g. `{"status":"deferred"}`, and cancellation as denied. Resume at the unanswered item. Bind immutable answers to the session and call, never trust local IDs as proof. Keep answers in session evidence. A reply does not publish a decision. Preserve selectable text, links, multi-file browsing, keyboard and mouse. Only dependent operations check unresolved scope.

### propose_decision

`{"title":"Printing","decisions":[{"kind":"decision","scope":"reprint","conclusion":"Block missing numbers","answer_refs":["A-001"],"affected":["BRD-1"]}],"unresolved":[{"question_id":"initial","scope":"first print"}]}` →
`{"status":"published","document":{"id":"D-1","version":1},"affected_documents":["BRD-1"],"unresolved_questions":["initial"]}`.
Show original answers, precise scope, conclusion and open remainder together for mandatory confirmation. Reject expansion from reprint to first print. Denial leaves scope open. Allow a revised proposal using captured answers without re-asking. Publish once and let the model choose subsequent reads and edits. Preserve partial, ambiguous and deferred authority. For estimates bind an exact PBI and only confirmed fields such as expected effort. Never infer bounds, QA or other targets. Forecasts remain forecasts.

### update_plan

`{"steps":[{"id":"inspect","description":"Read evidence","status":"in_progress"}]}` →
`{"status":"updated"}`. Allow pending, in_progress and completed. Replace the advisory snapshot independently of transcript and include the latest snapshot after reload and compaction. Refinement within user scope needs no permission. No plan is required, even for writes. No step grants authority or triggers continuation.

### pm

`{"command":"validate","args":{}}` →
`{"status":"completed","result":{"valid":false,"errors":1,"warnings":0,"findings":[...]}}`.
A completed audit can fail validation. Derive operation-specific argument and permission checks from the native registry. Preserve separate rights for reports, imports, settings and export. Never accept shell commands. Keep direct /pm and distinguish computed plan from commitment.

## Interaction and recovery

A confirmation request is an intermediate UI event. Show the exact diff or proposal. Recheck candidate, source pins and authority at execution. Consent applies once to that operation alone. Finish the original call with the operation result, `{"status":"denied"}` or e.g. `{"status":"rejected","findings":[{"code":"stale","field":"base_ref","path":"PRD-1.md","reason":"Target changed. Read it again."}]}`. Include affected scope and lines where relevant. Rejection and denial have no effect. Bound repeated identical failures against unchanged proof. Never automatically resend a denied proposal or retry a paid failure.

Before dispatch cancellation leaves no write. After replacement and before receipt, recover by exact proof or pause with `{"status":"failed","outcome":"unknown","operation_id":"op1"}` and reconcile the original operation. Known non-application uses outcome not_applied. After receipt replay the receipt alone. Never replay uncertain effects.

Retain /new, /resume, /sessions, /delete-session, /rewind, /status, /budget, /language, /probe, /skills, skill and file mentions, /attach, /pm, /search, /answer, /questionnaire, withdrawal, /continue, /steer, /exit, approval, discard and reconciliation. Rewind forks conversation only. Drop future calls and previews, preserve Vault history and avoid unrelated question gates. Keep Browse and direct CLI. Isolate legacy session recovery including constrained Goal paths, validation requirements and historical receipts. Never silently widen rights, migrate uncertain operations or erase evidence. Ordinary Chat has no /goal, /stage, /continue-independent, /decision-draft or /finish-grilling control.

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
