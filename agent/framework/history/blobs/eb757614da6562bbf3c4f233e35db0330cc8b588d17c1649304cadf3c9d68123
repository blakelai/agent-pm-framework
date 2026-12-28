---
type: "Reference"
title: "Source-to-claim review before Agent writes"
language: "en"
---

# Source-to-claim review before Agent writes

Every Agent runtime `write_draft` call first checks the existing draft contract, then requests a separate source-to-claim review from the selected provider. The reviewer receives the proposed final document and complete cited source bytes in a fresh context. It receives no author conversation, custom Skills, MCP tools or write capability. Its single response function submits a review; it cannot perform an action.

## Evidence and decisions

Create a BRD at `04_Requirements/BRD-<key>.md` with the unused filename stem as its ID. Use ASCII letters, digits, underscores and hyphens, up to 80 bytes including the prefix. For existing BRDs preserve the exact path and unique ID even when the filename differs. The `draft_target` field on eligible BRD search results identifies a candidate. Check the current record, hashes and permissions before editing. Use the same path for affected Questions. Correct mechanical path errors before requesting review or an operator decision.

The review packet’s `decision_scope` identifies the target, published Questions with verified answer intervals and Questions that provide context only. Read the exact decision and its limits. Deferring timing or exceptions cannot authorize another feature or a future adoption decision. Remove invented scope or correct faulty citations through a `wording` finding and `revise_draft`. Use a `decision` finding and `needs_clarification` only for a material unresolved choice needed now. Explain the source, alternatives and effect on the current work. Selected BRDs expose this as `needs_decision`. An applied decision annotation must cite that decision’s verified answer body on the same supported unit. This check establishes provenance. Meaning still requires independent judgment.

Before submitting an atomic requirement, link its supporting EVD records in the nonempty `evidence` list and cite each EVD and its original sources. A pinned PRD and a source citation alone leave the requirement incomplete. Native Chat returns `EVIDENCE_REQUIRED` before review or save if the list is absent or empty. For a PBI’s `satisfies` or a test case’s `requirements`, Chat checks the linked requirements and their current evidence, including pins inherited through versioned sources. Repair an incomplete requirement first, then reread and cite its new version. Unrelated requirements and origin-only enablers do not need changes.

The runtime follows versioned `sources` links through upstream documents to their original evidence, and includes captured user answers when a cited clarification record has valid answer provenance. Upstream generated prose is a claim to review, not independent authorization. The packet pins the candidate, source versions, document language, review policy and response schema. At most 64 sources, 256 KiB of candidate plus source content and 256 nonempty body lines are accepted; oversized packets fail without truncation.

The packet also inventories every nonempty body line, including headings, tables, code and comments. The reviewer must assess each unit exactly once and explain all assertions within it. Supported units require literal quotations from supplied sources and a rationale connecting those quotations to the claims. Other classifications distinguish explicit unknowns, structural text without assertions, and items requiring clarification. Each finding names an unresolved unit by its packet ID, and every unresolved unit needs a finding. Several findings can select the same unit. The application attaches the full text of that unit from the pinned candidate, and the overall decision must agree with those findings. The runtime checks coverage, quote existence and consistency; it cannot prove that a quotation logically supports a claim or that the model classified the line correctly. Frontmatter remains in the complete candidate for review and is also checked by the existing draft contract; this line inventory covers the body.

For a first BRD or conditional plan with deferred decisions, a supported review requires original evidence and an explicit `unknown` assessment. When a line links directly to a deferred Question, at least one line linked to that Question must be assessed as unknown. The diagnostic lists the linked candidate unit IDs. Separate mixed claims before resubmitting. A rationale alone cannot change a classification. Without an explicit mapping, the reviewer remains responsible for matching the unknown to the decision. No retry or publication is triggered.

A supported review permits the existing draft writer to run after the packet is checked again for changes. Ordinary authorized drafts save automatically. Request `--preview-drafts` to inspect each proposal before saving.

For BRD, PRD, requirement, PBI, testcase, plan, delivery_plan, glossary, design and contract drafts, omit `version`. The writer assigns 1 to new documents and advances the previous positive integer once for a change to content or evidence, including a changed decision pin. A legacy draft missing a version receives 1 on its next authorized reviewed save, even with unchanged prose. Other files keep their original bytes. A malformed version requires correction. Glossary, design and contract remain outside the decision picker. Reordering equivalent source pins, changing a timestamp or proposing another version leaves the bytes unchanged. An identical valid submission returns `draft_unchanged` with current review proof or `draft_revalidation_required` without it. Neither adds a write or review. Ordered domain lists retain their order. The reviewer sees the exact revision that will be saved.

A `draft_unchanged` response creates no save receipt. A `draft_revalidation_required` response means matching text lacks current review proof in this session. Inspect the file and supporting evidence independently. Neither response approves manual edits. Recheck downstream freshness after an upstream change. Update each affected draft only when its own content or evidence changes. Computed `REPORT-PLAN` snapshots remain under `pm plan`.

The application records the selected candidate line for each finding. A review requiring an operator decision supplies an actual question and material request in the project language. The runtime creates and surfaces a scoped Question for that draft, keeps downstream work pending, cancels remaining parallel calls and pauses. No answer, owner, date or approval is invented. The user can supply the answer or explicitly continue independent work through the existing clarification workflow.

## When a review can be repeated

Invalid reviews leave the draft unwritten. Provider failures, refusals and cancellations never trigger an automatic retry. A changed source, target or language requires a fresh review.

Chat and `--review-source` share **one additional reviewer request per pending operation**. It counts against the session budget. Dispatch spends the allowance even if interrupted. Reopening the session does not reset it. The application checks the saved response, candidate, evidence, policy and execution scope before requesting a complete reassessment.

