---
type: "Reference"
language: "en"
title: "Local tools"
generated: {"by": "agent:codex", "at": "2026-12-09T20:32:32+08:00"}
---

# Local tools

Use [pm-agent-tools](../.agents/skills/pm-agent-tools/SKILL.md) to select an operation. Deterministic commands run locally in Rust via the Agent's `pm` tool or `pm-agent --vault /path/to/vault pm COMMAND ...`. See [Vault initialization and upgrade](#vault-initialization-and-upgrade). Resolve relative source paths against the selected Vault.

## Vault initialization and upgrade

Run `pm-agent --vault PATH vault init` to create a Vault in a missing or empty directory. Before committing a Git-backed Vault, check that `.pm-agent/`, `.env`, and credential-bearing environment files are ignored.

Run `pm-agent --vault PATH vault upgrade` for a read-only preview. In a terminal, `vault upgrade --apply` shows a diff for each proposed change. Choose `y` to accept the displayed candidate, `n` or Return to keep local content, `e` to edit a temporary copy, or `q` to cancel. For overlapping edits, the editor shows local (ours), base (original), and upstream (theirs). Resolve the marked sections, review the new diff, and confirm the final plan with `yes`.

To continue interactive editing, choose `e` again after saving a partial resolution. The same run retains your edits in memory until you finish, keep the local file, or quit. For an exact-plan upgrade, use `vault upgrade --apply --expect PLAN_SHA256` with the SHA-256 from the preview. This mode never prompts. Repeat `--keep PATH` in both commands for conflicts whose local state you want to preserve. If the plan changes, review a fresh preview. After an interrupted upgrade, run `vault recover` with the executable that began it.

In ordinary Chat, discover documents, history and permitted repository sources with search. Use read with a returned locator and exact lines. The named legacy lookup and delegation tools below apply only in hosts that expose them. Use the direct CLI for standalone requests.

## Agent source discovery

