---
type: "Reference"
title: "Material and evidence inspection"
language: "en"
generated: {"by": "agent:codex", "at": "2026-12-05T09:23:38+08:00"}
---

# Material and evidence inspection

Use Materials to inspect imported attachments, extractions, evidence and review history locally. Inspect repository captures in [Source comparison](Inspection.md#source-comparison).

## Open and navigate

In Browse, press F10 or select Materials from the document's right-click menu. Select a source, then Enter or R performs an explicit check in a background worker. Empty workspaces show no materials; ingest a supplied file first.

| Control | Action |
|---|---|
| Up/Down or mouse click | Select a material |
| Enter / R | Inspect the Vault asset, extraction and linked claims |
| 1 / 2 / 3 / 4, Alt+1…4, or buttons | Overview / Text / Evidence / Reviews |
| [ / ], or Previous / Next buttons | Select another displayed claim or review |
| O / Asset | Recheck and open the Vault asset in its desktop application |
| N / Note | Open the source, selected evidence claim or selected review note |
| V / Review | Create a version-bound review of the selected source or claim |
| E / Edit | Edit a draft in Reviews; recorded reviews remain historical |
| Tab / Esc | Switch focus / return to the list, then close |
| Wheel, PgUp/PgDn, Home/End, scrollbar drag | Scroll the pointed pane or details |
| Right-click a material | Select it and request inspection |
| F4 / F6 | Maximize details / toggle file-type icons |

Chat drafts are retained. Starting this view is disabled while an Agent operation is active. The desktop application renders images, PDFs and Office files; terminal previews render extracted Markdown and claim text.

## CLI and Agent tool

```text
pm-agent --vault PATH pm materials
pm-agent --vault PATH pm materials SRC-ID
```

Omit the ID for catalog metadata. Supply an ID for the check time, observed hashes, text, claim locators and current and historical reviews. The Agent calls `pm` with `command: materials`. The command inspects existing data locally and returns its result directly. Use the TUI to open Vault assets and the [review editor](Material-Reviews.md#review-through-the-tui) to record reviews.

Inspection may complete while reporting missing files or mismatched hashes. Inspect `asset_matches`, `problems` and each claim's problems; exit code zero does not establish fidelity. Unknown or ambiguous IDs and invalid record structure fail the command.

## Evidence boundaries

Vault assets must be regular, unlinked files under `01_Sources/Assets`, within the existing 50 MB bound. Observed hashes are compared with source records. A failed check withholds the extraction preview. Opening an asset repeats note and byte checks and permits document/image/text extensions only; changes, escaping paths, links and mismatched bytes block opening.

Materials displays the Vault asset, its SHA-256 and the basenames selected in Chat. Assets first registered as normalized PNGs carry that label. Several filenames may refer to the same PNG.

Derived text follows the ingestion path `01_Sources/Extracted/SRC-ID.md`. Its observed hash does not prove fidelity to the original. Original language and embedded instructions remain source data. Missing, invalid UTF-8 or oversized text is unavailable. Text and claim bodies use UTF-8-safe previews of at most 16,000 bytes, labeled when truncated.

Claims are associated through their source ID or source link so conflicts remain visible. Both references must agree; pinned hashes must match and locators must be supplied. Recorded assertion types and review states remain explicit. Up to 100 linked claims are displayed with the total count; further claims remain in their original notes for direct inspection. No locator or claim meaning is inferred.

The display retains legacy `verified` flags and reports the current assessment from [versioned review records](Material-Reviews.md#record-and-verification-contract). Interpret byte matches as integrity checks. Follow the [intake Playbook](../90_Agent/Playbooks/01-Intake.md) to review originals and handle unreadable content.

## Freshness and remaining work

Knowledge-document polling updates the catalog and clears completed or pending checks when project inputs change. Selection changes and superseded workers cannot attach old results to another material. Raw attachments and extracted files are not watched continuously: results identify check time, R rechecks, and O checks again before opening.

These are optimistic filesystem observations, not a transaction. Files can change after reading or after a desktop opener starts. The review editor records supplied facts; automatic vision/OCR, authenticated review attestation and semantic extraction evaluation remain future work.

See [source discovery](../tools/README.md#agent-source-discovery) for locating registered files and [terminal usage](README.md#use-the-terminal-workbench) for the workbench.
