---
type: "Reference"
title: "Automatic file refresh"
language: "en"
---

# Automatic file refresh

The TUI checks local project files every two seconds while it is open. Edits made in Obsidian or another editor update the document browser and any open Planning, Delivery or Questions view. R in the document browser rebuilds the retrieval catalog from disk. No model connection is needed.

## What updates

Each refresh enumerates the authored Markdown paths. On macOS and Linux it compares size, modification time, device, inode and change time. It reads, parses and hashes new or changed files and removes vanished paths from the next snapshot. This detects atomic replacements with identical size and modification time. Other platforms reread file content on refresh. Baseline Markdown/JSON payloads and local report-language catalogs also participate because they affect acceptance and planning checks. Unchanged inputs do not rebuild the index or recalculate views.

The reader runs in the background with one scan at a time. Slow scans do not queue additional work; the two-second interval is a polling cadence, not a freshness guarantee. Changed inputs are checked again after loading the views. A conflicting read is retried instead of being displayed as a coherent snapshot. Manual refreshes, saves and view changes supersede outstanding reads so an older result cannot overwrite their display.

The browser retains its category, filter, selected path, focus, layout and reading position when that path remains visible. Category bookmarks follow paths instead of old list indexes. A removed selection falls back to the first visible record and resets its reading position. Planning, Delivery and Questions retain the selected record and reading position when possible. Scroll positions are clamped to the updated rendered content.

Properties, link menus and document actions close on a refresh because their choices describe the old snapshot. An open scheduling destination picker closes with a message to reopen it against the current iteration list. Conversation input, transcript reading position, service-reported usage and active operations remain unchanged.

An open [Impact and Compare](Inspection.md) view clears results on a tracked input change or read failure. R explicitly rebuilds its reference graph and comparison; an outstanding older inspection cannot restore cleared results. Snapshot payloads remain outside polling, so R is also required to detect external changes to those immutable inputs.

## Searching a large Vault

The terminal and Agent share an in-memory catalog for the lifetime of the open workspace. Separate CLI invocations start with a cold catalog. Each query checks file metadata across the knowledge scope and searches cached literal text. The catalog holds the parsed notes and normalized search text in memory. Validation, approval, coverage and impact continue to load their authoritative inputs.

```sh
pm-agent --vault /projects/example catalog
pm-agent --vault /projects/example search --context procurement --type requirement 'routing'
pm-agent --vault /projects/example search --scope runs --limit 5
```

`catalog` reports file counts and bytes by type, Run count, files read and private runtime bytes (SQLite database and existing WAL/SHM sidecars). The CLI commands work without a model or an active session. In the terminal, use `/search --context procurement --type requirement routing`. Put options before the literal phrase. Pages apply within the selected category. Use `--offset 10` for the next default page or `/search` to clear the filter. Ordinary browsing and direct Markdown links retain access to the full tree.

The preferred Agent tool `query_documents_v2` accepts the same query, scope, type, context, offset and limit. A page defaults to 10 rows and supports up to 100. It reports `total` and `next_offset` for the current Vault contents. An external edit between pages can change their ordering. Search ranks exact IDs and paths first, followed by exact titles and then other literal matches, with path order breaking ties. Chinese substrings, spaces and underscores are literal. Context matches the exact `context` or a member of `contexts`.

Current scope omits Run notes, retired documents, deprecated knowledge and topic summaries without a recorded reviewer and timestamp. For a `topic_summary`, the retrieval convention uses a nonempty `reviewed_by` and an RFC 3339 `reviewed_at`. These fields describe a recorded review. Scope `history` includes all indexed notes. Scope `runs` selects Run records. An exact ID or path can locate a historical note directly. Equal content at different paths retains its separate locators.

Each returned search row carries the SHA-256 of the file's current bytes. Use `read_document` with its path and `expected_sha256` to read that version. For a captured baseline, supply the snapshot path and exact file hash from its manifest. A mismatch stops the read. The legacy `list_documents` and `search_documents` keep their array formats, path ordering and original scope. Use `list_source_files` for original source material and synchronized repository snapshots.

