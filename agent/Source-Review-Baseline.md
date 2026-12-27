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

## From a published partial estimate back to the risk draft

Use this Chat CLI path when the original session is waiting on the other half of a split estimate. Stop pending tools and finish any in-flight confirmation first. Inspect the corrected requirement and its effect on scope, effort and dependencies before accepting anything.

```sh
pm-agent --vault "$V" pm validate --json
pm-agent --vault "$V" chat --session "$S" --review-source "$P"
pm-agent --vault "$V" chat --session "$S" --review-source "$P" --accept-source "$TOKEN"
pm-agent --vault "$V" pm coverage
```

Choose one eligible frontier path P at a time. The review sends the unchanged body with proposed current source digests and one native revision increment (1 for a legacy unnumbered draft) to the normal grounding reviewer. Inspect the diff, identified sources, open question and expectation. The token accepts only that reviewed revision and explicitly renews the shown expected effort for unchanged work. To decline, use cancel in place of TOKEN. Closing the terminal after preview writes no draft. If the rule, estimate, prerequisites or work scope actually changed, decline and obtain a new decision. The operator must judge applicability. No model response can accept a preview.

Repeat discovery after each save. The action only handles the original proposed package pair and directly mapped draft cases. It only updates existing typed requirement references or a package reviewed in this pair. Legacy combined questions, edited work, immutable evidence, unrelated decisions and other document types need separate review. Previous receipts remain in the session audit. If the final session save fails after the atomic file replacement, repeat the same command with its original token. A persisted intent pins the session, operator acceptance, exact target before and after, source packet, relevant questions and baseline context. New scoped receipts also pin the dependency closure. A separate valid question outside the closure can change. A new intersecting or malformed scope must stop recovery. Journals without the scope version retain their original all-question fingerprint. Only an unchanged preimage may be replaced. Only the exact reviewed postimage can finish without another write. A changed input or ambiguous state requires reconciliation. Never edit a pending receipt manually.

Then use `chat --session "$S" --independent` on the same Vault and review the new plan preview separately with `--apply-draft`. The outstanding sibling, missing total and allocation gates still apply. Replay with `cargo test --locked --offline --test integration partial_estimate_review_whole_history_and_split_round`. The fixed reviewer tests the protocol and changes to exact bytes, not independent semantic judgment.

## Decision lines and failure checkpoints

Use decision_bodies in the review packet. These inclusive, one-based ranges exclude the two HTML marker lines. Resolution locators continue to prove recording only. A marker-wrapped decision alone cannot authorize a write. A narrowly identified boundary error may get one fresh assessment on the identical packet. A neighboring or unresolved section supplies no support. Do not crop citations automatically.

Run `cargo test --locked --offline --test integration -- reopened_brd_with_pending partial_estimate_review_whole`. Check the 12–14 vs 13–13 marker control and the estimate handoff SQLite triggers. The latter block intent persistence and twice block final commitment, exercise same-instance and reopened retries, and compare exact saved bytes and the pending sibling. A reviewer completion, a preview, a filesystem change and a durable confirmation are separate observations.

## Narrative resource intake

For an initial unassigned advisory delivery plan the author may propose capacity_observation (start_line, end_line and a development-window-v1 scenario) with an archived capacity_source, the published capacity_question and its BRD. Check every transcription in the preview, especially staff count, absence, range completeness and applicability. Numeric presence and verbatim labels help detect copying mistakes. They do not establish meaning. The reviewer must ground the comparison in both the cited passage and published condition. Reject unverified assumptions. A saved discussion draft never allocates capacity. Run `cargo test --locked --offline --test integration -- narrative_development_capacity conditional_capacity_discussion` for narrative and structured paths, stale evidence, changed condition, open sequencing and operator confirmation.

The resume request after confirmed handoffs reports exact accepted postimages only when they remain current, the publication is still usable, the journal is clear and the signed pair, its plan, mapped cases, accepted targets and their upstream dependencies have no outstanding steps (an empty frontier alone is insufficient). Unrelated stale records remain visible in full pm validate. This status supersedes obsolete instructions in conversation history. It is advisory context only. The risk candidate and confirmation still recheck every pin. The partial_estimate_review_whole test inspects the actual outbound author request after restart.

