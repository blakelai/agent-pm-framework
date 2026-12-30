---
type: "Reference"
title: "PM Agent application"
language: "en"
generated: {"by": "agent:codex", "at": "2026-12-05T13:40:33+08:00"}
---

# PM Agent application

A working first implementation of the local Rust terminal agent. It browses the existing Obsidian workspace, runs its project-management tools, and uses a configured model to read evidence, ask questions and write sourced drafts. macOS and Linux are the target platforms. See [implementation status](Implementation.md) for completed work, tests and remaining milestones.

## Build and start

For prebuilt macOS Apple Silicon or Linux x86_64 packages, follow [installation and upgrade](Installation.md). The executable embeds a clean Framework starter. Use `pm-agent --vault /projects/new-project vault init` to start a Vault, or follow the [reviewed Vault upgrade procedure](Installation.md#upgrade-a-vault) for an existing project. Both operations work offline.

Run from the framework repository root. Rust 1.96+ and a C toolchain are required. The application and SQLite are compiled into the binary. All 19 PM operations run natively in Rust, including PDF/Office text extraction and OKF export. No Python installation is required to build or run the application. Git records repository revision/dirty state when available; unavailable Git produces an explicit unversioned snapshot.

```sh
cargo build --manifest-path agent/Cargo.toml --locked
agent/target/debug/pm-agent --vault . tui
```

Browsing, searching and opening documents do not need an API key or model. F1 shows help; F2 switches directly to chat input. Edit project content in Obsidian or use `o` to open the selected document with the desktop's associated application. Use `r` to reload changes.

For requirements, topics or code identifiers, use the shared [read-only context query](../tools/README.md#read-only-context-query) in Chat or the CLI.

For system questions, use `pm-agent --vault . context "literal topic or ID"` or ask in Chat. Chat can delegate a remaining implementation question to an isolated worker and return a reusable draft Evidence record. Coding agents can use their own workers with the same [lookup, research packet and recording commands](../tools/README.md#document-first-system-research).

Use a dedicated project copy for actual work. The framework checkout contains no demonstration requirements, staffing or dates. Keep [Project](../00_Governance/Project.md) and [Settings](../00_Governance/Settings.md) authoritative; a conversation's language does not change the document language.

## Configure a model

```sh
mkdir -p .pm-agent
cp agent/config.example.toml .pm-agent/config.toml
```

Edit `.pm-agent/config.toml` locally. Select the provider profile, its actual model ID and endpoint. When upgrading an older configuration, remove its obsolete top-level `python` field; `pm --python` has also been retired. Model IDs are deliberately empty in the distributed configuration. Keys are read from named environment variables; do not put key values into the config, project documents or chat. Start the application from a shell that has those variables set.

| Profile | Default protocol | Endpoint convention | Verification status |
|---|---|---|---|
| OpenAI | Responses | `https://api.openai.com/v1` | Protocol fixture tested; live account/model pending |
| Ollama | Chat Completions | `http://127.0.0.1:11434/v1` | Protocol fixture tested; installed model pending |
| vLLM | Chat Completions | `http://127.0.0.1:8000/v1` | Protocol fixture tested; model/parser configuration pending |
| CLIProxyAPI | Chat Completions | configurable local gateway | Live `gemini-3.8-flash-high` route: streaming, tools, clarification/resume, draft chain and synthetic forecast tested; explicit text/call/result probe and service-reported usage observed on 2026-10-26 |
| OpenRouter | Chat Completions | `https://openrouter.ai/api/v1` | Protocol fixture tested; selected route/model pending |

The example local ports are editable configuration examples, not discovered services. Both adapters stream output and preserve function-call/result context. Responses uses local history and requests encrypted reasoning for stateless continuation. Compatible implementations that reject an optional Responses field should use their tested Chat Completions profile; there is no automatic protocol fallback. `tools = true` enables function declarations but does not certify a model's tool capability. Set it to false for text-only assistance.

To request a reasoning effort, add `reasoning_effort = "high"` to the chosen `[providers.NAME]` profile and use a value supported by its model and endpoint. The application sends it as `reasoning.effort` for Responses and as `reasoning_effort` for Chat Completions. Omit the setting to use the service default. New and resumed conversations use the current profile. An HTTP 400 or 422 with the setting enabled includes a reminder to check model and endpoint support.

```sh
agent/target/debug/pm-agent --vault . doctor
agent/target/debug/pm-agent --vault . chat --skill pm-prd "Review the supplied sources and ask about missing requirements."
```

[Explicit provider probes](Provider-Probes.md) are available through `probe` / `probe --last` in the CLI and `/probe` / `/probe last` in Chat. They test completed SSE text, one synthetic function call and a tool-result receipt, with service-reported usage. An explicit run sends at most three synthetic requests and may incur service charges; saved observations are private and bound to the selected configuration.

Interactive execution has no request-count or step-count cap. Work continues until the Agent completes, needs clarification or approval, encounters an error, or the user stops it. Esc in the Chat composer while following the latest output cancels execution; in scroll mode it returns to the bottom. Ctrl+C clears the composer. CLI Chat uses Ctrl+C to cancel. Legacy `max_steps` and `session_limits.max_requests` settings are accepted but ignored. [Session usage](Session-Limits.md) remains available through `/budget` or CLI `budget --session ID`. An explicitly configured reported-token guard still applies; it is disabled by default and never estimates missing usage.

`doctor` checks local configuration, key presence and required Chat guidance for the selected stage (`--stage workflow` by default). It reports the resolved Vault/configuration paths and independent missing-file or Skill-reference failures. It does not write runtime state, spawn MCP or send model requests. See [Chat troubleshooting](Troubleshooting.md) for older Vaults and expanded error details. Endpoint authentication, route availability, model quality, tool support and usage accounting still require live acceptance tests. HTTPS is required for remote endpoints; HTTP is allowed on loopback.

## Choose the default Chat response language

Set the top-level `response_language = "zh-TW"` in `.pm-agent/config.toml` (before any TOML section) to default new TUI and CLI Chat replies to Traditional Chinese. Other language tags such as `en` and `ja-JP` are accepted. Omission keeps automatic replies following the user's preferred language; older configurations remain valid.

In TUI Chat, use `/language` to inspect the current selection, or type `/language ` and select a suggested language with arrows and Tab/Enter. `/language TAG` accepts other language tags; `/language auto` returns to automatic replies. Select before sending the first message, or use `/new` first. This selection applies to subsequent new sessions until the TUI exits; edit the configuration for a persistent default. Local language selection sends no model request.

New sessions save the selected language and include its instruction in the initial system prompt for either provider protocol. Resumed sessions retain that selection even after the configuration changes; legacy sessions without it retain automatic replies. The language is a default: an explicit request in the conversation can ask for another reply language. Project documents still follow `document_language`, operational records remain English, and original quotations and identifiers are preserved.

## Ordinary Chat

Start with a normal question or describe the work. No special checklist syntax is interpreted. The model may keep an advisory plan across turns. Only your instructions can change scope or acceptance criteria. Review saved receipts to verify actual effects.

The [Chat tool contract](Architecture-Decisions/Chat-Tool-Contract.md) defines seven built-ins and the boundary for configured MCP tools. Use F12 for pending questions. Use F8 to cycle through options and back to free text. Ctrl-D defers, Ctrl-U marks withdrawal and Ctrl-S submits. The editor preserves literal numbers and slash-prefixed text. Only the CLI `chat --session ID --answer QUESTION-ID "TEXT"` interprets a valid choice number, `/defer` or `/decline` as a shortcut. Prefix a literal CLI answer with `/text ` to bypass shortcuts. A captured answer stays in session evidence. Review the proposed conclusion, exact answers and open remainder before approving publication. Denial leaves the question open. Ask for a revised proposal using the saved reply. Publication does not apply edits automatically.

Use the generated Question ID or path shown by Chat when answering. Local form keys cannot identify a pending request. A decision must use the full answered question as scope and repeat the answer or selected description verbatim. The saved conclusion retains the complete choice. Rephrase or expand only through a new clarification. For one PBI, answer with `/expected-days 3` as the answer text. The alternative form `3 expected days` accepts an optional comma followed by `QA unknown`, `range unknown` or `QA and range unknown`. The exact PBI revision is pinned. Publication retains the precise question, including exclusions, and the original answer. A subset estimate never establishes whole-package effort. This records expected effort only and leaves the plan, range, QA and sibling estimates unchanged.

An advisory plan has a 64 KiB serialized limit. Oversized saved checklists are omitted from model context and can be replaced without clearing instructions. Controlled drafts and PBIs must omit `workflow_status`. Removing an obsolete draft marker alone preserves the design version and records a metadata repair without a semantic verdict. Continue to use governed procedures for actual state transitions.

Older saved sessions and explicit CLI Goals retain their original execution contract, including restrictions, receipts and recovery commands. Use a separate session for new Chat. Do not edit stored operations or copy permissions between sessions.

## Use the terminal workbench

| Control | Action |
|---|---|
| F2 / click mode label | Switch Browse and Agent Chat, preserving drafts and reading state |
| F11 / click Recovery | Open local backup/check/restore with reviewed writes and optional saved sessions |
| Alt+1–9 / Alt+0 | Select the first nine categories / open all eleven categories |
| Alt+Left / Alt+Right | Previous / next category |
| Enter in document list / Esc in document | Focus document / return to the list |
| F3 / F4 / F6 | Collapse list / maximize document / toggle emoji |
| Wheel / scrollbar drag | Scroll the pointed pane or its rendered content |
| Right-click / L / P | Context actions / document links / properties |
| O / R in Browse | Open original / refresh documents |
| E / N in Browse | Edit supported project fields / create a PBI, risk or decision |
| F5 / Planning in Browse | Interactive iteration, capacity and planning-signal views |
| F7 / Delivery in Browse | Change, UAT, release and benefit records, evidence checks and editors |
| F8 / Impact and compare in context menu | Recorded downstream chains and explicit baseline/source differences |
| F9 / Questions in context menu | Question scopes, affected records, response provenance and resolution checks |
| Enter in Chat | Insert an open completion candidate, otherwise send the draft when idle |
| / or $ at the start of input | Filter command or project Skill suggestions; Up/Down, Tab/Enter or click selects |
| Up/Down at the first/last input line | Recall submitted input / restore the unfinished draft |
| Ctrl+T / click a detail heading | Expand/collapse all execution details / one entry |
| Alt+Enter / supported Shift+Enter / Ctrl+J | Insert a newline; multiline paste never sends |
| Ctrl+W in Chat | Delete the whitespace-delimited word before the cursor |
| Ctrl+V in Chat | Paste a clipboard image as a pending attachment, or insert clipboard text |
| `/attach PATH` in Chat | Load a local PNG or JPEG as a pending attachment |
| Ctrl+X / click an attachment | Remove the last pending image / the clicked image |
| Click / scroll Chat transcript | Read or expand details while the composer stays ready for typing |
| Left-drag and release in Chat transcript | Highlight rendered text and copy it to the system clipboard |
| Page Up / wheel up in the conversation | Scroll back and pause following |
| Page Down / wheel down / scrollbar | Resume following upon reaching the bottom |
| Back to bottom / Esc while reading older output | Latest output, resume following, retain the active Agent request |
| Esc in composer while following | Request cancellation when running; retain the draft |
| Ctrl+C in Chat | Clear text and pending attachments; do not cancel or exit |
| /exit or /quit in Chat / Ctrl+D in an empty composer | Exit; active work stops and records its outcome first |
| Ctrl+Q / q in Browse | Exit when idle |
| F1 | Show help |

The transcript and composer are borderless; the input has a gray background and supports multiple lines, cursor movement and Unicode grapheme deletion. The browser and conversation render Markdown. Ordinary replies remain fully visible. Tool activity, service-provided thinking summaries and notices start collapsed, showing at most three terminal rows including the heading. Thinking previews follow the latest public summary; other previews show the first details and an ellipsis when shortened. Click a heading or use Ctrl+T to expand them.

Built-in tools have action-specific titles, result previews and readable expanded fields instead of raw argument/result JSON. Searches show document names and returned counts; reaching the 60-result limit is explicitly marked as an unknown total. Source listings show pagination and do not imply that file contents were read. Expanded reads render document Markdown while preserving literal file paths in metadata. Draft saves remain subject to human semantic review. PM subcommands and local `/pm` operations show their reports and results; external tools use a generic field layout that retains approval arguments. Complete original model calls/results remain in saved session history; bounded displays indicate shortened details.

Chat follows the latest output by default. Scrolling back with Page Up, the wheel or the scrollbar pauses following and shows a centered `Back to bottom · Esc` hint below the conversation. Incoming output preserves the reading position. Esc, clicking the hint or scrolling to the bottom resumes following without cancelling the Agent. Ordinary transcript clicks preserve the current following state and the input draft.

A separate progress row above the composer stays visible while browsing earlier messages. It shows the actual runtime phase or current tool action, an animated activity marker, elapsed seconds and the cancellation hint when space allows and Esc can cancel directly. The cancellation hint is hidden in scroll mode. Animation continues during service/tool waits and stops for approval, clarification and terminal outcomes. Cancellation remains “waiting for the operation outcome” until the result is known; uncertain outcomes require reconciliation. Progress uses local events without extra model requests, inferred intent or completion percentages. Fixed UI labels follow the existing English interface; the Chat response-language setting continues to control model replies. The bottom status line shows the model, state, short session ID and service-reported input usage; click it or use `/status` for full details. Missing usage remains unavailable, with no estimates or inferred percentages.

See the [interaction contract](Interaction.md) for focus priority, terminal compatibility, link handling and cancellation semantics.

In Chat, enter `/attach PATH` to load a PNG or JPEG, then type what the model should analyze and press Enter. From the CLI, repeat `--image PATH` to include multiple images. Relative paths start at the Vault root. Use a provider and model that accept image inputs. Submitted images become hash-checked source assets that persist with the session and can be reviewed in Materials. [Image attachments](Interaction.md#image-attachments)

```sh
pm-agent --vault /path/to/vault chat --image "Screenshots/Sign-in screen.png" "Describe the user flow visible in this screenshot."
```

F8 or the document context menu opens [Impact and Compare](Inspection.md). Follow recorded reference chains, explicitly select a baseline to compare, or compare repository evidence against the latest synchronized snapshot. **4 Change review** compares the active document with an approved baseline and shows pinned evidence, affected requirements, PBIs and tests. Changes clear stale results and R revalidates. Use `change-review compare` and `change-review record` to select captured versions and save a report with operator-supplied semantic findings. [Version-pinned change review](Inspection.md#version-pinned-change-review)

[Automatic refresh](Automatic-Refresh.md) detects local knowledge edits every two seconds without a model call. Browse, Planning and Delivery update while retaining selection and drafts. Changed inputs invalidate an open form's preview; unreadable files show an error and retry automatically. Historical reports are not regenerated.

[Structured editing](Editing.md) covers staffing, iterations, forecast dates, PBIs, risks and draft decisions. Ctrl+S first validates and previews changes; a separate Ctrl+S saves the reviewed result. Missing values remain unknown. Status changes require the existing evidence contracts, and stale documents or changed preview inputs are rejected.

F10 or the document context menu opens the [Materials workbench](Materials.md) for original-file checks, extracted previews, evidence locators and review history. Enter/R checks the selection; 1/2/3/4 switches Overview/Text/Evidence/Reviews; O rechecks and opens the original; N opens the selected note. V starts a [version-bound human review](Material-Reviews.md); E edits a review draft. Recorded outcomes retain their history and require a new linked correction.

Use `consolidate list` to review duplicate or superseded notes. Preview the draft summary and affected references before applying a version-pinned review. [Consolidation commands](Automatic-Refresh.md#reviewing-duplicate-and-superseded-knowledge)

Views include BRD, PRD/REQ, domain knowledge, systems, questions, people/schedules, backlog, progress/risks, verification and Agent runs. They show real Markdown records and metadata. Requirement views recognize document types even outside conventional subfolders. Templates appear in All, not project-specific views. Empty views remain empty; no progress, people or risk scores are synthesized for presentation.

The planning view filters PBIs by iteration and shows supplied allocations, capacity and demand. M proposes one PBI move. S compares saved batch simulations and opens the selected alternative for review and application. Use `scenario compare` to create the simulations. P, I and A open allocation, iteration and forecast-date editors. [Planning view and scenario commands](Planning-View.md#compare-planning-scenarios)

The [delivery views](Delivery-Workflows.md) show current workflow checks and missing inputs. N creates a draft in the selected workflow; E edits it through the same review/save controls. UAT uses approved requirement versions and actual tests, release requires matching UAT and operational evidence, and benefit measurements preserve supplied baselines and observation windows. Recorded outcomes remain historical; these screens do not approve or deploy automatically.

**Benefit dates.** The project has no configured business time zone for date-only observation windows. The editor compares release and measurement as instants. For calendar checks it uses the offset supplied in `measured_at`, including when converting the release date. Enter the offset used for the observation window. For a window ending October 5, `2026-10-05T00:30:00+08:00` meets the end date while `2026-10-04T16:30:00Z` falls on October 4. They represent the same instant. A project-wide calendar rule remains unspecified.

| Command | Purpose |
|---|---|
| `/skills`, `/skills clear` | Select project Skills / clear additional selections |
| `/probe [PROFILE]`, `/probe last [PROFILE]` | Explicit synthetic provider check / local observation replay; leaves the current Agent session unchanged |
| `/language [TAG or auto]` | Inspect or select the reply language for new sessions in this TUI |
| `/status` | Full session, active selection and service-reported usage details |
| `/budget` | Current operator limits and cumulative session observations; local query without a model request |
| `/search text` | Search current authored notes by literal text. Use `--scope history` or `--scope runs` for history, `--context` and `--type` to narrow results, and `--offset` / `--limit` to page. `/search` clears the filter. [Catalog and CLI examples](Automatic-Refresh.md#searching-a-large-vault) |
| `/pm plan` | Recalculate a staffing forecast from recorded inputs |
| `/pm validate`, `/pm coverage`, `/pm status` | Generate and display actual PM reports |
| `/pm delivery` | Read current delivery records and missing gate inputs without writing a report |
| `/pm inspect ID` | Read downstream reference chains; add `--baseline BASE-ID` or `--source` for an explicit comparison |
| `/pm questions` | Read recorded question scopes and current blockers without a report or model |
| `/pm materials [SRC-ID]` | Read the material catalog or explicitly inspect original/extraction/evidence without a model |
| `/answer QUESTION-ID TEXT` | Associate actual input with one open question; resume its originating session first |
| `/questionnaire export PATH`, `/questionnaire import PATH` | Edit the current clarification round as Markdown and review the answers in Chat. [Questionnaire workflow](Clarification.md#edit-a-markdown-questionnaire) |
| `/session` or `/sessions` | List saved conversations with full IDs and UTC update times |
| `/resume [ID]` | Choose a saved conversation or load it directly by ID |
| `/delete-session ID` | Review deletion of a saved conversation. [Keyboard, mouse and shell commands](Interaction.md#saved-chat-sessions) |
| `/force-withdraw-question PATH` | Review forced withdrawal of one blocking question. [Question recovery](Clarification.md#force-withdraw-a-blocking-question) |
| `/rewind` | Select an earlier user message, edit it and start a conversation branch |
| `/continue` | Explicitly continue a failed, cancelled, completed or limit-paused turn; current limits are checked again |
| `/steer TEXT` | Send a text correction to the active Chat turn |
| `/approve`, `/deny` | Legacy aliases for allowing once / denying and stopping the pending response |
| `/discard-pending` | Clear undispatched tools and stale previews before planning again |
| `/reconcile actual outcome` | Record what happened to an interrupted operation without repeating it |
| `/new` | Start a separate session, retaining the previous one |
| `/exit`, `/quit` | Exit Chat, waiting for active work to stop and record its outcome |

Select [project Skills](Skills.md) with a leading `$skill` or the CLI `--skill` option. New Chat sessions have no workflow stage.

## Built-in project operations

Every PM operation uses the compiled Rust implementation. There is no Python dispatch, embedded Python toolkit or interpreter configuration.

| Capability | Commands |
|---|---|
| Analysis sources | `ingest`, `materials`, `repo-add`, `sync`, `evidence` |
| Planning and governance | `plan`, `validate`, `coverage`, `status`, `delivery`, `questions`, `inspect`, `impact`, `baseline`, `fingerprint`, `settings`, `prepare` |
| Knowledge exchange | `okf-export`, `okf-check` |

The original implementation now lives only in `tests/legacy` as an independent regression oracle. Python is a development-test dependency, documented in [test setup](../tests/README.md); the binary does not embed or invoke those files.

`/pm plan` and CLI `pm plan` calculate and write the forecast in Rust, without Python or a model. The result includes structured capacity and item data alongside the Markdown report. It uses the existing three-point estimates, remaining availability, cross-project FTE checks, dependency rules and explicit unknown values. An invalid planning input writes a blocked report. An unavailable or invalid language catalog leaves the prior report intact and returns an error; it never silently publishes an English fallback.

Native coverage requires current requirement version/hash tokens, execution metadata and evidence. Simulations never qualify; a later failed result supersedes an earlier pass, and a simultaneous nonpassing result wins conservatively. Baseline capture reserves a new ID, copies exact bytes and publishes its manifest last; interrupted incomplete candidates cannot qualify for approval. Approval remains a separate recorded decision matching the manifest hash. Native fingerprints preserve the legacy sorted-JSON hash and flat Properties interpretation, including Unicode, float precision and workflow annotation exclusions, so old baselines remain readable.

Native `validate` writes an English quality report and returns structured findings with severity, code, path and explanation. It checks language settings, links, terminology, document/delivery state, traceability, readiness records, current source hashes, snapshot integrity, approved baselines and the local OKF authoring profile. Completed feature/migration work must cite passing test runs for its pinned requirement versions; unrelated passing runs do not satisfy acceptance. Malformed records are reported while independent checks continue. Return code 1 indicates errors, or warnings with `--strict`; 2 indicates an operation could not complete. Validation never invents missing evidence, approves work or proves semantic completeness. Source files are hashed as a stream; linked files and paths outside registered source roots are rejected.

In Markdown tables, escape the Wiki link alias separator as `\|`. In note bodies, `validate` and `okf-export` resolve same-note headings and blocks, file-relative links, and unique shortened Vault paths. OKF export uses the heading path to distinguish nested sections with the same title. Validation checks block identifiers at their definitions, and both commands preserve link examples in code and comments. YAML frontmatter may use LF or CRLF line endings, an initial UTF-8 BOM, and trailing comments on Properties.

Native source ingestion preserves original bytes and generates project-language wrappers. PDF pages, slide numbers and document text remain linked to the original; encryption, malformed input and extraction failures remain visible. Snapshot synchronization reads only registered roots, preserves OpenWiki Claims files without claiming official validation, and verifies immutable snapshot hashes before reuse or evidence capture. Language catalogs remain in the project's `tools/locales` directory and are checked against the compiled English key/placeholder contract.

In new Chat use `search` with source scope and `read` with the returned locator. The legacy read-only Agent tool `list_source_files` lists registered IDs, then actual original/extraction or captured Wiki/code paths with hashes. It supports bounded pages, path prefixes and explicit snapshot versions; it never reads a live repository or grants content-review status. Follow returned paths with `read_document` before making claims. Named application guides are also readable; application code, configuration and arbitrary sibling files remain outside knowledge scope. See [source discovery](../tools/README.md#agent-source-discovery).

OKF export stages a fresh v0.3 bundle and validates it before publication. Regenerating the index retains the working index's bundle metadata and declares `okf_version: "0.3"`. Raw Markdown attachments keep exact bytes with a `.txt` suffix, and the exporter remaps known path fields that point to those files. Native Skills become typed knowledge concepts. `okf-check` skips dot-paths and symlinks and warns about ordinary Markdown without a concept type. `validate` applies the Vault's stricter authoring and traceability rules.

The exact Vault-relative path `agent/AGENTS.md` is exempt from authoring-format checks because it contains application contributor instructions. Other application guides and the root Vault `AGENTS.md` remain subject to the authoring profile. Export preserves the exempt file byte-for-byte as `agent/AGENTS.md.txt`; every Markdown file in the resulting bundle is still validated.

```sh
agent/target/debug/pm-agent --vault . pm validate
agent/target/debug/pm-agent --vault . pm repo-add --id service --path /absolute/repository --wiki openwiki --code-root src
agent/target/debug/pm-agent --vault . pm sync --repo service
agent/target/debug/pm-agent --vault . pm ingest /absolute/material.pdf
```

Supported operations: settings, ingestion, repository registration/snapshot, evidence capture, work packets, validation, coverage, planning, status, impact, fingerprint, immutable baseline candidates and OKF export/check. See [the tool manual](../tools/README.md) for their contracts. PDF and Office text extraction are compiled into the binary. Images and incomplete PDF/slide extraction retain the original and require reviewed descriptions; this version does not claim full visual understanding or OCR.

The Agent can create reversible reports, work packets, evidence and baseline candidates, refresh registered repositories, and ingest existing workspace assets without another authorization prompt. Adding external material/repository scopes, changing the document language, exporting outside the workspace and invoking MCP tools requires a user tool-permission decision unless an explicit reusable permission already matches. A baseline candidate is never an approval.

O/M/P effort, availability and dates must be supplied. Unknown capacity is not zero. Imported Wiki descriptions, static code observations, actual test results and requested future behavior remain distinct evidence. A source hash check establishes version identity, not semantic correctness.

## Tool approval choices

In ordinary Chat, permission applies once to the exact pending operation. Choose Allow once or Deny and stop. The additional reusable choices below apply to older sessions.

When a legacy tool needs permission, Chat replaces the text composer with an approval picker showing the action, reason, arguments preview and reusable scope. The unsent text, cursor and image attachments are retained. Use Up/Down or 1–4 to select, then Enter to confirm; clicking an option also confirms it. Page Up/Down and Ctrl+T remain available for reading the full request in the transcript, and F2 can temporarily return to Browse.

1. **Allow once** authorizes only the current call.
2. **Allow for this conversation** authorizes later calls to this tool, including different arguments, in the same saved conversation. The permission survives resuming that conversation; `/new` starts without those conversation permissions.
3. **Always allow (global settings)** saves the same tool scope for future conversations and Vaults.
4. **Deny and stop** records the denial, cancels the remaining pending calls in that response and stops without another model request. Esc selects this action immediately, including while reading older output.

Reusable PM permissions bind to one operation, its argument schema and its permission revision. Adding another PM command preserves an existing grant. When an operation changes what a grant authorizes, increment its permission revision in `src/pm_command.rs` so the next call requests a new decision. Existing grants for the four original reviewed operations retain their saved identities. MCP permissions are specific to the configured server, original tool and parameter schema. A changed server configuration or schema requires a new decision. Changes made while a decision is pending reopen the picker for review before a permission can be saved. Normal tool-schema checks, clarification gates, source review, draft restrictions and interrupted-call reconciliation still apply. Tool execution permission is separate from project approval.

Global permissions are stored in `$XDG_CONFIG_HOME/pm-agent/config.toml`, or `~/.config/pm-agent/config.toml` when XDG_CONFIG_HOME is unset. `PM_AGENT_GLOBAL_CONFIG` can select a different absolute file path. This user file is separate from the Vault's provider configuration and stores tool identities and binding hashes, without credentials or tool arguments. Remove a saved entry, or set `tool_approvals = []`, to revoke global permission. Global permission changes take effect on subsequent calls; isolated evaluations do not use or save global permissions. A failed settings write leaves the call pending so another choice can be made.

Legacy `/approve` and CLI `chat --approve` allow once. `/deny` and CLI `chat --session ID --deny` stop the response; denial works using saved local state even if provider configuration is unavailable. Restoring a waiting session reopens the picker.

## Save or preview a draft in Chat

Chat saves authorized BRD, PRD, requirement, PBI, test case and delivery plan drafts after native evidence checks and an isolated supporting review. This includes changes based on published decisions. Drafts confer no approval, sprint assignment or execution result. Selected decision drafts, estimate risk updates, narrative capacity transcription and source renewal retain their own confirmation steps.

Adding, moving or clearing a Sprint assignment always requires a confirmed preview. Editing other content with the same assignment still requires an eligible work item.

Use `chat --preview-drafts "Draft the requirements"` or start the task with `[preview-drafts]` in the terminal to require confirmation for each write. For an active Goal this choice applies to all follow-ups and resumptions until you clear the Goal or start a new task after completion. During a model-created delegation, a new ordinary prompt suspends the parent for read-only discussion. Outside a Goal or delegation, a new ordinary prompt starts a separate task. Confirming or discarding one preview never approves the next write. For a single proposal the author can request a preview with `preview: true` on `write_draft`. Review the proposed changes, cited evidence and open questions in the transcript, then choose **Apply reviewed draft** or **Discard and stop**. The CLI prints the same preview and its ID. Reopen it with `chat --session ID`, apply it with `chat --session ID --apply-draft PREVIEW_ID`, or discard it with `chat --session ID --deny`. Changes to the target, evidence or applicable baseline require a fresh preview. [Terminal draft review](Interaction.md#draft-review)

## Stream Chat execution events

Use `chat --json` to consume execution events as newline-delimited JSON on stdout. Each line includes `schema_version` (currently `2`), `type`, `session_id`, `turn_id`, and `sequence`. Read `schema_version` from the first line before decoding the event payloads. Every line in an invocation uses the same version. A turn identifies one CLI invocation. Resuming keeps the session ID and starts a new turn with sequence `1`. A startup failure before the application loads or creates a session uses a null session ID. Command-line parsing errors appear on stderr.

```sh
pm-agent --vault /path/to/vault chat --json --skill pm-prd "Review the supplied scope."
pm-agent --vault /path/to/vault chat --json --session SESSION_ID
```

| Event | Fields beyond the common envelope |
|---|---|
| `turn.started` | `stage` when the session is available |
| `turn.state_changed` | `status` when the runtime starts or records its outcome |
| `turn.progress` | `phase` and a human-readable `message` |
| `turn.steering` | `state` and a saved correction receipt, a deferred correction ID, or a rejection reason |
| `context.compacted` | `archived_items`, `retained_items`, `archive_sha256`, `reference_count`, `previous_bytes`, and `compacted_bytes` when the local checkpoint is created or extended |
| `assistant.text.delta` | `text`, in stream order |
| `assistant.text.replace` | Replace the last `previous_bytes` UTF-8 bytes of assistant text with `text` when a completed Responses message corrects the stream. |
| `usage.updated` | `usage` with service-reported token counts, or null when unavailable |
| `tool.updated` | Provider `call_id`, local `execution_id` when available, `tool`, `state`, native PM `exit_code` when available, and `artifacts`. Use `execution_id` to distinguish repeated Provider call IDs. A `stopped` tool includes the execution `status`. A `superseded` tool was withdrawn before dispatch. |
| `turn.finished` | Optional `turn_result`, `task`, `continuation` and `clarification_receipts` for current session decisions, `status`, `run`, `pending`, `artifacts`, `diagnostic`, and the saved `goal` report when present |

For Responses, terminal assistant text determines the saved answer. Explicit final answers take precedence over unlabelled messages. Commentary remains visible in history and does not count as a final answer. When the provider omits all terminal text parts, the streamed text remains the fallback. Matching item and content indexes allow appending a missing suffix or later parts. Missing coordinates use the available fields and an exact prefix match. Conflicting text or ordering produces a replacement for the current request, shown as a labelled correction on append-only displays.

Use `turn.finished.status` to branch on `completed`, `failed`, `cancelled`, `limit_reached`, `waiting_clarification`, `waiting_approval`, `waiting_draft_review`, or `needs_reconciliation`. The pending object identifies the question paths, tool call, or exact draft preview for the associated pause. Reopening a saved clarification, approval, draft review, or reconciliation pause with a bare `--session ID` in JSON mode shows the saved state locally. Supply the corresponding `--answer`, `--approve`, `--apply-draft`, or `--reconcile` option to continue.

`run` is the path of the available session Run. Artifact entries carry `kind`, a Vault-relative `path`, and the SHA-256 reported by the tool when available. They include saved drafts, question records, reports, work packets, and baseline manifests. A `result_recorded` tool event can carry a failing command exit code. The CLI exits `1` for invocation errors and `2` for a failed, interrupted, limited, or unreconciled execution. Completed runs and ordinary pauses exit `0`. Explicit denial and completed discard actions also exit `0` with status `cancelled`.

### Inspect the current task

**Legacy sessions and explicit Goals only.** The task, selected revision, delivery order and continuation diagnostics through the next three subsections describe saved pre-contract work.

Use `goal status --session ID --json` offline or `/goal` in Chat. Schema 2 also includes optional fields on `turn.finished`. Keep using the existing execution status and pending item for recovery.

| Field | Meaning |
| --- | --- |
| `turn_result` | `reply`, `empty`, `refused`, `error`, `interrupted`, `paused` or `tool_completed` for a selected write ending without a model reply. A legacy session can lack an operation boundary. |
| `task` | The current `id`, `kind`, operator `objective`, `state` and draft evidence. Treat this output as sensitive because it includes the original request. |
| `task.state` | `active`, `waiting_for_answer`, `waiting_for_confirmation`, `blocked`, `suspended`, `recoverable`, `model_assessed` or `done`. A recoverable operation can still require manual reconciliation. |
| `task.artifacts` | Per-path evidence. `pending` has no verified save, `saved` matches a native receipt, `stale` has lost its match, and `reflected` requires the reviewed applied unit for the selected decision at the current hash. Formal approval is outside these states. |

Ask for the work in ordinary language. For example, “Prepare the business requirements for receipt printing, then draft the product requirements.” In interactive Chat the author can call `create_task` to bind the full request to its Chat ID and list required draft kinds. An ordinary question can end with a reply alone. A Chat projection without a delegated plan can still show saves.

The author can revise and reorder execution steps with `update_task`. These steps and a proposed state cannot change the objective, remove required outcomes, certify a save or approve anything. A new message during a delegation takes priority and suspends automatic continuation. Use `/continue` to resume, `/answer` for a specific Question, or a separate session for independent work. The CLI equivalent of Continue is `pm-agent chat --session ID`. Handle pending previews, uncertain writes and approvals first.

A final reply can trigger another budgeted request when delegated work remains. The runtime checks the same task, action, current draft hashes, adoption and coverage. Changes to prose alone cannot renew the automatic attempt. If progress stalls, inspect the task before continuing. With no declared draft kinds, a completion proposal yields `model_assessed`. The original objective remains available through Continue. Inspect the reply and receipts before relying on it. Only observable deliverables can earn native verification. Repeated reads with identical results and rewritten checklists cannot keep the turn running. A change to Done or Blocked allows a final explanation.

A `goal` keeps its exact scope across messages until it completes or you explicitly clear it. Clear it or start a separate session for unrelated work. Only the requested current draft receipts, any required validation and the existing clarification checks can complete it. A `decision_draft` identifies a single selection across preview, reopen and confirmation. A saved draft can still need adoption. Use `/decision-draft` for a fresh selection. Continue preserves an unfinished [selected operation](#prepare-a-selected-draft) across author replies and request failures. A confirmed save or explicit cancellation ends this retry path. The publication and review history remain available through the existing receipts.

If a published Question or its evidence changes, check the original Question, answer and cited sources. A stale receipt keeps a Goal open for the affected paths. It cannot authorize a revision or prove adoption. Older sessions can recover those paths from an exact copy of the published Question or its matching section in the verified conclusion. If no verified copy or scope survives, restore the original records before relying on the decision.

A decision can name different targets by path and ID. Publication records each ID’s path, and every affected draft must account for that decision before its Goal can complete. A legacy Question that identifies a draft only by ID can select the unique current file with that ID, even after a move. A different ID is refused. This lookup establishes neither the original path nor adoption. A publication with a draft snapshot stays bound to its original path and ID. Restore a moved draft there before selecting it.

#### Continue a workflow across a draft revision

With a requested draft order, Continue checks for a published decision affecting a reviewed draft from this task before the next author request. With open questions, use `/continue-independent` (CLI `--independent`). The runtime selects one verified revision in requested order through the first missing kind. It keeps unrelated questions open. A text-only first reply can trigger one budgeted retry when preparation is complete. Check `turn_result`, `task.readiness` and `continuation.decision_draft` for progress. A preview still needs explicit confirmation. Continue after verified adoption to resume the original workflow. Publication confirmation alone makes no model request. After Continue and a reply, even a proposed blocker cannot hide an eligible pending adoption. A saved draft of the same kind cannot satisfy another pending target. The runtime can select an absent target if the task owns its pre-publication Question and has a delegation or earlier draft saves. This still requires preview confirmation. Unlinked work needs explicit selection.

When the current Chat saved a reviewed draft and subsequently published a decision for that revision, selecting **revise** links the single operation to the original task. The selected task exposes `parent_id`. Its instructions, tools, evidence and confirmation remain limited to that one Question and target. For an independent revision use `revise-only` in the typed command. A first write links to the parent only when its own native Question creation receipt precedes publication in that task.

After confirming the preview, check for `adopted`. A runtime-scheduled adoption can resume its delegated parent automatically. For manual continuation use `/continue` or `pm-agent chat --session ID --json` to resume the original task with the same ID, objective and Skills. The application verifies the selection, execution, current file and applied decision again. If the save lacks an applied unit, reselect the revision for review. After denial, select again or enter a new request. Continue cannot confirm a preview.

The compatibility checklist accepts a final line listing requested draft kinds. For example, enter

```text
$pm-workflow Draft the receipt printing changes from the supplied brief.
Deliverables: BRD -> PRD -> REQ/PBI/TC -> plan
```

List only the requested kinds. `task.workflow` shows the active Skills, requested kinds, verified kinds and first missing kind in that order. The application checks local save and review evidence, current dependencies, validation errors and open questions. A final line such as `BRD -> PRD` also suggests an order. The explicit `Deliverables:` form retains automatic evidence-based completion. A delegated plan also needs a completion proposal. An explicit `Deliverables: TC` checklist keeps its original task ID and completion rule. During the initial request, `create_task` can bind nonempty `coverage_pbis` once with exactly `["testcase"]` as outcomes. Continue cannot replace those pins. For tests of existing PBIs, the author lists every read-only owner in `create_task.coverage_pbis`, for example `["PBI-A","PBI-B"]`. The runtime pins each unique ID, path and hash. `uncovered` includes missing criteria even when an owner has no case. Task-authored PBIs also count. Existing inputs stay read-only. A checklist update cannot change the targets.

Inspect `task.workflow.coverage_pbis` against the request. `verified` applies to the declared set. The overall state remains `model_assessed` even with full coverage of model-selected inputs. Changed targets appear in `stale_pbis`. Case owners missing from both the pins and task saves appear in `unbound_pbis`, including on older sessions. Either condition prevents TC verification. Other Vault findings and unrelated Questions can remain open. Use an exact-path Goal for a specified set of files. Draft completion confers no approval, coverage or delivery commitment.

The runtime stores the accepted Chat input index with the session and links resumed operations to it in the existing selection archive. It reads the original input from append-only history even after compaction. Old sessions without that index retain any explicit Goal or selection and acquire no inferred objective. The provider receives current task data separately from historical messages. When repeating a Chat objective would exceed the instruction limit, the runtime verifies the complete input in the outgoing messages and points to its position. If compaction removed the input and the objective cannot fit in the instructions, Chat stops before contacting the provider. Start a new session with a shorter objective. Local status retains the original text and task ID. Task data never grants tools, approval or permission to publish, and publication does not start a new task automatically.

### What Chat saved

A completed turn can be an ordinary conversational reply. If Chat says it updated a delivery plan, check the **Draft saved** line for that exact plan. A save records draft bytes only. The separate goal, clarification, approval and acceptance checks still apply.

Schema 2 adds optional `turn.finished.continuation`. Older sessions without an operation boundary and preflight errors can omit it. Existing statuses and exit codes still control recovery.

- `outcome` describes the response or pause. A `reply` can stand alone. `waiting_for_user` indicates an unanswered question in the current round. `clarification_pending` covers other clarification gates, including held decisions. Consult `pending` and `clarification_receipts` for scope. Other outcomes are `no_output`, `refused`, `failed` and `paused`. Empty Responses answers still require manual continuation.
- `saved_drafts` lists only completed `write_draft` saves from this operation whose current bytes match the receipt. Match the exact `path`, record `kind`, `sha256` and local `execution_id`. A question or failure can coexist with a save. A preview, Run, report or different draft cannot prove that a plan changed. Use `artifacts` for other tool outputs.
- Optional `review_published_targets` lists each `question_id` and pending target `path` from the latest publication when continuing after confirmation yields a reply with no verified draft save. A new user message ends this association. Earlier receipts remain visible in `clarification_receipts`. Review that target against the pinned decision in `clarification_receipts` before choosing whether to continue. Publication is already complete for this scope, even if the reply asks to publish again. Pending adoption can mean the target is absent or that application of the decision has yet to be verified.
- Inspecting a pause rechecks those files locally. Applying a pending tool retains the operation. For a legacy preview without a known boundary, Chat can attribute the pending draft by its verified local execution ID. It omits the projection when that identity is unavailable. A fresh message or manual continuation without pending tools starts a new one, even in the same session.

### First drafts with a deferred question

In delivery-focused Chat, use `--independent` or `/continue-independent` after reviewing a clarification round. A published decision and an explicitly deferred question can cover the same two future record paths, `04_Requirements/BRD-*.md` and `09_Operations/PLAN-*.md`. Pin both questions at their current hashes and the original evidence. Use the filename stem as the record ID. Save the supported BRD first. The conditional `delivery_plan` with `advisory_only: true` must pin that exact reviewed BRD as its only parent.

Give each deferred decision its own line with a local Markdown link to the held Question. Separate supported facts from what remains unknown. A supported rehearsal does not authorize live data, production access, staffing or delivery. The question stays open. A bare JSON session read only reports the pause.

## Correct a running Chat turn

In the TUI, send `/steer TEXT` while Chat is working. In a CLI integration, start `chat --json --steer-stdin`, read the `turn_id` from `turn.started`, and send one newline-terminated JSON object on that process's stdin:

```json
{"turn_id":"CURRENT_TURN_ID","text":"Review the scope before proposing a draft."}
```

Corrections accept up to 16 KiB of text and one outstanding submission at a time. A stale turn ID or malformed frame produces `turn.steering` with state `rejected`. State `applied` identifies the correction by ID and SHA256 and lists any superseded calls or preview. The correction text stays in local session history. Deferred corrections keep their original turn ID in the receipt even when applied during a later invocation.

In version 2, the applied receipt uses the event's `session_id` and `receipt.history_index` as its local locator. The index is the zero-based position of the correction in the saved session's `history` array. Version 1 supplied a Vault-relative path in `receipt.source`. Existing saved sessions can still contain that field.

The runtime stops obsolete model work, withdraws undispatched calls and superseded previews, and retains recorded tool results. A tool whose outcome is unknown pauses for reconciliation. The `deferred` event and the saved pause's `pending.deferred_correction_id` identify the saved correction. Continue with `--reconcile` or `/reconcile` using the observed outcome. Existing clarification, approval, draft review and session limits still apply. [Terminal controls](Interaction.md#correct-a-running-turn)

## What reaches each author request

Ordinary Chat includes governance, selected Skills, original user instructions and steering, the latest optional plan, bounded conversation history and the current tool contracts. A final response ends the turn. The following additional projections apply to legacy sessions.

Chat Completions and Responses both receive a self-contained request, including after Continue, a clarification answer, a review correction, restart, provider change or compaction. The runtime rebuilds a temporary context snapshot from four inputs.

- Stable instructions carry governance, security, languages and the bounded Skill catalog.
- The current task supplies identity, objective, progress and scope. Selected operations retain the exact decision and target. An oversized Chat objective may point to the full user message in this same request. An excerpt cannot satisfy that check.
- Each step uses the active Skills and their references, current clarification receipts, applicable constraints and the exact tool schemas. A selected revision checks the original evidence again and includes the latest revision pins. Previous findings and next actions survive a checkpoint as historical guidance. Live readiness and review gates still apply.
- Conversation history keeps the order of user, assistant and tool messages. In the outgoing copy only, a published staging result points to its current receipt by Question path. A repeated large read_document result can point to an earlier byte-identical result still present in the same request. The complete saved messages remain available for inspection.

Each selected draft operation pins a digest of effective core and method instructions at first preparation. Changing them blocks continuation until restored or explicitly reselected. Older sessions use their saved Skill activations when available and acquire the digest on first preparation. If guidance changes during grounding review, the runtime keeps the spent request and stops before a repair or preview. Restore the exact guidance and Continue to reuse the completed review or send the one remaining eligible repair. To use changed guidance, discard pending work and reselect. Confirmation also rechecks guidance. If inputs change before dispatch, the original preview stays unconfirmed. Restore the reviewed inputs and confirm that preview explicitly, or discard it and select again. An unrelated catalog edit can refresh the catalog without changing review identity. The runtime still checks the review packet, operation, provider and steering separately. The reviewer receives its own scoped packet and tools.

The snapshot is never a permission, provider cache or incremental transport. Full governance, active guidance, applicable task data and tools repeat on every author request. The runtime assumes no remote checkpoint or previous response ID. Publishing a decision does not prove its adoption or approve a draft.

## Continue a long Chat session

When serialized conversation replay reaches 700,000 bytes, Chat automatically creates or extends a local context checkpoint. It sends selected verbatim excerpts, exact recorded version references, current unresolved questions and recent complete tool exchanges. It keeps the original conversation, including older provider items, in the session database. The same session and checkpoint can be resumed after restart.

Checkpoint references include structured snapshot and source locators, baseline manifest hashes, and recorded reconciliation outcomes with their call identities. Pending tools still go through review, approval or reconciliation before a model request. Recent images keep their normal verification and payload rules. Archived images are represented by saved file references and hashes. The checkpoint uses local bytes, requires no extra model request, and stops with a diagnostic if the active input or required reference inventory cannot fit. [Replay and storage details](Session-Limits.md#long-session-replay)

## Save a task goal

Set a goal explicitly with an objective and one or more exact draft paths. Add `--validate` when completion requires a successful native `pm validate` against the saved drafts.

```sh
pm-agent --vault /path/to/vault goal set --stage prd \
  --objective "Document the supported approval workflow" \
  --draft 04_Requirements/PRD-APPROVAL.md --validate
pm-agent --vault /path/to/vault chat --session SESSION_ID
pm-agent --vault /path/to/vault goal status --session SESSION_ID --json
```

Repeat `--draft` to include up to 16 paths. To attach a goal to an existing session, use `goal set --session ID` with the same objective and draft options. Each session holds one goal. `goal clear --session ID` releases its scope when pending tool decisions have been handled. Setting a new goal reads the selected provider profile for session setup. Inspecting or clearing an existing goal uses saved local state.

Each explicit continuation supplies the saved objective, draft scope, and current evidence to the Agent. Draft writes are limited to the active goal's target paths and still go through source review, clarification, and any required confirmation. The runtime records actual draft SHA-256 hashes and tool call IDs. A validation criterion requires exit code zero from Vault-wide `pm validate` after all selected drafts have been saved. Its receipt includes the actual report, report hash, and draft versions checked.

Read `goal.status` separately from the Chat turn status. An `active` goal can survive a completed turn, interruption, or pending decision. A goal becomes `completed` when its receipts are current and required clarification has cleared. If a recorded draft or required report later changes, inspection shows `stale` and retains the original completion timestamp. Goal completion covers the selected drafts and checks. [TUI goal commands](Interaction.md#persistent-task-goals)

## MCP tools

Configure `mcp` profiles in the local config using the commented examples. The official Rust MCP SDK handles initialization and transport negotiation for stdio and Streamable HTTP. Stdio commands run only from operator configuration. Their environment is restricted to basic process variables and explicit `env_names`; server stderr is suppressed to avoid disrupting the terminal or persisting accidental secrets.

Tool exposure is configured independently for each server, for both transports:

| `allowed_tools` setting | Tools exposed to the model |
|---|---|
| Omitted | All tools returned by discovery |
| `[]` | None; connection and discovery still run |
| `["search", "read"]` | Only discovered tools with those exact original names |

Names are case-sensitive; `*` is not a wildcard. The model sees names such as `mcp_knowledge_search`, but the list uses the server's original name, `search`. Existing tool-name compatibility checks still apply. The active provider must have tools enabled to receive tool definitions.

Upgrade note: earlier versions treated an omitted `allowed_tools` as an empty list. Set `allowed_tools = []` explicitly to retain that behavior. Existing explicit lists keep their meaning. Restart PM Agent after changing the configuration.

Every model-requested MCP invocation is checked against user tool permissions, including when the discovery allowlist is omitted. Without a matching permission, execution pauses with the exact pending tool and arguments available in the transcript. Discovery does not authorize execution. Schemas are checked locally; external schema references are rejected. Tool descriptions/results remain untrusted data. Remote credentials use an environment variable. OAuth discovery, interactive OAuth login, server-requested sampling and elicitation are not implemented in this milestone.

## Apply a published decision to a managed draft

**Legacy recovery only.** In new Chat the model reads the published evidence and chooses an in-scope draft edit. It must read the exact target first and cite independent source ranges.

Use **Continue** in the originating Chat first. An authorized ordinary write follows the usual review and save policy, including `--preview-drafts`. For each directly affected BRD, PRD, REQ, PBI, TC or authored delivery plan, check its own current receipt and the review unit that applies the exact published answer. A pending sibling still needs work. Recheck indirect dependents against the latest upstream documents, acceptance criteria and evidence. A new Question or duplicate quotation is unnecessary for an unchanged decision. Computed REPORT-PLAN remains a separate operation.

For an explicit preview, enter `/decision-draft` in the originating Chat, even after a blank reply. Use `/resume` to reopen that Chat. Use Up/Down or the wheel to inspect the Question title, action and exact target. Enter or a click requests one independently reviewed preview. Esc closes the list without a model request. The draft changes only when you choose **Apply reviewed draft**. An applied decision in the review determines adoption. Blocked and adopted targets appear as notices outside the list.

You can also enter the full command. Use `create` for an absent target in its managed section with an unused filename stem as ID (`BRD-`, `PRD-`, `REQ-`, `PBI-`, `TC-` or `PLAN-`). Use `revise` for an editable versioned draft. Use `revise-only` to leave the current workflow behind. If the Question captured a draft context, the exact bytes confirmed at publication establish the starting version. Edits made before the Question are included in that snapshot. Changing the draft between the Question and confirmation invalidates publication. Older conversations remain readable, but selecting a draft requires a recorded confirmation point for that conclusion.

After a confirmed save that leaves adoption pending, select `revise` again in the same session for the same Question and path. Each revision needs a fresh review and confirmation. The application follows confirmed saves from the published version and requires the exact bytes of the latest revision. Restoring an earlier version, including the original published draft, blocks another revision. External edits or unrelated saves to that draft after publication block the handoff, as does missing evidence. Finish or clear an active Goal separately before starting.

```text
/decision-draft create QUESTION-ID 04_Requirements/BRD-PRINT.md
/decision-draft revise QUESTION-ID 04_Requirements/BRD-CLASS-SIGNUP.md
```

The CLI lists the same choices and blockers without a model request. Preview one target with the same three arguments. Substitute the actual session, Question and path. Run only the selected action.

```sh
pm-agent chat --session SESSION-ID --decision-draft list --json
pm-agent chat --session SESSION-ID --decision-draft revise QUESTION-ID 04_Requirements/BRD-CLASS-SIGNUP.md --json
pm-agent chat --session SESSION-ID --apply-draft PREVIEW-ID --json
```

Review the diff and citations before confirming once. Use `/deny` or `--deny` to decline. A changed Question, publication, source or draft invalidates the preview. Revisions preserve the file mode and Unix ownership. If extended access rules cannot be preserved, the original file stays in place.

After an interruption, use `/discard-pending` or `--discard-pending` in the originating session. This closes undispatched tools and keeps completed results. If a tool started without recording its outcome, inspect the actual file and supply the observation with `/reconcile TEXT` or `--reconcile TEXT`. Neither recovery step retries the write or calls the model.

The operation loads the corresponding Skill and Playbook alongside the linked task’s explicitly selected Skills. A standalone operation uses only the target method. The session stage stays unchanged. Publication, a blank reply and a status message never select this action. Continue can schedule a revision only for a verified pending decision affecting a reviewed draft in the current task’s requested order, as described above. With open questions, use `/continue-independent` (CLI `--independent`). All other selections are explicit. A new request starts with its own scope. The author can inspect evidence and revise candidates for the same target. Only one successful preview can be confirmed per operation. Saving ends the operation without another model call.

In JSON, `continuation.saved_drafts` lists verified saves. The separate `continuation.decision_draft` reports the original selection and stays `pending` unless the saved draft has a matching automated review unit applying this decision. `adopted` conveys no human approval. Check the current receipts again after any external edit.

#### Prepare a selected draft

The picker verifies eligibility against the publication and draft history. The optional JSON field `task.readiness` describes a pending selection. Before a candidate exists, the absence of an entire required record type is actionable. Records elsewhere in the Vault cannot prove applicability.

| State | Next action |
| --- | --- |
| `unknown` | Inspect applicable sources, glossary and EVD records. A reply alone establishes no support. |
| `needs_preparation` | Check the listed gaps. Link actual contexts and EVD records and pin each glossary, EVD and supporting original. |
| `unsupported` | Check the validation result, original versions and scope. |
| `revise_required` | Review the findings. The author can remove or qualify unsupported claims within the selected scope. |
| `no_progress` | Check for an unchanged candidate, repeated reads, a reply without a proposal or the revision limit. |
| `needs_decision` | Review the material question flagged by grounding. Preserve it as open or use normal clarification separately. The finding records no answer. |
| `stale` | Inspect changed inputs. Discard a stale preview before selecting again. |
| `draft_dependencies_checked` | Inspect the proposed diff and cited sources. These checks alone establish neither semantic support nor formal approval. |

When grounding requests a correction, the runtime returns the normalized findings to the author and requests a revised full candidate. It keeps the same task, Question, published section, target, version and six tools. Each changed candidate needs a fresh review. An unchanged rejected packet with the same evidence, decisions, scope and instructions stops without another reviewer request. A material choice stops for operator review. A missing glossary or EVD needs separate authorization and review in another session.

Each selection allows **two automatic corrections**. The third revision request stops the operation. The count survives compaction, restart and Continue. Inspect the evidence and explicitly select again after exhaustion. Session limits still apply. A successful preview always waits for your confirmation.

For a scheduled revision only, a text-only first reply can trigger one retry within the turn budget when preparation is complete. Otherwise a text reply without a proposal leaves the task blocked with `turn_result` set to `paused`. Empty output, refusal and transport failure end the turn with `empty`, `refused` or `error`. None triggers another model request. Check the diagnosis and use `pm-agent chat --session SESSION-ID --json` or `/continue` to resume. Restore missing guidance first. Continue rechecks the publication, target and reviewed revision sources. Changed pins stop the request. A new message or Goal starts separate work. Pending tools and uncertain outcomes still require [recovery](#clarification-recovery-and-persistence).

Draft-grade records may have outstanding review warnings. Approved records retain their stricter validation.


## Clarification, recovery and persistence

Ordinary Chat messages and live corrections stay in the local session database. Confirmed decisions become traceable project sources. A project Run records published project work, recorded questions and interrupted tool execution that needs reconciliation. Standalone queries and reports keep their session history and report output.

When an upgrade changes the guidance for pending tools, use `/discard-pending` or `pm-agent --vault PATH chat --session SESSION-ID --discard-pending`. This local action preserves saved tool results and closes undispatched calls and previews. If a tool's outcome is unknown, the discard request survives restart. Use `/reconcile` or `chat --session SESSION-ID --reconcile ACTUAL_OUTCOME` to save the actual outcome and close the remaining calls locally. Chat then waits for `/continue` or an explicit CLI resume to plan under the current guidance.

In legacy sessions, `ask_clarification` creates a project-language Question, displays it and pauses the run; all later calls in that response are discarded. [Scoped clarification](Clarification.md) records a project-wide or explicit record scope. `/continue-independent` resumes local work without answering the question. Drafts and baseline candidates remain blocked for the specified records and their recorded dependents, across sessions. Actual replies are bound to the current question and scope; receipt alone does not resolve the question. Chat presents the complete ready round in a dedicated answer form. Use F12 to reopen it or `/answer QUESTION-ID TEXT` to answer one question directly. MCP calls remain blocked while open question scopes cannot establish their independence. Legacy sessions retain their original conservative draft gate.

Draft writes require typed frontmatter, project language metadata, draft state and current source hashes. Existing documents require the expected content hash. Approved or pinned documents cannot be overwritten. Updates use a temporary file and atomic replacement. The app locks out another PM Agent writer; external editors do not honor that lock, so hash checks reduce conflicts but are not a distributed editing transaction. Avoid editing a file during its Agent write.

`.pm-agent/runtime.sqlite3` contains durable sessions, tool arguments/results and a rebuildable document projection. It is not a disposable cache. [Runtime storage versions and migration](Storage-Migrations.md) describes `storage inspect`, `storage migrate`, automatic adoption of the known legacy schema, mandatory safety snapshots and unsupported-version protection. Use the operator-only [backup and restore commands](Backup-and-Restore.md) to preserve the working Vault and optionally its sessions, then verify the archive. Restoration works without the original Vault and always creates a new directory. Provider/MCP configuration and credentials must be configured separately. Private runtime state is ignored by Git and OKF export, as are build artifacts and local environment files. Operators can preview age, count and byte limits, archive completed work, inspect or restore an exact version, and separately approve expiry. See [reviewed history retention](Backup-and-Restore.md#reviewed-history-retention). Shared English execution summaries live under `90_Agent/Runs`. Captured clarification replies, imported materials and published drafts belong to the project copy.

An interrupted tool has an unknown outcome until reconciled. Restarting does not automatically repeat it. Rate limits, timeouts and provider errors are surfaced without retries. The Provider request timeout defaults to 600 seconds and can be overridden with `timeout_seconds`. Saved sessions use the current Provider configuration when they continue. Compatible messages and recorded tool exchanges carry forward across Providers. Provider-specific reasoning and original item IDs stay in the local history when converting older exchanges. The local context-size bound stops explicitly rather than silently dropping evidence. Request counts do not stop interactive work. A completed Agent turn is not a project approval, semantic verification or release.

Confirm the exact configured endpoint before sending saved context to a new destination, or when the old destination cannot be established. The TUI shows the destination and retains the draft. For CLI continuation, use `chat --session ID --confirm-provider ENDPOINT`. Same-endpoint timeout, usage and reasoning effort changes take effect directly.

## Verification and references

Use the operator [synthetic evaluation runner](Evaluation.md) to prepare isolated cases, explicitly run a configured provider and inspect versioned evidence. Mechanical observations remain separate from human semantic review. Preparation and inspection make no model request.

```sh
python3 -m venv .venv
.venv/bin/python -m pip install -r tests/requirements.txt
cargo fmt --manifest-path agent/Cargo.toml --check
cargo clippy --manifest-path agent/Cargo.toml --all-targets --locked -- -D warnings
PM_TEST_PYTHON="$PWD/.venv/bin/python" cargo test --manifest-path agent/Cargo.toml --locked
.venv/bin/python -m unittest discover -s tests -v
```

Protocol fixtures bind to loopback and require permission to create local listening sockets. They do not call paid model services. Test-only records are created in temporary directories.

Implementation references: [OpenAI function calling](https://developers.openai.com/api/docs/guides/function-calling), [Responses streaming](https://developers.openai.com/api/docs/guides/streaming-responses), [Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk), [Ratatui backends](https://ratatui.rs/concepts/backends/), [OpenWiki](https://github.com/langchain-ai/openwiki), [lopdf PDF extraction](https://docs.rs/lopdf/0.45.0/lopdf/struct.Document.html), [ZIP package reader](https://docs.rs/zip/9.0.4/zip/read/struct.ZipArchive.html), [XML parser](https://docs.rs/roxmltree/0.21.1/roxmltree/struct.Document.html), and the existing [OKF profile](../90_Agent/OKF-Profile.md).

Direct questions and questions raised by a grounding review save the planned paths, exact contents and hashes in the private session database before creating notes. Resume the original Chat with the same database and Vault. If a planned path has changed, preserve the edited file outside the Vault and move it away from that path, or restore its exact original bytes. In the resumed Chat enter `/recover-questions`, or run `pm-agent chat --session ID --recover-questions` from the CLI. It verifies existing files, recreates missing planned notes and opens the original round for F12. A remaining conflict keeps the plan pending. Recovery does not submit an answer, run the model or write a candidate draft.

Finish interrupted plans before downgrading. Earlier direct plans remain readable. If an older pending draft has a saved clarification review or completed grounding receipt but no publication plan, preserve the Vault and database and restore a matching backup. Generic reconciliation remains available for unknown external operations. Inspect historical orphan notes independently. Their ownership cannot be reconstructed from a filename.

## Upgrading a 0.2.10 preview

The exact PR preview inventories from `2a83bd7`, `205bfb7`, `9e2ddbe`, `e91b853`, `62a863d` and `c7964de` are recognized by their full managed digests. Back up the Vault including sessions, run `vault status`, review `vault upgrade`, and apply the reviewed plan with `vault upgrade --apply --expect PLAN_SHA256`. Keep local edits or resolve reported conflicts explicitly. The marker version stays 0.2.10. Existing project records and completed reviews stay in place. Unknown same-version markers remain blocked. Never replace the marker by hand.

## Test coverage and execution

Use `pm coverage` after changing a PBI, its `ac_requirements`, or a test. A case names its exact `covers_ac` and pins the owning PBI. A first-print case cannot verify a separate reprint requirement. Resolve conflicting legacy links explicitly. See the [schema](../00_Governance/Schema.md#pbis-and-verification).

Prepare a positive integer version on the TC, its owning PBI and each mapped REQ. Use the actual reviewed revision. For a new design start at version 1. The agent manages versions and direct source pins on reviewed draft writes. For manual work, use `read_document` to get each direct source’s Vault-relative path and SHA256, or run `shasum -a 256` on the saved file from the Vault root. Verify the content before recording a `sources` list of objects with `resource` and `sha256`. Pin the selected REQ or issue on the PBI first. Then pin that saved PBI on the TC. Use the whole file digest here. Never copy a requirement fingerprint into a file pin or backfill a past run.

At execution use `pm-agent --vault PATH pm execution-scope --case TC-PRINT --build BUILD-ID --evidence PROOF-ID`. Copy the returned fields into a [Test-Run](../80_Templates/Test-Run.md) alongside the actual observations. This read-only command records no event. Never reconstruct missing history. A changed test, proof or expectation needs fresh verification.

## Trace scope and check delivery

Run `pm-agent --vault PROJECT pm trace REQ-001`. Inspect `direct`, `derived`, `pending_decisions` and `issues`. Structural resolution alone establishes no approval. Use `pm impact REQ-001` before changing dependent work. Compare current coverage with [recorded releases](Delivery-Workflows.md#candidate-and-history).

If an upstream edit retires a block, `pm trace` keeps the recorded locator in its edge and reports `review_required`. Inspect `unresolved_locator` and the remaining edges before choosing a replacement. A retired block cannot support new work. For frozen delivery records, the sealed scope supplies the historical reference. Before replacing other documents, the editor and reviewed draft writer preserve hash-only observations of uniquely resolved pinned blocks and accepted decision scopes in `90_Agent/Locator-History-v1/`. Keep that folder with the Vault. These observations contain no source text and grant no approval. An external edit can remove a block before it was observed. In that case a source hash alone cannot establish the missing locator, and inspection reports an unresolved link.

When accepting a decision, review each affected document or block and the decision evidence in the editor preview. The editor binds them in `sources` and rejects conflicting existing pins. Distinct blocks of one record can be listed separately. An alias of the same block counts as a duplicate. A reused label cannot restore a superseded approval. Historical decisions without exact pins remain readable. Confirm the scope and evidence in a new decision before using them to authorize a new plan, UAT or release.
