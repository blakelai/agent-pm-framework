---
type: "Reference"
title: "PM Agent implementation milestones"
language: "en"
---

# PM Agent implementation milestones

The approved direction is a local Rust TUI for macOS/Linux, sharing project documents through Git. Required provider profiles are OpenAI, Ollama, vLLM, CLIProxyAPI and OpenRouter. No development staffing, availability or target dates were supplied; this plan does not invent them.

## Working implementation

| Module | Implemented behavior |
|---|---|
| Workspace | Obsidian-compatible document scan/read/search, source hashes, draft state and language checks, stale-write rejection, path/symlink restrictions |
| TUI | Separate Browse/Chat modes, eleven document categories, shared Markdown rendering, mouse/scrollbars without stealing Chat input focus, collapsible/maximized reading, multiline input, word deletion, file and clipboard image attachments, command/Skill completion, input recall, structured collapsible activity and focus-aware cancellation/exit |
| Failure diagnostics | Preserved operation/path/cause chains, literal expandable Chat diagnostics and saved failure replay; offline selected-stage guidance checks, safe configuration parse locations and identified MCP startup stages |
| File refresh | Background content polling for knowledge documents, baselines and catalogs; automatic browse/planning/delivery updates, retained drafts and stale-preview invalidation |
| Structured editing | Human-operated forms for allocations, iterations, forecast dates, PBIs, risks and draft decisions; reviewed diffs, existing readiness/planning checks, optimistic conflict checks and edit records |
| Provider probes | Explicit isolated CLI/Chat checks for completed SSE text, schema-matched function calls and tool-result continuation; private observations, configuration freshness and service-only usage |
| Agent evaluations | Operator prepare/run/inspect workflow for isolated synthetic cases, including a six-stage requirement workflow using actual preceding artifacts and fresh sessions; pinned inputs, per-stage evidence, evaluation-only bounds and separate unperformed semantic review |
| Session execution | No interactive request/step cap; manual cancellation, durable attempt accounting, optional reported-token guard, unknown legacy/missing totals and local CLI/Chat inspection |
| Provider | Responses and Chat Completions SSE adapters, hash-verified local image inputs, fragmented UTF-8 and function arguments, local conversation replay, error/cancellation handling |
| Clarification | Explicit project/record scopes, transitive draft/baseline gates across sessions, independent continuation, answer provenance and read-only Questions view |
| Agent runtime | Stage Skill/Playbook plus explicit custom Skills, dependency/reference validation and activation fingerprints; tool loop, persisted questions and sourced draft writes |
| Source-to-claim review | Independent model context before Agent draft writes; versioned transitive evidence, recorded review requests, scoped questions for unsupported assertions and unchanged-candidate resume; model judgment remains fallible |
| Planning | Native Rust estimates/capacity/dependencies, localized Markdown reports and structured forecast data; no interpreter required |
| Interactive planning | Iteration-filtered PBIs, role capacity/demand, supplied allocations and project-wide signals; reviewed single-item scheduling with before/after planning impact |
| Delivery workflows | Dedicated Change/UAT/Release/Benefit views and typed editors; versioned evidence gates, historical outcome preservation, read-only Agent overview |
| Traceability and governance commands | Native coverage/status/impact, baseline capture and pinned fingerprints, settings and work packets; compatible legacy content hashes |
| Validation | Native language, terminology, traceability, readiness/acceptance, source and baseline integrity, local OKF authoring checks; structured findings and strict-mode exit status |
| Source operations | Native material import and PDF/Office text extraction, repository registration, immutable snapshots, hash-verified evidence capture and read-only paginated source-file discovery |
| Material inspection | Local source catalog, explicit bounded original/extraction checks, claim locators and review gaps; background TUI inspection and rechecked desktop opening |
| Material review records | Human-operated version-bound review forms, actual scope/actor/time/method/outcome, explicit correction history and shared current-review checks; originals and claims remain unchanged |
| Impact and comparison | Read-only reference chains, explicit baseline/current and pinned/latest source comparisons; background TUI reads, integrity checks and stale-result invalidation |
| OKF exchange | Native bundle validation and staged portable export; exact raw attachments and typed Skill concepts |
| MCP | Official Rust SDK, stdio/Streamable HTTP, all discovered tools by default with optional exact-name restrictions or an explicit empty list, schema validation, exact-call authorization |
| Store | Versioned SQLite sessions, tool ledger and document projection; checked legacy adoption with a mandatory safety snapshot, operator inspect/migrate commands and rejection of unsupported schemas; unknown outcomes require reconciliation |
| Backup and restore | Operator CLI and TUI Recovery panel, reviewed writes, cancellable background operations, manifest-bound restore checks, optional consistent SQLite snapshot and standalone recovery into a new private Vault |
| Distribution | Native macOS Apple Silicon/Linux x86_64 package pipeline, clean starter and checksums, verified user-prefix installation with retained versions, package smoke checks, tag-triggered draft releases and source-build CI |

