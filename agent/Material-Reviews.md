---
type: "Reference"
title: "Material review records"
language: "en"
---

# Material review records

Record an actual review of an imported source or one material evidence claim. Each record pins the original bytes and the exact source/claim note inspected. A review records supplied observations; the application does not authenticate the reviewer, perform OCR, understand an image or approve a business requirement.

## Review through the TUI

1. In Browse press F10. Select a material and Enter/R to check its original. Inspect the original in its desktop application and the relevant extracted text and claims.
2. In Overview/Text, V starts a review of the source. In Evidence, V starts a review of the selected claim. The original must still match its archived hash. A changed target requires a fresh inspection.
3. Use Up/Down to select a field and Enter to edit it. Enter or Tab accepts the field. Left/Right cycle choices while editing. The four groups ask where and how you inspected the material, what you found, and who reviewed it and when. A claim's locator is fixed. Partial coverage or a follow-up/unavailable outcome opens the follow-up field.
4. New forms generate a stable review ID and a title naming the target. Findings supply the default Markdown body as literal text. **A** exposes title, owner and manual Markdown editing. Opening an existing draft preserves its body. **C** exposes explicit predecessor links when making a correction. V alone starts a new review without superseding any record.
5. **Ctrl+S** previews a draft. **Ctrl+R** previews a recorded review. Press **Enter** or click **Confirm draft** or **Confirm record** at the top of the preview to save the displayed choice and write its edit audit. Check all observations, identity, actual time and pins in the preview. Esc returns to the form. Ctrl+D offers discard. No review facts are inferred from the OS account or save time.
6. R reloads the material. Select 4 Reviews to read its history, use [ and ] to move between records, N to open a note, or E to edit a draft. Recorded outcomes remain historical.

| Property | Meaning |
|---|---|
| coverage | full covers the entire selected source or claim; partial covers only the named scope |
| locator / review_scope | Exact location and actual scope inspected; claim locator must match the pinned evidence note |
| reviewed_by / reviewed_at | Supplied actor and actual RFC3339 time with timezone; future times are rejected |
| review_method | Actual comparison or visual inspection method |
| review_basis | original, or original_and_extraction; the latter also pins the captured extraction bytes |
| outcome | verified, follow_up or unavailable |
| findings | Actual observations supporting the result |
| follow_up | Required for partial, follow_up or unavailable results; state missing material or remaining work |
| previous_records | Explicit links to recorded reviews of the same target and source; correction time must be later |

An unavailable outcome records content that could not be understood despite intact archived bytes. Missing or damaged originals cannot establish a review in this editor: restore the archived bytes or import the supplied replacement and keep the dependent work pending. A new or changed extraction requires a new review form to capture its hash.

## Prepare in a shell and record as an operator

A coding agent can prepare a JSON file and run `pm review preview` against a read-only Vault. At inspection time, capture the JSON returned by `pm-agent --vault "$project" pm materials "$source_id" > inspected.json` outside the Vault. Inspect the target note and the original asset at the paths in that report. If reading files separately, verify their raw SHA-256 against the saved report before deriving observations. For extracted text, the report includes a bounded preview and the full file hash; inspect the full file when the selected scope extends beyond the preview. Keep this inspection snapshot with your observations.

For example, save these proposed observations as `observations.json` **outside the Vault**. Replace the sample target ID and observations with the actual material. For a claim, select its evidence ID and copy its exact locator.

```json
{
  "target_id": "SRC-CLASSROOM",
  "id": "REVIEW-CLASSROOM-P1",
  "title": "Classroom booking observations",
  "body": "# Classroom booking observations\n\nPage 1 contains the booking table.",
  "coverage": "partial",
  "locator": "page 1",
  "review_scope": "Booking table on page 1 of 2",
  "review_method": "Compared the table with the archived PDF",
  "review_basis": "original",
  "suggested_outcome": "follow_up",
  "findings": "The room numbers matched the table.",
  "follow_up": "Inspect page 2 before recording full coverage."
}
```

```sh
jq --slurpfile inspection inspected.json '
  $inspection[0] as $i | .target_id as $id |
  if $i.asset_matches != true then error("Original unavailable or changed") else . end |
  .observed_original_sha256 = $i.asset_sha256 |
  .observed_target_sha256 = (if $id == $i.source.id then $i.source.note_sha256
    else (first($i.claims[] | select(.id == $id) | .note_sha256) // error("Claim absent")) end) |
  if .review_basis == "original_and_extraction" then
    .observed_extraction_sha256 = ($i.extracted.sha256 // error("Extraction absent"))
  else . end' observations.json > classroom-review.json

pm-agent --vault "$project" pm review preview --proposal classroom-review.json
pm-agent --vault "$project" pm review preview --json --proposal - < classroom-review.json
pm-agent --vault "$project" pm review record --proposal classroom-review.json --expect "$proposal_sha256"
```