The same handoff test invalidates a captured answer by editing a separate question and removes an answer asset after resolution in a second case. The Question snapshot keeps the error, and full validation reports the broken resolution. Recompute the declared impact even for a failed resolution. The risk handoff and journal retry may continue only outside that scope, the Question and the answer asset. A missing target ID, ambiguous identity or project scope cannot prove independence. Legacy unscoped Questions retain their existing journal pins.

A partial estimate does not supersede other outstanding estimates. The risk heading and retained historical wording must state this narrow boundary. A plain clause after one balanced inline formula can be selected without editing the formula. Selections inside code, fences, ambiguous spans and unrelated replacement prose remain ineligible. Check with `cargo test --locked --offline --lib partial_estimate_review_captured_plan_units` and the integration handoff above.

For the verified application-generated risk suffix, redundant evidence on the rendered heading or on a correctly classified unknown notice can use the same single contract-repair budget. Reject positive pending claims and any departure from the exact expected-effort receipt. The native partial_estimate_review_whole control checks that the rejected response and correction have the same packet hash, with no premature plan save.

The risk heading is intentionally just a heading. The exact body below it carries the qualified decision. If an acceptance additionally cites the current resolution pointer for that same verified decision, require correction under the same single attempt budget. Neither a pointer alone, a different question nor an adjacent line establishes the expected effort.

A saved advisory delivery_plan with one BRD parent can also receive a partial estimate supplement. On the verified split-update command only, rebuild its basis from the exact published question, hash and matching single decision line for that existing plan. Use the risk supplement review contract, preserving independent evidence and pending controls. The fresh discussion-plan path still requires its original BRD-scoped published condition. The handoff test includes the one-parent advisory shape through confirmation.
After a successful handoff, --independent selects a risk-specific application control only if the current graph, accepted versions and update eligibility all still verify, with no execution-scope conflict. Keep the general first-time estimation instructions out of that control. Never use a past history item as authority. Verify the control in the persisted history as well as the separate current system projection.

## Readability versus applicability

Check the Chat draft_saved.sizing_check receipt before citing a proposed PBI downstream. It reports what the existing native parser can read, without making a previously ignored example schedulable. Use the exact template heading `## Estimates and assumptions` or its supported localized equivalent and the documented table. After a delivery draft cites two pinned proposed unassigned packages and a verified answer, the receipt lists the distinct PBI plus shared plan targets. Compare each original scope against the actual confirmed behavior and AC before deciding whether to ask. This is not a judgment of applicability, a publication, or a change to plan, capacity or owner gates. No automatic questions or repinning. Run `cargo test --locked --offline --lib sizing_check_is` and `cargo test --locked --offline --test integration sizing_gate_preserves`.

On a marker-only conflict, the one allowed retry receives physical line numbering guidance and the previous numeric locators outside decision assets (all or none, up to 128 hints). They are comparison aids only. Never reuse the rejected review or auto-shift a blank citation onto the next line. The same complete packet and all scope, source and nonblank checks apply. Run `cargo test --offline --locked --test integration reopened_brd_with_pending`.

The conditional comparison requires the exact source interval and published condition. Only a single strict subset of the correct interval with the exact condition and otherwise valid supported assessment can request the existing one-shot correction for the interval. No automatic widening. Missing/wrong evidence cannot be substituted. Run `cargo test --offline --locked --test integration narrative_development_capacity`; compare rejected subset, unchanged packet digest, full corrected review, stale previews and stored draft.

A single affected record may appear in both the ID and path lists after both independently resolve to that same active record. Duplicates within a list, extra roots or mismatched split scopes remain invalid. Do not rewrite Question bytes. Exercise `partial_estimate_review_whole_history_and_split_round`. Check supplied enabler origin types before author review using the validator's allowed types; reject a PRD origin, which would otherwise surface only after a pending sizing question prevents correction. Exercise `enabler_origin_type_is_checked_before_review_or_waiting_on_estimates`.

For the capacity source only, blank physical rows are explicitly marked in the reviewer display, and required_range repeats the pinned input coordinates in wire shape. Blank-only citations still fail. A spanning citation retains original internal whitespace. Re-review pending capacity candidates after this packet change.