The executable workbench now has 19 native PM commands. Production execution and packaging no longer use Python, an embedded toolkit or an interpreter setting. Existing workflow procedures cover intake through operations. Structured editors, interactive scheduling/resource views, initial dedicated delivery workflows and human material review records are implemented; automated visual extraction, advanced planning and broader live-project evaluation remain on the product roadmap.

## Delivery sequence and acceptance

| Milestone | Current state | Exit criteria |
|---|---|---|
| 0. Contracts and technical integration | Protocol fixture implementation complete; live provider certification pending | Both adapters and both MCP transports exercise actual request/result cycles; real endpoints validated separately |
| 1. Local workbench | Implemented | Browse real Vault records without a model; persist/restore conversations; preserve source/baseline boundaries |
| 2. Grounded analysis MVP | Initial vertical flows implemented and exercised with one live model | Sources -> explicit questions -> sufficient answers -> sourced draft -> deterministic validation; broader real-project evaluation pending |
| 3. Full delivery controls | Planning and delivery views implemented; advanced planning and broader release scopes pending | Baseline/change gates, resource calendars, remaining forecasts, risks, UAT/release and benefits operated through typed commands and views |
| 4. Materials and reliability | Native ingestion, inspection, human review records, backup/restore and known legacy runtime migration implemented; automated vision/OCR, semantic evaluation, additional migration contracts and advanced conflict handling pending | PDF/slides/images reviewed with locators; missing extraction never presented as complete; backup/restore and supported migrations exercised |
| 5. Pilot and release | Packaging/installation and repeatable synthetic Agent evaluation implemented; real-project pilot, broader service/human semantic evaluation and formal publication pending | Real internal-system project, live provider matrix, semantic/clarification evaluations, exercised platform packages and reviewed release publication |
| 6. Chat draft preview and apply | Single-PRD Chat flow verified with local fixtures and one live provider case | Chat shows the proposed draft diff, cited evidence and open questions before writing. Explicit confirmation applies the reviewed draft through the existing write checks and records the Run. Changes to the original, sources or applicable baseline invalidate the preview. Missing evidence blocks affected changes while supported independent work can continue. |
| 7. Structured execution events and JSONL | Implemented and exercised with local CLI and TUI fixtures | `chat --json` streams versioned events that let consumers distinguish completion, failure, cancellation, limits, and pauses for clarification, approval or reconciliation. Events identify the session and turn and link to available Runs and artifacts. The TUI can use the same execution states to show progress. |
| 8. Persistent task goals | Implemented and exercised with local CLI and TUI fixtures | An explicitly set goal, its scope and verifiable completion criteria survive restart. A resumed session uses saved progress, respects clarification and authorization gates, and records the actual artifacts and checks supporting completion. |
| 9. Version-pinned change review | Implemented and exercised with local CLI and TUI fixtures | A user can compare a selected candidate with an approved baseline and receive findings linked to evidence and affected requirements, PBIs and tests. The review records the compared versions and distinguishes mechanical check results from semantic findings. |
| 10. In-flight turn steering | Implemented and exercised with local CLI and TUI fixtures | A user can send a correction to the active turn. A stale turn identifier is rejected. The runtime receives the correction at a tool boundary and invalidates superseded previews. Dispatched operations with uncertain outcomes enter the existing reconciliation flow. |
| 11. Long-session context compaction | Implemented and exercised with local protocol fixtures | The model can continue beyond the current history-size limit using a compacted context. The complete local history remains available, and the resumed model context retains exact references to source snapshots, baseline hashes, unresolved questions and pending operations. |
| 12. Planning scenario branches | Implemented and exercised with isolated scheduling fixtures | Users can compare capacity, dependencies and forecast impact for scenarios that share a version-pinned set of planning inputs. Scenario results are labeled as simulations. The selected scenario can be applied through the reviewed scheduling workflow after its inputs are rechecked. |