Before retrying, reusing a receipt, previewing or saving, Chat checks the original tool call and execution, the preview requirement and the applicable baseline manifests and approvals. A change to those inputs or the review instructions stops publication. Restore the original inputs or discard the pending draft and re-plan. An unfinished function call cannot authorize a save, even if the response envelope reports success. Public diagnostics give a reason and available schema or line coordinates. The full response stays in the private session.

An otherwise supported ordinary review may have unexpected fields directly on an assessment. This is the only schema exception eligible for reassessment. The application checks a temporary copy without those fields solely to determine eligibility. Every other check must pass, including every evidence locator. The original response remains rejected and recorded. A valid citation cannot excuse a second citation that includes a decision marker.

The same allowance covers eligible contradictions such as findings exclusively on unknown units, a question-free revision mislabeled with a decision finding, an incorrect source ID inventory or an isolated decision citation that includes its delimiters. These cases retain their own evidence and prerequisite checks. Combining a citation defect with unexpected assessment fields stops the write.

The new response must pass the full review. A second failure stops the write. Discard the pending draft and re-plan. An unchanged completed review can be reused after a budget pause and explicit continuation. A supported source review produces a preview only. The operator must confirm its exact token with `--accept-source` before replacement. Neither the retry nor the preview grants project approval.

## Accounting and evidence

Review requests count in the same durable session ledger as author requests. Only service-reported usage is recorded. Normal use still has no request-count cap. Cancellation during the read-only review is a cancelled request, not an uncertain document write.

Private session records retain review packets, candidate/source hashes, request numbers, completed model responses, per-unit assessments and parsed decisions or errors. The wire packet gives each sorted source path a one-based integer source_id. Use these IDs in checked_sources and in each evidence object, for example `{"source_id":2,"start_line":4,"end_line":9}`. They apply only to this packet. The numbered_lines view counts physical lines from one, including blanks. Both ends are inclusive. Use equal endpoints for one line, one span for adjacent rows, separate spans for gaps or different sources. Each assessment permits at most 16 input spans of up to 16,000 characters each. After checking every raw locator and the authority of overlapping spans, review and replay drop exact duplicates and contained spans only within the same assessment and pinned source. The enclosing quote stays unchanged. Support and required citation counts are checked on the retained spans. Unrelated context remains subject to its own evidence rules. Partial overlaps cannot authorize a write. An otherwise valid supported response can receive one correction within the existing shared repair allowance. The original response remains in the session. A forecast field still requires its exact single source line. The runtime resolves the pinned original bytes, preserving intermediate line endings, and records path, hash, line range and original text. Earlier quote-only audit entries remain readable. Changed review contracts require fresh review. The response must account for every supplied source path, including identical content stored at different paths; this is a coverage declaration, not proof of attention or truth. Runs list recorded outcomes; saved draft tool results reference the packet hash. Evaluations preserve these session records with their evidence hashes. Review prose is not streamed into the author's answer. Source material and stored packets can be sensitive and belong inside the project's existing access boundary.

## Limits

This is an automated model check using the same configured provider and model with an independent context. It can miss an unsupported claim or reject a valid one. Source quotations make the judgment inspectable, but related text can still be mistaken for sufficient evidence. Reviewing each line increases the response size and service-reported usage. A supported result is not truth certification, authenticated human review, project approval or readiness. Human semantic review remains separate.

The guard applies to Agent runtime draft writes. Human edits in Obsidian or typed forms, low-level library writers, historical drafts and direct deterministic PM operations are not retroactively reviewed by this mechanism. Ordinary assistant prose also remains subject to evidence policy rather than this document-write gate. Test fixtures exercise the enforcement path; live observations evaluate the selected model's judgments.

See [evidence policy](../90_Agent/Evidence-and-Clarification-Policy.md) and [clarification](Clarification.md).


For new test designs, put scoped acceptance links in TC front matter, e.g. `covers_ac: ["PBI-001#AC-01"]`, with requirements and pinned PBI citations. Read the reverse mapping using pm coverage. Leave the existing PBI unchanged.


### Routing a gap

Use a wording finding for a removable assertion such as “no prerequisite exists” when the source merely omits it. Return revise_draft with empty question and body for wording alone. Leave downstream-only choices open until needed. For an actual decision, explain the effect on this draft and unit, and ask a concrete question or identify its ready prerequisite. In mixed reviews return needs_clarification. Only the material questions enter the scoped interview. All unresolved claims still prevent this write. Neither revision nor contract repair supplies business evidence.

### Reusing a read and checking freshness

For project source data, cite a successful `read_document` result as
`{"source_ref":"<returned value>"}` or supply the original path and SHA-256.
A reference is scoped to this Vault and Chat (last 256 distinct read pins).
Reread and review changes after expiry or drift. The reference expands to
the original pin before review. It conveys no publication or approval.
The target's own digest belongs only in `expected_hash`.

`pm validate` reports drift on declared source pins as warnings, with the
downstream record and the recorded and current hashes when available.
`pm coverage` keeps structural links and historical `passed_runs`.
Inspect `design_freshness` per case and `current_pinned_passed_runs` for the
subset with current design pins. Legacy cases without inventories are
unverified for this comparison. No automatic pin updates occur.

Before a new done transition, review affected case dependencies. A PBI
schedule or completion update can leave the AC basis intact only if the
exact pinned prior bytes are available at transition or from a retained
supported review of the same case, and the body and all other metadata
match. Matching declaration labels alone cannot establish this. A stale
pin still appears in diagnostics. Baseline and execution checks still apply.
