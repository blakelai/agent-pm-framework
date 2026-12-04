---
type: "Reference"
language: "en"
title: "Local tools"
---

# Local tools

All 19 operations run in the Rust application through `pm-agent --vault /path/to/vault pm COMMAND ...` or the Agent's `pm` tool. Install or build the binary using [application setup](../agent/README.md). No Python runtime or model is needed for deterministic operations.

The examples assume `pm-agent` is on PATH. Otherwise substitute `agent/target/debug/pm-agent` from the framework root. `--vault` precedes `pm`; relative source paths are resolved against that Vault.

## Agent source discovery

For supplied materials or an unresolved source question, read the relevant source content before deriving claims or producing drafts. System analysis starts with the document-first interface below.

1. Call `list_source_files` with `{}` to discover registered source and repository IDs. Select a returned ID with `{"source_id":"RETURNED-ID"}` to list actual file paths and hashes. Follow `next_offset`; repository pages can pin the returned `snapshot_id` and filter by a repository-relative `prefix`.
2. Read relevant returned `path` values with `read_document`. A source note, catalog entry or filename is an index, not the interview, Wiki or code itself. For materials choose the original text or extracted content; for a system question use the applicable Evidence or delegate the remaining implementation gap. When text is unavailable or too large, request an appropriate excerpt or material review and keep dependent conclusions pending.
3. Cite the inspected path and returned SHA-256 in draft writes. When creating an evidence record, use the returned `source_id` for materials; for repository evidence use `repo_id` and `source_path`. Inspection does not establish business approval or deployed behavior.

`list_documents` and `search_documents` cover authored knowledge and omit raw assets and snapshots. `pm inspect` compares existing records/evidence; it does not enumerate repository files. `list_source_files` reads only registered local assets and captured snapshots, verifies source integrity, and never synchronizes or opens a live repository. A missing snapshot requires an explicit `pm sync` of the registered repository.

The Agent `pm` tool separates `command` from `args`: for example, `{"command":"materials","args":[]}` lists materials, and `{"command":"materials","args":["SRC-ID"]}` inspects one. Do not repeat the command name in `args`. Use `{"command":"evidence","args":["--help"]}` for the exact argument contract before an unfamiliar operation; examples are not actual source IDs or paths.

## Read-only context query

Use the native `query_context` tool or `pm-agent --vault . context` for a requirement ID, topic, code identifier or Vault-relative path. Both entry points return the same JSON. The CLI runs locally without a provider, session, writer lock or research assignment. The following commands illustrate the interface with synthetic IDs.

```sh
pm-agent --vault . context REQ-PILOT-INTAKE --context procurement
pm-agent --vault . context "second approval"
pm-agent --vault . context approval_route --repo PILOT-PROCUREMENT --include-code
```

An exact active record ID or authored path follows its recorded links directly. A literal topic search covers authored notes, registered text materials, searchable extractions and captured Markdown. Add `--include-code` to search the actual text and paths of other captured files, including implementations and tests. `--context` filters authored starting notes. `--repo` limits captured file search to one registered repository. Use short literal phrases in the source language.

Read `match_basis` for the reason a candidate matched. Follow `relations` for recorded links between specific paths. A requirement can lead to its PRD, context glossary and Evidence, then to the cited passage in a source. PBI execution references with a baseline ID resolve against its captured members. A verified manifest identifies the historical bytes; approval is checked separately. Missing targets, integrity failures and imprecise locators appear in `gaps`. PDF and Office passages identify the extraction, its hash, original asset and review status.

A page selects six direct matches and expands up to twenty rows. Each passage has a source hash and one-based line coordinates. `line_basis: body` counts lines in the parsed Markdown body. Other excerpts count file lines. A repeated excerpt uses `text_ref` to point to the first `passage_id` in that response. A 16,000-character text budget preserves locators for omitted passages. Use `next_offset` for the next page of matches and `omitted_paths` to look up additional linked documents.

To expand a passage, supply its path, exact hash and starting coordinates. Use `excerpt.next` for the following window. For a repository Evidence source use its captured `source.path` and `source_sha256`. A hash mismatch requires a fresh lookup. Example native arguments:

```json
{"query":"01_Sources/Assets/interview.txt","expect_sha256":"<returned SHA-256>","start_line":2,"start_column":1}
```

The CLI equivalents are `--expect-sha256`, `--start-line` and `--start-column`. Reopening reads the selected version within Vault scope.