## Reviewing duplicate and superseded knowledge

Run `consolidate list` to find notes worth reviewing. Chat exposes the same read-only discovery through `list_consolidation_candidates`. The catalog groups byte-identical authored project notes by SHA-256. Within the same declared context and document type it also suggests notes sharing a normalized title, substantial prose line, or wording around different numeric values. These deterministic comparisons can miss paraphrases. The list supports `--context`, `--offset` and `--limit`.

For a replacement, set `supersedes` on the successor or `superseded_by` on the older note. Each accepts a path, ID or Wiki reference, or a list. A current successor can replace several older versions. Conflicting, chained or unresolved relationships require clarification. A retired or deprecated note without a resolved successor is available for review only. File age alone never supplies a successor.

Use the candidate ID and an exact member path from the list. The following example uses shell variables holding those values and the reviewer's name.

```sh
pm-agent --vault "$vault" consolidate list --context procurement
pm-agent --vault "$vault" consolidate preview "$candidate" --canonical "$source" --reviewer "$reviewer"
pm-agent --vault "$vault" consolidate apply "$candidate" --canonical "$source" --reviewer "$reviewer" --expect "$review_sha256"
```

Preview shows the proposed draft, source versions and hashes, scoped Markdown, Wiki and metadata references, baseline manifest entries, and the effect on current search. The optional `--summary` supplies the wording for both preview and apply. Overlap previews show shared claims and excerpts of differences, including differing metadata. Review the source paths for full context. Applying the preview takes the Vault writer lock and rechecks the review hash and input bytes. Retrying a successful review returns the published path.

Apply creates one draft `topic_summary` under `02_Domain/Reviewed-Summaries/`. Its content-addressed filename binds the review record to its bytes. It records the chosen canonical source, all pinned inputs, reviewer and review time. For identical or explicitly superseded notes, general current search shows one reviewed result. A type-specific query can still return original records, and exact paths, IDs, history searches and baseline snapshots retain access to their versions. For overlap alone, current search shows both the summary and its sources. When reviewing a new grouping, preview lists any prior summaries being replaced and the source paths returning to individual retrieval.

An edited, missing or renamed input, an edited summary, or a conflicting successor invalidates the grouping. Current search falls back to individually eligible notes when they have no other valid review. An exact or historical query and a direct Agent read expose the computed `review_state`. The terminal shows it on the selected summary. The Markdown retains the original review event. Publication uses the standard 2 MiB limit for a Vault note. Review changes through a new preview.

## Drafts and failures

An open form retains its draft and active input field. A detected input change invalidates any existing preview and requires another review before saving. The existing save checks still reject a changed source document or changed review inputs, including changes made between polls. If the record being edited changed externally, discard and reopen it to reconcile; there is no automatic merge or overwrite.

A malformed or unreadable input produces a visible Files unavailable message. The browser clears the affected display. A catalog query that encounters a read or parse error returns the error. The next refresh retries from disk. Polling continues, and valid files restore the view without restarting. Drafts remain in memory throughout. Structural problems in readable planning/delivery records remain visible in their own views.

## Boundaries

This feature uses content polling, not operating-system filesystem notifications. It reads knowledge documents under the same scope and size limits as browsing, plus baseline payloads and local catalogs. It includes exact user-answer assets explicitly cited by scoped questions, to invalidate changed responses. Other raw assets remain excluded. It excludes runtime data, Git metadata, extracted originals and repository/OpenWiki snapshot payloads. Symlinks are not followed; linked auxiliary inputs and oversized baseline/catalog files are rejected. External registered repositories are not scanned or synchronized automatically; use the existing source operations and validation for provenance checks.

Only the local document index and in-memory views change. No project report, edit audit, approval, test result, release event or measured benefit is generated. Historical reports retain their recorded timestamps until explicitly regenerated. These optimistic reads are not filesystem transactions, source-integrity certification or semantic verification. Backup/restore and automatic conflict reconciliation remain separate milestones.

See [interaction controls](Interaction.md), [structured editing](Editing.md), [planning](Planning-View.md) and [delivery workflows](Delivery-Workflows.md).
