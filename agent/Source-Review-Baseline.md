---
type: "Reference"
title: "Source review acceptance baseline"
language: "en"
---

# Rechecking evidence after a source edit

Run these controls from agent/ with synthetic Vaults. A hash change establishes a byte difference. Only review can establish a change in meaning.

| Stage | Observable boundary | Stable control |
|---|---|---|
| Intake and read | Preserve immutable intake and repository snapshots. Read the actual path and digest. A Chat source_ref names that observation in this session. Only expected_hash names the draft being changed. | native_source_ref_reopens_and_rechecks_before_review |
| Change | An evidence correction can change a requirement after two PBIs and a TC cited it. Record both hashes without rewriting consumers. A missing path cannot be followed by guessing a matching ID. | native_source_review_orders_evidence_before_consumers |
| Discovery | pm validate shows direct issues. pm impact ID follows document/context references in affected. pm coverage shows design links and propagated uncertainty. Inspect source_review separately in all three. | For a common requirement and a QA PBI citing DEV, review DEV first, then QA, then the shared case and plan once each. |
| Authoring | Read the frontier and its sources. Compare old and current claims, AC and scope. Submit a complete supported candidate with current pins via write_draft. Recompute after each save. No update to the historical source or automatic re-pin. | Reviewed draft replay and chat_cli_reopens_and_applies_only_the_named_draft_preview |
| Confirmation | Where a preview is required, reopen the same session and confirm only its exact preview. Changes to the pinned packet or relevant baseline require new review. | chat_draft_preview_rejects_changes_to_the_original_source_or_baseline |
| Projection | A report rerun on the same business date and inputs leaves the citation current. A new input can change the hash even when rounded numbers match. | report_pins_survive_recalculation_but_not_input_changes |
| Execution | Keep coverage links visible independently of freshness. Verify the exact baseline, owner, estimate applicability, passing runs and UAT separately. | native_coverage_distinguishes_design_from_current_pins_and_preserves_history |
| Decisions | A question is context. Only a verified current publication can establish the scoped decision. Pending QA stays pending after confirming development. A plan revision must still pass source and approval checks. | partial_estimate_review_whole_history_and_split_round |

## Replay

Use `pm-agent --vault V pm validate --json`, `pm-agent --vault V pm impact REQ-PAPER` and `pm-agent --vault V pm coverage`. These commands can generate reports. Use a disposable copy. Run `cargo test --offline --locked --test integration source_review`, `cargo test --offline --locked --test delivery`, `cargo test --offline --locked --test planning` and the named integration filters above. Use the same local synthetic fixed provider as the other integration tests.

For live observation freeze a separate synthetic copy before operator actions. Log the source and binary revision, fixture, request and tool counts, intervention, review outcomes, preview versus persisted hashes, unresolved IDs and CLI exit codes. Never treat one model's chosen edits as the CI oracle.

## Reading the queue

* Inspect `source_review.frontier` for draft paths to review now. Each step identifies the exact target SHA-256, upstream blockers and direct issues (source path, recorded/current digests when known, status and impact). Inspect the bytes again before writing. This diagnostic does not grant edit or approval rights. Existing Material Reviews use the separate `source_reviews` field.
* Follow recorded source edges only. Impact starts at a selected document and includes its consumers and their prerequisites. Packet errors focus on the requested citations and their own prerequisites. A missing asset, invalid pin or unavailable record needs source resolution. Do not assume a rename, infer a pin from a hyperlink or reuse an ID in place of the observed path. Resolve ambiguous IDs and cycles manually. A cycle or its downstream records stay off the frontier. Controlled records need their own review process.
* A downstream step waiting on an upstream record may still match all direct hashes. Recheck after saving its parent. Look for stale direct pins even when AC labels match. Where a verified prior payload is unavailable, leave semantic impact for review. A formatting edit can require review without proving a changed rule.
* Grounding checks Question context in the decisions directory, including nested typed manual Questions. A pending note alone cannot support a claim. A nested note gains no publication authority. The native publication flow still uses canonical Question paths, paired hashes and exact decision sections. This does not implement a general nested Question lifecycle. Human and model review must still check that other evidence actually supports each claim.
* Reopen with the same session and re-read any stale pin. Never apply an old preview to changed inputs. The queue cannot restore an expired estimate receipt, authorize baseline replacement, choose a prose edit range, or confirm an operator decision.

Run `cargo test --locked --offline --test integration source_review` to exercise the shared branch, controlled and ambiguous records, native Chat resubmission, confirmation replay, unrelated missing source and manual Question controls. The synthetic chain checks exact writes from PBI to case to plan and a downstream PRD preview. These are separate from a live model choosing to perform the work.