For registered materials, inspect the actual content before deriving claims. For current-system questions, start with [document-first research](#document-first-system-research).

1. Call `list_source_files` with `{}` to discover registered source and repository IDs. Select a returned ID with `{"source_id":"RETURNED-ID"}` to list actual file paths and hashes. Follow `next_offset`; repository pages can pin the returned `snapshot_id` and filter by a repository-relative `prefix`.
2. Read the returned path with `read_document` and `expected_sha256`. Select the original text or extraction. Request an excerpt or material review when the text is unavailable or too large.
3. Cite the inspected path and SHA-256 in drafts. Use the returned `source_id` for material evidence, or `repo_id` and `source_path` for repository evidence.

Use `query_documents_v2` for authored knowledge and `pm inspect` for record chains. Use `list_source_files` for registered assets and verified captures. Create a missing capture with an explicit `pm sync` of the registered repository.

## Read-only context query

Use the native `query_context` tool or `pm-agent --vault . context` for a requirement ID, topic, code identifier or Vault-relative path. Both entry points return the same JSON. The CLI runs locally without a provider, session, writer lock or research assignment. The following commands illustrate the interface with synthetic IDs.

```sh
pm-agent --vault . context REQ-PILOT-INTAKE --context procurement
pm-agent --vault . context "second approval"
pm-agent --vault . context approval_route --repo PILOT-PROCUREMENT --include-code
```

An exact active record ID or authored path follows its recorded links directly. A literal topic search covers authored notes, registered text materials, searchable extractions and captured Markdown. Add `--include-code` to search other captured files, including implementations and tests. Use short literal phrases in the source language.

`--context` filters authored starting notes. Link expansion can reach other contexts. `--repo` filters the captured-file search. Authored notes, registered materials and related evidence can still appear. When the request permits only one source or repository, use [source discovery](#agent-source-discovery) with its registered ID and read only the returned paths at their hashes. Repository discovery verifies the entire selected capture even when a prefix limits the returned paths. For a task restricted to individual files, read the authorized paths directly at their known hashes.

Read `match_basis` for the reason a candidate matched. Follow `relations` for recorded links between specific paths. A requirement can lead to its PRD, context glossary and Evidence, then to the cited passage in a source. PBI execution references with a baseline ID resolve against its captured members. A verified manifest identifies the historical bytes; approval is checked separately. Missing targets, integrity failures and imprecise locators appear in `gaps`. PDF and Office passages identify the extraction, its hash, original asset and review status.

A page selects six direct matches and expands up to twenty rows. Each passage has a source hash and one-based line coordinates. `line_basis: body` counts lines in the parsed Markdown body. Other excerpts count file lines. A repeated excerpt uses `text_ref` to point to the first `passage_id` in that response. A 16,000-character text budget preserves locators for omitted passages. Use `next_offset` for the next page of matches and `omitted_paths` to look up additional linked documents.

To expand a passage, supply its path, exact hash and starting coordinates. Use `excerpt.next` for the following window. For a repository Evidence source use its captured `source.path` and `source_sha256`. A hash mismatch requires a fresh lookup. Example native arguments:

```json
{"query":"01_Sources/Assets/interview.txt","expect_sha256":"<returned SHA-256>","start_line":2,"start_column":1}
```

The CLI equivalents are `--expect-sha256`, `--start-line` and `--start-column`. Reopening reads the selected version within Vault scope.

## Document-first system research

### Analyze restricted sources directly

Use this route when the task allows only a particular source, repository or set of files. Keep the analysis in the parent session with pinned reads.

1. For a permitted repository, use `list_source_files` with its registered ID and selected snapshot, or `pm-agent research files --repo <id> --snapshot <snapshot>` from a coding host. When the scope is limited to specific files, use their authorized paths and hashes directly because listing a repository verifies the entire capture.
2. Read the permitted Wiki or supporting document first. Read the permitted implementation or tests from the same capture for remaining gaps. Use `read_document` with `expected_sha256` or an equivalent exact read in the host. Keep documented claims, static observations and actual test results distinct.
3. Cite the snapshot, path, SHA-256 and line range for each finding. Report missing or contradictory inputs and request any needed material. The direct route requires neither a Vault-wide context search nor a research worker.

### Delegate after a Vault-wide document lookup

Begin with `system_context` or the default [read-only context query](#read-only-context-query). Assess passages and source versions before planning further research.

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

Native delegation requires a permitted `system_context` or document-only `query_context` in the same session. Each repository's `searched_document_snapshot` identifies the capture whose Markdown files the query examined, including searches with zero matches. An exact record lookup normally skips captured files. Supply `repo` to search that repository's documents as well. After a sync, repeat the document query for the new capture. File listings and pinned reads support direct analysis and do not satisfy this delegation gate.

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

## Retain a forecast and record the choice

Synthetic example. A role has two days available. A revised estimate raises demand from one day to three. Before changing inputs, save the current plan JSON or Plan-Report under a distinct name outside the active catalog and retain the exact Planning, People, Iterations, PBI and language inputs in project version history. Record the as_of and input revision with the saved result. After updating the estimate, save the new result separately and report the one-day shortfall.

Native Chat can run `pm plan`. The operator handles scheduling comparisons:

- **One proposed move.** In F5 Planning, select the PBI, press M, choose its new Sprint or Unscheduled, and inspect the preview. Return the before/after demand, capacity, balance and warnings to Chat. Exit without saving when the request is only to compare.
- **Two to eight changed alternatives.** Prepare a JSON specification with distinct scenario IDs and at least one actual move per alternative. For example, if PBI-A is in Sprint 1 and Sprint 2 exists, use `{"scenarios":[{"id":"Later","moves":[{"pbi":"PBI-A","sprint":2}]},{"id":"Defer","moves":[{"pbi":"PBI-A","sprint":null}]}]}`. Replace the example IDs with actual records. The returned `current_schedule` supplies the “keep” case. A move to the already recorded assignment blocks that alternative.
- **Return the comparison to Chat.** Note the session ID and close any PM Agent writer holding the Vault lock. From a terminal run `pm-agent --vault VAULT scenario compare alternatives.json --id COMPARISON-ID` with a fresh ID. Resume the saved session and paste the comparison ID, `input_sha256`, and relevant results from `current_schedule` and `scenarios`: affected roles and Sprints, capacity, demand, and any blocked reason. Chat treats the results as simulations.

Use the charter to identify the scheduling or allocation decision-maker. Once a decision occurs, record the comparison, choice and rationale. After an authorized move, run plan again and retain the resulting forecast with its input revision.

## Native PM commands

Ordinary Chat uses an operation name and typed arguments. For example, {"command":"materials","args":{}} lists materials and {"command":"materials","args":{"id":"SRC-ID"}} inspects one. Use search and read for guidance. The author allowlist is narrower than the operator commands below. In the CLI use the subcommand help to inspect arguments.

```sh
pm-agent --vault . pm settings
pm-agent --vault . pm settings --document-language en
pm-agent --vault . pm intake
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
| intake | Scan non-hidden files recursively in `01_Sources/Inbox/`. Import changed bytes, retain prior SRC versions and record per-path placement receipts in `01_Sources/Intake/`. Rerun after correcting per-file failures. A receipt stays bound to the archived version after Inbox cleanup. Imported counts describe successful registrations; check the source assessment with `pm materials SRC-ID`. Formal reviews take precedence and visual or claim review gaps stay visible. |
| ingest | Exact source asset plus localized draft note and extraction status; repeated import preserves edits and verifies attachment hash |
| repo-add / sync | Explicit read scope and immutable snapshot; SHA256/revision/dirty state pinned, Claims validation not performed |
| evidence | Draft material locator or line excerpt from verified snapshot bytes; never business approval |
| settings | Read/change only the project language default; no bulk translation |
| prepare | English prepared work packet; semantic work remains to be executed |
| validate | Writes a quality report for project structure, evidence, baselines, language metadata and the local OKF authoring profile |
| coverage | Writes an English trace report based on the latest matching test runs, excluding simulations |
| plan | Project-language forecast from remaining effort and capacity; no optimization or delivery probability |
| status / impact | Writes an English recorded-state or downstream-review report for human assessment |
| questions | Read-only question scopes, dependency blockers and response checks. See [Browse questions](../agent/Clarification.md#browse-questions). |
| materials | Read-only catalog or original, extraction and evidence inspection. See [review records](../agent/Material-Reviews.md#record-and-verification-contract). |
| inspect | Read-only reference chains and baseline or source comparisons. |
| delivery | Read-only Change, UAT, Release and Benefit states, problems and next-gate inputs. See [Delivery CLI](../agent/Delivery-Workflows.md#agent-access-validation-and-compatibility). |
| baseline | Exact candidate snapshots; no identity or approval enforcement |
| okf-export | New OKF v0.3 knowledge bundle outside the Vault, with existing root-index metadata and remapped attachment references |
| okf-check | OKF v0.3 structure and optional-field warnings. Skips dot-paths and warns about ordinary Markdown without a concept type |

### Exit codes and report status

Return code 0 means completion or validation without errors. Code 1 means validation errors, or warnings in strict mode. Code 2 means invalid inputs or processing failure. With a usable renderer, failed forecasts write a blocked report. A missing renderer leaves prior output historical and returns an error.

### Source and snapshot limits

Source inputs are limited to 50 MB. UTF-8 text is extracted directly; native PDF extraction preserves page locators and Office XML extraction preserves slide/document locators. Office expanded packages are limited to 200 MB and 20,000 entries, PDF pages to 10,000 with 20 MB decompressed page content, and extracted text to 50 MB. These limits do not certify arbitrary input as safe or semantically complete. Extraction failures retain the source with an explicit status.

Repository snapshots allow up to 2,000 eligible UTF-8 files, 1 MB per file and 200 MB total. Narrow scope when these limits are exceeded. Built-in secret/build-directory exclusions and simple `.openwikiignore` exclusion globs apply; complex rules require an explicitly scoped export. Linked paths are rejected or skipped without reading their targets. Source assets and snapshot files are hash-checked before evidence is created. Published bundles exclude private state and build directories; path collisions fail instead of overwriting attachments.

Follow the [intake Playbook](../90_Agent/Playbooks/01-Intake.md) for visual review. Multi-context terminology hints apply at passage level.

See [locale catalogs](../90_Agent/Language-Policy.md#deterministic-tools), [OKF bundle checks](../90_Agent/OKF-Profile.md#bundle-production-and-checks), [record fields](../00_Governance/Schema.md#core-record-fields) and [OpenWiki scope](../03_Systems/OpenWiki-Integration.md#scope-and-limitations).

## Native document submission

Codex, Claude Code and other hosts can use the same draft lifecycle without an Author model turn. Use an initialized Vault and a configured provider. Run a read first and retain the returned session ID. The last JSON event includes `submission`. Pass `--submit -` to read the request from stdin.

```sh
pm-agent --vault "$VAULT" chat --json --submit '{"name":"read","arguments":{"target":"REQ-PRINT"}}'
pm-agent --vault "$VAULT" chat --json --session "$ID" --submit - < request.json
pm-agent --vault "$VAULT" chat --json --session "$ID" --inspect
pm-agent --vault "$VAULT" chat --json --session "$ID" --respond '{"id":"EXACT_INTERACTION_ID","response":{"action":"approve"}}'
```

Build request.json from the complete proposed note and actual read output. For example, replace the placeholders in
`{"name":"write_draft","arguments":{"target":"05_Backlog/PBI-PRINT.md","base_ref":null,"content":"COMPLETE_MARKDOWN","citations":[{"evidence_ref":"E_FROM_READ"},{"source_ref":"R_FROM_READ","start_line":5,"end_line":6}]}}`.
Use null only for creation. For revision read the target and supply its source_ref. Omit generated version, approval, source pins and pending ledger. Use a current decision_ref citation for the authorized published conclusion. Use the same session as the relevant holds. Reads issue no model request. A changed draft requires configured independent review and explicit preview confirmation, which may incur provider costs. Set top-level `"recheck":true` only to submit identical bytes lacking current proof for review. This preserves the document version.

Show the exact preview before asking the operator to approve or deny. Never approve on the operator's behalf. After interruption inspect the existing session and receipt before acting. Reconcile an uncertain write against the actual files. Never reissue it blindly. A saved document has its own claim history in 01_Sources/Claims. Inspect with `pm trace ID`. Files without a verified local receipt convey no current authority.