Use the digest printed by preview for `proposal_sha256`. Preview writes no review or audit. The digest covers the exact proposal bytes, generated draft, original and note pins, and the project document snapshot used by the shared editor. If an observed pin differs, inspect the changed material and reassess the findings before preparing a new proposal. Refreshing hashes alone would lose the connection to what was inspected. To link a correction, supply `previous_records` as a JSON array of wiki links. Select `original_and_extraction` when the review used the extracted text. Keep unrelated private content out of the proposal and its output.

Run the last command yourself in a controlling terminal after inspecting the selected material. Enter your identity, actual review time with timezone, and actual outcome. Check the final destination, pins, scope, coverage, method and findings, then type `RECORD` to confirm them together. Any other final answer cancels. If a proposed observation or its coverage needs correcting, cancel, edit the proposal and preview again. A partial result requires follow-up and leaves the target pending. Source and claim reviews are independent.

The terminal and digest cannot authenticate a person or stop another process with equivalent OS or PTY access. For strict separation give the agent read-only Vault access and no tool to drive the operator's terminal. These commands are separate from model grounding and the model-callable PM command registry.

## Record and verification contract

Records live in 01_Sources/Reviews with type material_review and workflow_schema material-review-v1. They follow the [OKF profile](../90_Agent/OKF-Profile.md) and project language setting. The [template](../80_Templates/Material-Review.md) describes the fields; V fills only the version bindings from actual inputs. Original files, extracted text, source notes and evidence notes are never modified by the review save.

Native validation, Materials and Agent pm materials use the same assessment. A single current recorded review with full coverage and outcome verified establishes formal source verification. A source review does not verify all of its claims: each claim has its own review, and a verified material claim still requires original source review. Partial or negative results, stale bytes, malformed records, unknown schemas and conflicting histories do not clear the check. The result concerns fidelity only, not requirement approval, readiness or acceptance.

Successor links determine the current recorded review. Dates alone never select a winner. Unlinked recorded reviews conflict; a new explicitly linked correction can address them while preserving history. Drafts do not supersede actual outcomes. Old review records remain visible and may report stale inputs; they are not rewritten or silently migrated. Structural errors require correction of the underlying damaged record; a new record does not conceal corrupted history.

Without new recorded review history, legacy source review_status and evidence workflow_status remain supported and are labeled legacy_verified when applicable. New recorded history takes precedence, including negative or invalid results. Legacy flags are preserved unchanged. Consumers should inspect the current review assessment instead of inferring it from those older fields.

### Inbox placement

Run `pm-agent --vault . pm intake` after placing originals in `01_Sources/Inbox/`. A current `inbox_accepted` assessment clears the routine source-intake reminder. The receipt identifies the path, original digest, source note and extraction version. Its import timestamp describes processing. No review actor, review time, coverage or independent claim assessment is recorded. Visual and layout-dependent claims still need inspection of the original. Formal review history takes precedence. A changed Inbox file registers a separate version. A full verified review of the earlier version permits routine intake of the new version. Outstanding formal findings on an earlier version keep the replacement pending. Moving or deleting the Inbox copy preserves the archived assessment. Outside the Inbox, `pm ingest PATH` retains its manual review process.

## Partial source review

Synthetic example. A reviewer compares slide 7 of a 20-slide deck with the original. On the source review, set coverage to partial, locate slide 7, describe what matched and list slides 1–6 and 8–20 in follow_up. The source still needs full review. For a claim drawn from slide 7, create an Evidence note with that locator. If the reviewer also checks the entire claim, record a separate review of that claim. Even a full verified claim review leaves the outstanding source review visible. See the [record and verification contract](#record-and-verification-contract) for how the current reviews are assessed.

## Boundaries and recovery

The editor rechecks targets, originals and any used extraction at preview and save. Knowledge changes clear open previews while keeping form input. Raw assets are not continuously watched; explicit inspection and save checks detect changes. These are optimistic filesystem checks, not transactions or cryptographic attestations. Editing Markdown outside the application can change history; validate flags structural and version problems but cannot prove who performed an event.

The Agent may read the records through the existing document tools or pm materials. Its draft tool cannot save material review outcomes, and no new model-write permission is introduced. Repository/OpenWiki evidence keeps its separate snapshot-based inspection contract. Review lists display up to 100 records per material. Each review preview is bounded at 16,000 UTF-8 bytes plus its truncation notice; original notes retain all fields and text. Other records remain accessible through Browse and their original notes.

Automatic vision/OCR, authenticated review signatures and semantic evaluation with real project materials remain future work.