### Case design while package effort is pending

A split estimate can leave one package and its plan blocked even when the saved acceptance criteria are settled. A case can map to multiple packages, so a single-parent rule cannot establish independence. A pending projection alone is insufficient because it can also indicate stale evidence.

1. Publish only the answered expected effort through the ordinary grilling preview and confirmation. Leave the second question unanswered.
2. For the offered question run `pm-agent --vault VAULT questions estimate-scope QUESTION_PATH`. Inspect the actual question, proposed package, acceptance criteria, requirements and behavior evidence. Cancel for any undecided behavior, scope or acceptance choice. Only for effort alone, repeat with `--expect REVIEW_SHA256` and type the displayed terminal confirmation. This private classification authorizes review of test design across that package's listed criteria. It grants no authority to edit the package, decide effort, run tests or schedule work.
3. Use `chat --session SESSION --independent`. The application advertises current scopes alongside the independent risk update. Read the coverage gaps, pin each mapped package, each requirement and supporting original evidence, and submit normal draft cases. Preserve existing requirements and AC mappings. Every other question still applies. Verify current design via `pm coverage`, source freshness via `pm validate` and the remaining unknowns via `pm plan`.

The scope is bound to the original pending question, exact split publication and package, and current evidence. The shared plan identifies the pair but cannot be used as evidence for this exception. An independent plan revision does not change the behavior proof. Changed pins require new review. The operator determines whether the question affects only effort. Native checks verify identity, linkage and freshness, and the grounding reviewer still evaluates substantive claims.

Run `cargo test --locked --offline --test integration partial_estimate_review_whole_history_and_split_round` on Unix. The fixed-response branch covers pre-confirmation rejection, nonterminal denial, terminal confirmation, stale and missing evidence, separate relevant and unrelated questions, joint case persistence, retained mappings, and unchanged pending effort before a separate later reply. It does not measure autonomous discovery or product execution.

### Updating historical estimate comparisons

A formula and a Markdown link can coexist in a planning line. Splicing a substring in that line risks changing Markdown syntax. For a published partial estimate the author may instead append a newline and `{"comparison_units":[3,6]}` to the application-supplied risk command, using the actual distinct nonempty unit numbers from the exact prior plan. The application prefixes the original prose or list item, leaving its links, formula and text intact. The prefix qualifies prior estimates and derived schedule assumptions only. It cannot retract a requirement, change a deadline, certify evidence or replace unrelated text. The reviewer checks the entire candidate and rejects incorrect selections or unsupported surrounding claims. The operator still previews the exact candidate before applying. Plain clause selectors remain supported separately. Run the Rust tests filtered by `plan_comparison_lines_keep_links_and_formulas` and `partial_estimate_review_whole_history_and_split_round` for parser and end-to-end checks.

Ordinary reviewer packets mark physical blanks on all sources. A blank locator never establishes support. The fixed-response test `blank_locator_does_not_turn_editorial_rejection_into_evidence` checks a rejected wording-only response with an invalid blank citation, bounded same-packet repair for a supported response with a blank row or an empty evidence array, repeated error and invalid bounds. A rejected wording response yields author feedback only. Capacity transcriptions retain exact date and range punctuation in a published plain-text condition, as covered by `narrative_development_capacity_requires_operator_review`.

### Capacity evidence on a revised discussion plan

When a partial publication adds a pending decision to an existing advisory delivery plan, every supported capacity row still needs original evidence. People, Iterations and Planning are useful cross-checks, but cannot alone prove the input assumptions. The native split-round regression parses the planning-only variant against a handoff preview and verifies that it is rejected with the affected unit identified. Adding the original evidence permits review. The typed error uses the existing single correction budget on the same pinned packet. A second failure cannot grant permission. Reviewers still decide whether the original lines substantiate the arithmetic. A historical estimate table remains intact and the risk supplement qualifies it without marking up table cells.

A complete inline citation followed by prose can lead a historical comparison paragraph. Exercise this with `plan_comparison_lines_keep_links_and_formulas` and the split-round handoff test. Preserve the original link, evidence pins and all following text. A bare link, reference definition, image or table row is not an estimate paragraph.