Milestones 6–12 follow the priority order proposed in the review of this [Codex CLI source revision](https://github.com/openai/codex/tree/b9e830fb986ae478ce59c3c97408bdfa1bd5ddab). Milestone 6 starts with a single PRD draft in Chat. Local fixtures exercise preview and apply, stale review, and continued independent work while a scoped question is open. [Terminal draft review](Interaction.md#prd-draft-review)

On 2026-11-27, a live case used the published PM Agent tool-approval behavior as evidence in isolated Vault copies. CLIProxyAPI with `gpt-6.2-sol` over Responses exercised CLI confirmation, separate original/source/baseline changes that invalidated a pending preview, and TUI confirmation of an independent draft while an expiry-policy question stayed open. Document validation separately reported missing ownership and contexts, formal evidence links, and upstream BRD traceability in the CLI test draft. [Published case source](https://github.com/blakelai/agent-pm-framework/blob/39a0fdfdd5ee5ee0148a01c053a2a3e514bf9eac/agent/README.md#tool-approval-choices)

Milestone 7 introduces the version 1 Chat JSONL stream. Local CLI fixtures cover ordering, streaming before an SSE response closes, interruption, durable pauses and Run and artifact paths. The TUI displays progress from the same typed runtime transitions. [Chat execution event contract](README.md#stream-chat-execution-events)

Milestone 8 adds operator-defined goals with exact draft targets and optional native validation. Local CLI fixtures cover restart, scope rejection, validation against saved versions, stale evidence, and pauses for clarification and approval. A TUI fixture verifies that operators can set and inspect a goal using local session state. [Task goals](README.md#save-a-task-goal)

Milestone 9 adds offline change reviews against an approved baseline. The CLI can compare captured versions and save a report with linked semantic observations supplied by the operator. F8 previews the active document against an explicitly selected baseline. Local fixtures cover affected requirement, PBI, test case and test run links, stale review inputs, approval rescission and snapshot integrity. A terminal smoke test opened the F8 review in an isolated Vault and displayed the mechanical checks, pending semantic findings and exact diff. [Version-pinned change review](Inspection.md#version-pinned-change-review)

Milestone 10 adds `/steer TEXT` in the TUI and opt-in JSONL correction frames on CLI stdin. Local fixtures cover stale IDs, interrupted streams in both provider protocols, superseded PRD reviews and previews, and saved corrections that survive an uncertain tool dispatch and resume after reconciliation. An isolated terminal session sent a correction during a mock provider's open stream and displayed the corrected reply. [Correct a running Chat turn](README.md#correct-a-running-chat-turn)

Milestone 11 adds local context checkpoints before replaying long conversations. CLI protocol fixtures exercise both providers past the old history limit, including checkpoint reuse after restart, repeated compaction, preserved history and unresolved questions, and exact references to archived source versions and reconciled operations. An isolated terminal session resumed a saved conversation over the old limit and displayed the compaction notice and the mock provider's reply. [Long-session replay](Session-Limits.md#long-session-replay)

Milestone 12 compares alternative batch sprint assignments against one pinned planning input set. The CLI creates and inspects simulations. F5 → S opens saved alternatives in the TUI and supports a separate application review and confirmation. Local fixtures exercise dependency and capacity differences, stale review rejection, audit failure rollback and interrupted batch recovery. An isolated terminal session compared alternatives, reviewed a two-PBI swap, and applied it with Ctrl+S. [Planning scenarios](Planning-View.md#compare-planning-scenarios)

## Milestone 13 — Large-Vault retrieval and retention

The three phases implement shared incremental retrieval, reviewed knowledge consolidation, and operator-reviewed retention of shared Run notes and private sessions. Chat compaction continues to preserve accepted history and the tool ledger. [Long-session replay](Session-Limits.md#long-session-replay) · [Runtime storage](Storage-Migrations.md)

### 13a — Implemented and benchmarked

The Agent, terminal and local CLI search one rebuildable catalog per open workspace. Refresh checks file metadata and parses changed Markdown. Queries rank stable IDs, paths and titles, apply context, type and lifecycle filters, and verify the selected page against current bytes. Operators can request historical notes and Run records explicitly or pin an immutable snapshot by path and SHA-256. The authoritative PM checks retain their full scope. [Operator guide and tool contract](Automatic-Refresh.md#searching-a-large-vault)

The ignored Rust benchmark creates 1k, 10k and 50k synthetic Vaults and compares a frozen copy of the original full-scan algorithm with the production tool on the same files. Twenty two-call tasks per size search for a Chinese substring, a code identifier, an ID or a title and read the required source. It measures local search latency and serialized result bytes, checks the cold and one-edit read counts, and resolves the pinned snapshot after the active note changes. Run it with `cargo test --locked --test retrieval_benchmark -- --ignored --nocapture`. The performance targets apply to a warmed process at 10k notes. Provider token usage requires a separate provider observation.

Local macOS arm64 run, 2026-11-28, Rust debug test profile. Times are milliseconds. The paired control and indexed search used the same files and tasks. Each incremental refresh followed a single edit and reread one note.

| Authored notes | Full scan P95 | Indexed P95 | Cold catalog | One-edit refresh | Median bytes per task, full / indexed |
|---:|---:|---:|---:|---:|---:|
| 1,000 | 65.61 | 4.36 | 70.79 | 4.25 | 4,505.5 / 1,417.5 |
| 10,000 | 755.74 | 45.62 | 728.48 | 43.80 | 4,505.5 / 1,418 |
| 50,000 | 6,331.71 | 357.27 | 6,166.06 | 279.54 | 4,505.5 / 1,418.5 |

At 10k notes the warm P95 fell 94.0% and median result bytes fell 68.5%. A warm index scan read zero unchanged note bodies. Returning a page still rereads each selected file for its hash, and the task reads its chosen source. The synthetic notes are short. Disk enumeration, query text and note sizes affect elapsed time.

### 13b — Implemented reviewed knowledge consolidation

The Agent lists candidates on demand. Operators use the local CLI to preview and confirm a canonical path, exact source versions, draft text, incoming references and baseline locators. One atomic publication records the review and changes the current search projection. Identical content and unambiguous explicit replacements share a result. Notes with overlapping or conflicting claims remain separately discoverable alongside the draft summary. Stale or competing reviews fall back to individual sources. [Commands and retrieval behavior](Automatic-Refresh.md#reviewing-duplicate-and-superseded-knowledge)

The disposable procurement pilot exercised discovery, review, retry, search and invalidation with six identical handouts. Current hits changed from six to one and the compact JSON response fell from 1,203 to 391 UTF-8 bytes. History returned all seven notes including the summary. Editing one handout restored six individual hits. All 118 pre-existing Markdown hashes matched immediately after publication, the version-pinned requirement remained readable, and the pilot Vault passed native validation. The regression suite covers conflicting numerical claims, ambiguous replacement, expanded groups, changed inbound links, immutable baseline locators and tampered summaries.

At each of 1k, 10k and 50k notes the consolidation benchmark checked the same duplicate group, confirmed one current and three historical results, read a pinned baseline file by SHA-256, and restored the two individual results after an input change. Reproduce with `cargo test --locked --test retrieval_benchmark measure_reviewed_consolidation -- --ignored --nocapture`.

### 13c — Implemented reviewed Run and session retention

The operator can preview age, count and byte policies separately for active Runs, active sessions and each cold archive. A confirmed hash binds the selected versions and destinations. Monthly shared index pages preserve Run IDs, outcomes and archive links. Completed sessions retain their raw payloads, checkpoints, approvals and ordered tool outcomes in private verified units. Held evidence and remaining pressure appear in the preview. [Retention commands and recovery](Backup-and-Restore.md#reviewed-history-retention)

In the disposable procurement fixture, the CLI archived 624,715 logical session bytes and kept 671 bytes of held sessions and ledger evidence. The runtime database and sidecars went from 684,032 to 28,672 bytes after compaction. The optional private backup restored the exact session payload, timestamp and ordered calls, including the reconciled outcome. Project-only restoration preserved the privacy boundary. A stage-scoped batch indexed 103 older Runs on two pages and kept the newest Run and the other stage active. Run cases also cover referenced Markdown paths, stale expiry reviews and exact restoration. A separate copy of the procurement pilot archived two of three additional review Runs and kept the canvas-linked Run at its original path. All 112 pre-existing Markdown files retained their hashes, native Vault validation passed, and restoring a Run reproduced its SHA-256. Recovery tests exercise interrupted publication and recovery after a committed SQLite removal. Reproduce the operator cases with `cargo test --locked --test retention -- --nocapture` and journal tests with `cargo test --locked --lib retention::tests`.

### Proposed acceptance checks

Use synthetic Vaults with 1,000, 10,000 and 50,000 notes, including Traditional Chinese, code identifiers, exact duplicates, similar but conflicting records, historical versions and pinned audit evidence. Compare the same dataset and tasks before and after each phase, and treat these thresholds as initial engineering targets.

- At 10,000 notes, reduce warm-search p95 latency by at least 50% and median retrieval result bytes per benchmark task by at least 30% against the measured baseline. Report cold build and incremental update times separately. Track reported provider tokens separately from local bytes.
- All pinned versions resolve with matching hashes. The fixture's required active sources remain discoverable. Superseded or duplicate material appears as one reviewed result in the default search scope and remains accessible through history lookup.
- An edit, rename, deletion or interrupted refresh never publishes an obsolete match as current. Stale consolidation previews and ambiguous canonical versions require a fresh review.
- After cleanup, eligible active history stays within configured bounds, held records remain accessible, and archive corruption, interruption and restore are exercised. Verify that restored session IDs, hashes and tool outcomes match the original evidence.

Use the 13a catalog and measured retrieval costs for consolidation and Run selection. Establish restore compatibility before enabling retention by policy.

## Next engineering work

1. Extend [delivery workflows](Delivery-Workflows.md) after real-project evaluation: multi-baseline or non-requirement release contracts, cost aggregation, explicit history migration and richer evidence navigation. Existing forms and scheduling are described in [Editing](Editing.md) and [Planning view](Planning-View.md). A calendar-duration model needs separate requirements for turning person-days into task dates.
2. Evaluate [scoped clarification](Clarification.md) with real project questions and extend [impact and comparison](Inspection.md) after usage feedback: material revision contracts, broader relationship types and richer evidence navigation. [Automatic refresh](Automatic-Refresh.md) now uses background content polling; operating-system notifications and automatic conflict reconciliation remain possible reliability improvements.
3. Extend [provider probes](Provider-Probes.md) and [session limits](Session-Limits.md) with provider-reported capacity and explicitly sourced monetary budgets, tested retry policies for proven idempotent reads, MCP OAuth, and reviewed visual extraction. The [Materials workbench](Materials.md) provides source/extraction/evidence inspection and [human review records](Material-Reviews.md); OCR, authenticated review attestation and semantic evaluation remain separate work. Current session guards use request attempts and reported total tokens only; they do not infer context windows or costs.
4. Use the [synthetic evaluation runner](Evaluation.md) for repeatable missing-input, draft-chain, Wiki/code-conflict and capacity observations. Source-file discovery and complete referenced guidance now support those runs; evaluate actual outcomes independently of deterministic tests. Expand the live provider matrix using user-specified endpoints/models and evaluate a separately scoped real repository/OpenWiki/source workflow. Installed model names, business sources and semantic decisions must not be inferred. Custom cases, automatic answer matching and human review attestations remain unimplemented.
5. Extend [backup and restore](Backup-and-Restore.md) and [runtime migrations](Storage-Migrations.md) only after additional compatibility contracts are defined. The original unversioned three-table runtime now has a checked migration to version 1 with a mandatory safety snapshot. Document-format migrations, automatic backup scheduling/retention, encryption and recovery without a working Vault through the TUI remain unimplemented.
6. Exercise the [native package and installation procedure](Installation.md) in the pilot environment before formal publication. Initial targets are the user-selected macOS Apple Silicon and Linux x86_64. Signing/notarization, a project licensing/distribution policy, additional platforms and automatic updates need separate decisions; this pipeline creates draft releases only after a matching tag and successful native package checks.

## Validation boundary

On 2026-10-15, local checks passed 29 Rust tests, 73 framework tests, formatting, Clippy and the 58-document OKF authoring profile. The Rust suite includes a differential test covering 41 planning cases against the existing Python implementation: arithmetic, unknown estimates, remaining work, calendars, cross-project FTE, dependencies, external waits, blocked inputs and localized reports. Planning dispatch is native; the current binary acceptance test runs with an empty executable search path. Additional checks cover rejected translations, preserving prior reports and rejecting linked planning inputs. A real terminal session exercised document browsing, search, view switching and clean exit. Protocol tests used disposable loopback services and both MCP transports. GitHub CI passed on macOS and Linux for the workbench implementation and its first live-test refinements.

Native governance adds 34 differential scenarios covering coverage, status, downstream impact, candidate/approved/rescinded baselines, current and historical fingerprints, simulations and conflicting test results. Semantic-hash parity covers 262 numeric/Unicode cases and six legacy scalar/list representations. Rust-created baselines are readable by the original Python implementation. Settings/work-packet tests confirm that language changes do not translate existing records or create approvals. Duplicate IDs, linked active records and escaping snapshot paths are rejected.

On 2026-10-16, native validation increased the Rust suite to 33 passing tests. Its 79 differential scenarios compare finding severity, code, path, counts and default/strict exit behavior with the original validator; selected human-facing messages are also compared exactly. Cases cover language settings, terminology, missing or stale source evidence, actual readiness records, approved and rescinded baselines, pinned-version acceptance, excluded unrelated test passes and the local OKF profile. Additional tests check malformed/non-UTF-8 records, symlinks, invalid settings through the actual CLI, and exclusion of private/raw material and native Skill adapters. Invalid records remain visible as findings while independent checks continue. Frontmatter ending at EOF is accepted consistently with existing notes. These checks do not prove semantic completeness or authorize project approvals.

The source/OKF migration completes the 15 native PM operations and adds seven Rust tests. They compare nine material cases and nine bundle-validation cases with the independent oracle, including exact snapshot IDs, evidence metadata, export maps and exported concept bodies. Further checks cover blank/encrypted/malformed PDFs, Office size limits and external entities, original-byte preservation, snapshot tampering, exclusion rules, path escapes, maximum-length repository IDs and Git state reads without source-repository hooks. An actual binary test runs PM command dispatch and PDF ingestion with an empty PATH. The original Python implementation remains exclusively under tests/legacy, with development-only dependencies under tests/requirements.txt.

The user-selected CLIProxyAPI gateway and `gemini-3.8-flash-high` passed two live synthetic scenarios in a separate disposable workspace:

- Planning: document tools inspected missing inputs, `ask_clarification` persisted and surfaced a question, an explicit fixture answer supplied capacity and estimates, and `resolve_clarification` recorded the resolution. The PM tool produced a 3.00 person-day forecast with Backend/QA capacities of 7.20/3.60 person-days. Assertions checked the completed session and report.
- Draft chain: the model ingested the supplied fixture text, captured evidence, and created glossary, BRD, PRD, REQ and PBI drafts with two acceptance criteria. Assertions checked source hashes, upstream links, requirement satisfaction, draft/proposed states and unspecified effort/dates. Validation found no errors in the new chain and correctly reported a missing context in an unrelated planning fixture. Source/evidence review and unapproved-draft warnings remain expected; coverage also reported missing test execution and release evidence. No project approval was claimed.

These scenarios validate only the selected route and supplied inputs. They do not certify other providers or general model reasoning. Live runs led to fixes for redundant local-tool authorization, reading the tool manual, bounded multi-step continuation and requirement views that follow document types even outside conventional subfolders. Templates remain available in All but are excluded from project-specific views. The synthetic records and local credentials are excluded from the framework distribution.

On 2026-10-15, a further live invocation used the native Rust planner. The saved tool ledger confirmed `engine: rust`, successful completion, 3.00 scheduled person-days, one unestimated item and capacities of 7.20/3.60 person-days. The model reported those actual results without changing fixture inputs.

Automated tests use synthetic temporary data and local protocol servers. They exercise model protocol handling and runtime behavior, not the quality of a real model's reasoning. A local `doctor` result is not a provider certification. Structural OKF checks do not prove language quality or truth of claims. The UI renders terminal Markdown and exposes properties separately; diagrams and original media open through desktop tools.

See [application usage](README.md), [framework workflow](../00_Governance/Workflow.md) and [evaluation method](../90_Agent/Evals/Evaluation-Method.md).

## TUI and custom Skill iteration

The agreed interface and loading behavior are documented in [Interaction](Interaction.md) and [Custom Skills](Skills.md). Both protocol adapters retain service-reported usage; absent values are not estimated. Skills are explicitly selected, validated and recorded with content hashes. Changed Skill instructions cannot silently govern a pending tool operation. Automated event, rendering and local-provider tests accompany this iteration; real terminal and provider coverage remain bounded by the recorded checks.

## Chat interaction refinement

Chat supports `/exit` and empty-composer Ctrl+D with cancellation/persistence before exit, `/` and explicit-leading `$` completion, keyboard/mouse selection, input history, and independent message/activity blocks. Ordinary replies remain expanded; service-supplied thinking, tool details and notices are collapsed until clicked or toggled with Ctrl+T. Resume reconstructs both protocol histories, including recorded results and pending tools. Compatible reasoning fields are stored outside model wire messages; Responses encrypted items are never displayed.

The added protocol fixtures and terminal event/buffer tests cover reasoning separation, durable replay, completion without execution, missing/invalid candidates, Unicode, multiline history, mouse toggles, small windows, exit conditions and the established Esc/Ctrl+C semantics. See [Interaction](Interaction.md) for supported fields and terminal limitations. This iteration adds no automatic request cap, new approval authority, inferred Context usage or synthetic thinking.

The next input refinement adds Ctrl+W word deletion and explicit Ctrl+V clipboard reads on a background worker. PNG attachment chips support removal and image-only submission. Submitted pixels use source assets and local hash-bound session references; both protocol adapters receive image data only after the asset is rechecked. Failed input acceptance retains pending attachments, and delayed clipboard results cannot restore a cleared draft. Mouse conversation clicks, wheel events and scrollbar dragging keep the composer focused; reading position and automatic following remain independent.

Tests cover Unicode cursor deletion, immediate typing after mouse operations, clipboard draft lifecycle, both image request formats, pixel round trips, source review remaining pending, clarification answers remaining unresolved, session replay, missing/tampered/escaping assets and an explicitly isolated Linux X11 clipboard. This adds image transport, not automatic visual evidence approval or OCR. Native desktop/terminal support and the selected model's vision capability remain environment-specific.

## Older-workspace diagnostics

Missing required governance and missing MCP executables independently reproduced the same generic `No such file or directory (os error 2)` message. File metadata reads and process launch now attach their paths or server/command identity; the runtime and Chat boundaries retain the complete cause chain instead of keeping only its outer message. Configuration parse diagnostics expose category and location without echoing raw source values. Expanded errors preserve literal punctuation and line breaks, and saved execution errors appear on session replay.

`doctor --stage STAGE` now checks the same required guidance, selected Skill dependencies/references and Playbook before any service connection, reporting independent gaps without creating runtime state. It does not repair projects or certify live provider/MCP availability. [Troubleshooting](Troubleshooting.md) describes interpretation and next steps. These reproductions identify possible causes; they do not establish the exact missing file in an unavailable remote project.

## Traceability migration, stage 1

Call `traceability::lineage(&records, id)` on a single loaded snapshot for a read-only structural trace. Each step retains its consumer, typed relation, resolved record, locator and pin state. Steps marked `derived` belong to upstream records. For example, a PBI's full `satisfies` list cannot establish which requirement an individual AC verifies. Authors do not need to supply a separate ancestry graph.

The resolver checks unique IDs, paths, AC declarations, block anchors and cycles. Evidence records identify original material or captured repository ranges. A verified digest establishes byte identity only. Material review status comes from the existing review records. Grounding retains responsibility for individual claim spans, review receipts and decision adoption. Test runs expose their recorded requirement fingerprints and stop at case links. Decision evidence also ends traversal. Only the existing execution and baseline checks can award pass or approval credit.

Inspection keeps navigation and recorded reads visible as impact candidates. Validation still checks unsafe links and retains identifiable references from invalid siblings. Freshness follows the saved source inventory, so a changed upstream record can publish while affected consumers await review. No trace operation updates pins, versions, receipts or journals.

The strict trace is available for policy migration. Current writes, coverage and completion keep the existing TC requirement overlap, PBI-side `ac_coverage` and legacy manual case rules. AC-specific requirement attribution, new execution snapshots and changes to author or reviewer instructions remain separate work. Other document types retain their current policies.

### Which links each consumer follows

The ordered relation list in `traceability/resolver.rs` supplies separate views for existing consumers. Their outputs answer different questions.

| Consumer | Stage 1 behavior |
| --- | --- |
| Strict lineage | Include typed paths, bare AC and EVD references, provenance and terminal execution or decision evidence. A TC declaring an AC needs overlapping requirements even when the requirements field is absent. |
| Coverage and edit scope | Coverage uses explicit TC requirements and PBI satisfaction. Both consumers check the AC mapping. Legacy PBI-side selections remain execution obligations. |
| Freshness | Follow saved source pins. A bare TC without a source inventory is legacy unpinned. A source inventory missing the linked PBI requires review. |
| Inspection candidates | Include path relations, recorded source paths, contexts, provenance and Wiki references. A bare AC or EVD link alone contributes no candidate. Later matches determine the displayed basis. |
| Native `pm impact` | The historical affected list follows Wiki references and glossary contexts only. The separate source review uses saved pins. An empty affected list cannot prove independence. |

Keep these discovery exclusions until the AC policy in stage 2 and broader evidence policy in stage 3 are reviewed. Compare the same fixtures across consumers before expanding either report.

## Traceability migration, stage 2

This replaces the stage 1 TC behavior above. Use `traceability::case_scope` for both a proposed case and a stored case. Resolve each `covers_ac` to a unique declaration, then select its owner's `ac_requirements` entry. A single satisfied requirement is sufficient when the mapping is omitted. Multiple satisfied requirements need an explicit mapping for each selected AC. An issue-only bug can point to its issue without creating requirement coverage. Missing scope and conflicting explicit requirements need review. Legacy manual cases without an AC retain their explicit requirements. An upstream publication leaves downstream pins and versions intact.

For provisional work, a supported AC can justify instructions for observing the established behavior. For example, a tester can record the case IDs before printing and compare them afterwards. Saying that a particular production portal exists or that an operator may allocate a new number introduces a separate claim. The reviewer needs independent original evidence for that claim. The runtime only offers exact AC declaration lines after replaying the saved owner and requirement reviews against their current bytes. It checks the dependency chain and pending decisions independently. The reviewer decides whether a proposed observation proves the expectation. Equal counts can conceal an addition and a deletion. A wording revision returns to the author without a save or a new decision.

`pm execution-scope` captures case, owner, criterion, mapped requirement or issue, build and evidence identities. Keep the returned fields with the observed outcome, actor, environment and time. Structural validation reads the saved envelope. Current pass matching compares that envelope with the current design and proof. A later remap cannot move a run to another requirement. Legacy results remain readable without acquiring frozen proof. Upgrading managed guidance does not rewrite cases, runs or confirmed journals.

### Interpreting earlier evidence

A provisional case uses a closed set of observations in `grounding/test_design/intent.rs`. Each instruction binds to one reviewed physical declaration. Require a substantive instruction for every selected AC. New assertions need an applicable resolved Question pinned to this case, an exact decision body and a verified application on that unit. Original mentions and reviewer classifications alone cannot authorize them. The historical stage-two policy digest selects its saved interpretation only for replay. Pending dispatch always checks the current digest.

`execution::Identity` compares frozen case membership and scoped fingerprints independently of the outer run fields. Rank first, then validate the winner. An undated matching frozen run prevents verification until its chronology is known. A malformed potentially matching identity competes in time order and cannot grant credit. A new Done transition ranks all applicable runs and requires the winning pass in `acceptance_evidence`. Recorded Done inspection checks the originally attached evidence. Requirement order and an omitted null issue hash do not change identity. Only a manual case without AC links can use legacy REQ evidence for a new outcome, regardless of version. A shared case resolves every mapped REQ in the approved baseline before the item-specific check. Completed TC receipts from the released v0.2.8/v0.2.9 policy family and stage 1 require their original policy digest and an empty reviewed-line inventory. The stage 2 preview policy authenticates its saved line bindings. Replay checks the original response, outcome and assessment. Native save history also requires the original session dispatch. None of these earlier policies authorize pending saves. Recorded validation substitutes approved baseline REQ fingerprints and keeps old explicit case evidence separate from precise current mapping. A historical warning never adds current proof.

### Current execution proof

A frozen Test-Run stores exact TC IDs. Resolve these IDs through the unique managed testcase index even if a different file has the matching filename. Legacy case references retain Vault path semantics. A complete list of other resolved cases establishes separate membership. Missing, duplicate, malformed or unresolved entries leave membership uncertain when requirement fingerprints overlap.

Both loaders keep identifiable Test-Runs with unusable IDs in the execution inventory. Recognize a declared Test-Run, a frozen execution envelope or case snapshot, and legacy scope with execution markers independently. Losing the type, executor or outer list cannot erase a surviving case snapshot. Without the outer list, a complete set of frozen case IDs with independently matching versions and hashes can exclude a separate case sharing the same requirement. It cannot earn a pass. Damaged claims can displace a pass but cannot provide positive evidence or serve as link targets. Recorded Done inspection uses its attachments. Current checks include competing events regardless of attachment.

A later event naming the same case still competes when it loses the entire scope. An absent scope cannot supply current AC proof. Treat a different case ID or a different immutable TC revision (both version and hash differ) as separate. A lone conflicting fingerprint or changed derived basis leaves the outcome uncertain. If both case lists are lost, matching requirement tokens still prevent an older pass from winning. A later valid execution can supersede a dated damaged event. At equal times, failures and unusable evidence take precedence.

Require nonblank text for the executor, environment and build, a timestamp with timezone, and an explicit passed, failed or blocked result. Ignore explicitly simulated executions. Reject malformed simulation flags and simulated or hidden proof even if its hash matches. Capture and current validation use the same proof checks. A matching hash establishes which bytes were supplied. It cannot establish that a human actually performed the test.

### Stage 3 regression boundary

Historical UAT and release evaluation still need separate work. In `delivery.rs`, `uat_scope` follows current PBI and case links while only the requirements are frozen. Choosing the latest result before applying the review cutoff can hide a prior pass. The baseline inventory in `baselines.rs` excludes PBI and TC snapshots.

Test an accepted UAT followed by a changed AC mapping and a later matching failure. Historical acceptance must remain tied to its original scope and review time. Current verification must report the failure and release readiness must be evaluated separately. Also test a matching failure **before** the review that supersedes the prior pass. Keep incomplete legacy history readable and report unavailable proof without manufacturing retrospective acceptance.

## Traceability migration, stage 3

The [relation table](../00_Governance/Schema.md#direct-dependencies-and-claims) supersedes the discovery exclusions above. Inspection keeps navigation for browsing. Impact follows semantic fields and pinned sources, including bare EVD and AC links. Coverage projects only test cases and PBIs to REQs. Validation checks outgoing typed links at draft preparation and again before save. The trace command reports structural diagnostics. The delivery editor captures the inputs of the human decision and never upgrades a historical observation into a current pass.

The delivery fixtures cover passes and failures around review time, remapping, unrelated same-REQ cases, single builds and component manifests. The review fixtures check inheritance through original material review. Inspection fixtures check stable blocks, duplicate aliases, cycles and bare evidence. Replay retains the original policy digest for completed stage-two writes.