## Document-first system research

For a system question begin with the document-only `system_context` tool or the default [read-only context query](#read-only-context-query). Assess the returned passages and source versions before planning additional research.

If documents answer the question, cite their paths and hashes. If an implementation detail is missing, define one objective and its remaining gap. Choose captured paths using `list_source_files` or the CLI below. Split independent questions into separate assignments so a change to one finding need only reopen that question. The following JSON is a synthetic plan. Substitute the actual repository, snapshot and file paths. Write the objective, gap, steps, conclusion and limitations in the project language.

```json
{
  "id": "EVD-DURATION-LIMIT",
  "query": "duration policy",
  "objective": "Identify the maximum duration in the captured implementation.",
  "gap": "The guide omits the numeric limit.",
  "steps": ["Inspect the duration constant and quote its definition."],
  "repo_id": "ACCESS",
  "snapshot_id": "SNAP-ACCESS-<fingerprint>",
  "files": ["src/duration.rs"]
}
```

In PM Agent, use `system_context` or a document-only `query_context` in the same session. Each repository's `searched_document_snapshot` identifies the capture whose Markdown files the query examined, including searches with zero matches. An exact record lookup normally skips captured files. Supply `repo` to search that repository's documents as well. To delegate against a new snapshot after a sync, repeat the document query for that repository.

Call `delegate_research` with the same query, repository and searched snapshot. The isolated worker gets the assignment, project language and selected captured text. It returns one conclusion with exact line quotations or reports a gap. Its request counts toward the parent session limits. The runtime checks the quoted lines and publishes supported quotations with the worker's interpretation as draft Evidence. The parent receives the saved ID, path and hash. An open gap is returned to the parent for further research or clarification.

For a coding agent, assign the same plan to the host's subagent. The child uses the local CLI from the shared Vault. Only the host performs delegation; these CLI operations run without a model provider.

```sh
pm-agent --vault . research files --repo ACCESS --prefix src/
pm-agent --vault . research packet plan.json
pm-agent --vault . research record plan.json finding.json
```

A synthetic `finding.json` for project language `en` is shown below. Copy the `packet_sha256` from the worker packet. Each quotation must match complete lines of its designated file. A worker unable to support its answer reports the gap to its parent. For a saved finding, return the CLI receipt to the parent before continuing analysis.

```json
{
  "packet_sha256": "<hash from research packet>",
  "document_language": "en",
  "conclusion": "The captured constant sets the maximum to seven.",
  "citations": [{"file": "src/duration.rs", "start": 2, "end": 2, "quote": "pub const MAX_DAYS: usize = 7;"}],
  "limitations": "The deployed version is unknown."
}
```

Each assignment addresses one repository snapshot and up to eight files with 192 KiB of worker input text. For large files add `"line_ranges": {"src/duration.rs": {"start": 100, "end": 180}}` to the plan. Cite absolute file line numbers; each pin covers the whole file. Research records live under `01_Sources/Evidence/<id>.md`. The first citation supplies the standard Evidence locator, and all consulted files retain version pins. An identical record can be submitted again; a changed conclusion needs a new ID. A later `context` lookup reports whether the files still match the latest capture and names changed or missing dependencies. New files outside the original scope and unsynchronized deployments require a separate assessment. Exact quotations establish provenance; the parent assesses whether they support the conclusion.

## Native PM commands

```sh
pm-agent --vault . pm settings
pm-agent --vault . pm settings --document-language en
pm-agent --vault . pm ingest /path/to/interview.pdf
pm-agent --vault . pm repo-add --id billing --path /path/to/billing --wiki openwiki --code-root src --code-root tests
pm-agent --vault . pm sync --repo billing
pm-agent --vault . pm evidence --id EVD-101 --source SRC-ID --locator page-3 --claim "A claim in the configured project language"
pm-agent --vault . pm evidence --id EVD-102 --repo billing --path src/posting.py --start 1 --end 10 --claim "Static implementation observation"
pm-agent --vault . pm prepare prd --focus BRD-001
pm-agent --vault . pm validate
pm-agent --vault . pm validate --strict
pm-agent --vault . pm coverage
pm-agent --vault . pm plan
pm-agent --vault . pm status
pm-agent --vault . pm delivery
pm-agent --vault . pm impact REQ-001
pm-agent --vault . pm questions
pm-agent --vault . pm materials
pm-agent --vault . pm materials SRC-001
pm-agent --vault . pm inspect REQ-001
pm-agent --vault . pm inspect REQ-001 --baseline BASE-001
pm-agent --vault . pm inspect EVD-102 --source
pm-agent --vault . pm fingerprint REQ-001
pm-agent --vault . pm baseline --id BASE-001 --include BRD-001 --include PRD-001 --include REQ-001 --include LANG-CONTEXT
pm-agent --vault . pm okf-export --output /path/outside-vault/new-bundle
pm-agent --vault . pm okf-check /path/to/bundle
```

Commands containing paths and IDs are interface examples; replace them with actual project inputs. The baseline command is not a complete scope. Include every applicable PRD, REQ and glossary. It prints a candidate manifest and hash, never approval. `fingerprint REQ-ID --baseline BASE-ID` reads the approved historical requirement; it requires an actual matching decision.

| Command | Result and boundary |
|---|---|
| ingest | Exact source asset plus localized draft note and extraction status; repeated import preserves edits and verifies attachment hash |
| repo-add / sync | Explicit read scope and immutable snapshot; SHA256/revision/dirty state pinned, Claims validation not performed |
| evidence | Draft material locator or line excerpt from verified snapshot bytes; never business approval |
| settings | Read/change only the project language default; no bulk translation |
| prepare | English prepared work packet; semantic work remains to be executed |
| validate | Project structure, evidence, baseline, language metadata and local OKF authoring profile |
| coverage | English operational trace report; latest matching runs, excluding simulations |
| plan | Project-language forecast from remaining effort and capacity; no optimization or delivery probability |
| status / impact | English management-state or downstream-review report; no automatic decision or external sending |
| questions | Read-only question scopes, dependency blockers and response checks; see [clarification contract](../agent/Clarification.md) |
| materials | Read-only catalog or original/extraction/evidence inspection, review history and current version/scope assessment; see [Materials](../agent/Materials.md) and [review records](../agent/Material-Reviews.md) |
| inspect | Read-only reference chains and explicit baseline/source snapshot comparisons; no report or semantic verdict; see [inspection contract](../agent/Inspection.md) |
| delivery | Read-only structured Change/UAT/Release/Benefit overview with current problems and next-gate inputs; no generated report, state transition or approval; see [delivery contract](../agent/Delivery-Workflows.md) |
| baseline | Exact candidate snapshots; no identity or approval enforcement |
| okf-export | New OKF v0.3 knowledge bundle outside the Vault, with existing root-index metadata and remapped attachment references |
| okf-check | OKF v0.3 structure and optional-field warnings. Skips dot-paths and warns about ordinary Markdown without a concept type |

Return code 0 means the command completed (or normal validate has no errors); 1 means validation errors, or warnings under strict mode; 2 means invalid inputs or a processing failure. A report's completion does not imply business readiness. Failed forecasts replace old output with a blocked report when a renderer is available; a missing language renderer leaves old output untouched and returns an error.

Source inputs are limited to 50 MB. UTF-8 text is extracted directly; native PDF extraction preserves page locators and Office XML extraction preserves slide/document locators. Office expanded packages are limited to 200 MB and 20,000 entries, PDF pages to 10,000 with 20 MB decompressed page content, and extracted text to 50 MB. These limits do not certify arbitrary input as safe or semantically complete. Extraction failures retain the source with an explicit status.

Repository snapshots allow up to 2,000 eligible UTF-8 files, 1 MB per file and 200 MB total. Narrow scope when these limits are exceeded. Built-in secret/build-directory exclusions and simple `.openwikiignore` exclusion globs apply; complex rules require an explicitly scoped export. Linked paths are rejected or skipped without reading their targets. Source assets and snapshot files are hash-checked before evidence is created. Published bundles exclude private state and build directories; path collisions fail instead of overwriting attachments.

Sources preserve original bytes and locators. Image/scanned-PDF/chart meaning requires visual review. Multi-context terminology receives passage-level review hints, not global replacement. Missing catalogs never silently publish English project output. Settings/metadata checks cannot certify actual prose language.

See [Language Policy](../90_Agent/Language-Policy.md), [OKF profile](../90_Agent/OKF-Profile.md), [Schema](../00_Governance/Schema.md) and [OpenWiki integration](../03_Systems/OpenWiki-Integration.md).
