---
type: "Reference"
title: "Source-to-claim review before Agent writes"
language: "en"
---

# Source-to-claim review before Agent writes

Every Agent runtime `write_draft` call first checks the existing draft contract, then requests a separate source-to-claim review from the selected provider. The reviewer receives the proposed final document and complete cited source bytes in a fresh context. It receives no author conversation, custom Skills, MCP tools or write capability. Its single response function submits a review; it cannot perform an action.

## Evidence and decisions

The runtime follows versioned `sources` links through upstream documents to their original evidence, and includes captured user answers when a cited clarification record has valid answer provenance. Upstream generated prose is a claim to review, not independent authorization. The packet pins the candidate, source versions, document language, review policy and response schema. At most 64 sources, 256 KiB of candidate plus source content and 256 nonempty body lines are accepted; oversized packets fail without truncation.

The packet also inventories every nonempty body line, including headings, tables, code and comments. The reviewer must assess each unit exactly once and explain all assertions within it. Supported units require literal quotations from supplied sources and a rationale connecting those quotations to the claims. Other classifications distinguish explicit unknowns, structural text without assertions, and items requiring clarification. Each finding names an unresolved unit by its packet ID, and every unresolved unit needs a finding. Several findings can select the same unit. The application attaches the full text of that unit from the pinned candidate, and the overall decision must agree with those findings. The runtime checks coverage, quote existence and consistency; it cannot prove that a quotation logically supports a claim or that the model classified the line correctly. Frontmatter remains in the complete candidate for review and is also checked by the existing draft contract; this line inventory covers the body.

A supported review permits the existing draft writer to run after the packet is checked again for changes. Interactive Chat presents supported PRD drafts for explicit confirmation first, with one pending draft preview at a time.

The application records the selected candidate line for each finding. A review requiring an operator decision supplies an actual question and material request in the project language. The runtime creates and surfaces a scoped Question for that draft, keeps downstream work pending, cancels remaining parallel calls and pauses. No answer, owner, date or approval is invented. The user can supply the answer or explicitly continue independent work through the existing clarification workflow.

Invalid response schemas, omitted source or candidate coverage, invented source quotations, inconsistent decisions, unmatched candidate quotations, extra function calls, provider failure and cancellation leave the draft unwritten. A changed source, target or language requires a new review. Provider failures and refusals are never retried automatically. At most one additional reviewer request is allowed per pending operation. Three isolated contradictions qualify: findings exclusively on unknown units, a question-free revision mislabeled with a decision finding, or an otherwise supported review with a schema-valid but incorrect source ID inventory. A bad quotation, malformed schema or invalid prerequisite never qualifies. The retry checks the original packet, policy, execution bindings and recorded response. Dispatch consumes the allowance even if interrupted. If the reviewer requests clarification with no unresolved assessments and all findings point to explicitly unknown units, the runtime identifies those units and asks for a complete reassessment under the same policy. The complete response must pass all other checks first, including source quotations, scope and prerequisite references. Resuming a saved repair rechecks the original response. This request counts against the budget. It grants no evidence or approval. A second contradiction stops the write, including after restart. Discard the pending draft and re-plan if repair failed. An explicit token/evaluation guard can pause after a review; an unchanged pending draft reuses that recorded result after an explicit continuation instead of charging for the same review again.

## Accounting and evidence

Review requests count in the same durable session ledger as author requests. Only service-reported usage is recorded. Normal use still has no request-count cap. Cancellation during the read-only review is a cancelled request, not an uncertain document write.

Private session records retain review packets, candidate/source hashes, request numbers, completed model responses, per-unit assessments and parsed decisions or errors. The wire packet gives each sorted source path a one-based integer source_id. Use these IDs in checked_sources and in each evidence object, for example `{"source_id":2,"start_line":4,"end_line":9}`. They apply only to this packet. The numbered_lines view counts physical lines from one, including blanks. Both ends are inclusive. Use equal endpoints for one line, one span for adjacent rows, separate spans for gaps or different sources. Each assessment accepts at most 16 nonoverlapping spans with at most 16,000 characters each. A forecast field still requires its exact single source line. The runtime resolves the pinned original bytes, preserving intermediate line endings, and records path, hash, line range and original text. Earlier quote-only audit entries remain readable. Changed review contracts require fresh review. The response must account for every supplied source path, including identical content stored at different paths; this is a coverage declaration, not proof of attention or truth. Runs list recorded outcomes; saved draft tool results reference the packet hash. Evaluations preserve these session records with their evidence hashes. Review prose is not streamed into the author's answer. Source material and stored packets can be sensitive and belong inside the project's existing access boundary.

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
