---
type: "Reference"
title: "Application text"
language: "en"
---

# Application text

For terminal copy, start at the caller in `src/main.rs` or `src/tui/`. The first name in `msg!(view.help)` identifies `locales/en/view.json`. The last name identifies the message. A shared phrase has one owner. The same macro is available in the binary and library.

For a template, pass `msg!(fmt planning.expected_only)` to Rust's `format!` with `days = days`. Supply named arguments explicitly because Rust cannot capture locals from a nested macro. Standard Rust formatting handles positional fields, repeated names, doubled braces, precision and Unicode. Preserve spaces and newlines in terminal labels. Check narrow screens and keyboard navigation when changing their width.

`build/messages.rs` reads trusted JSON at build time and emits literal macro arms in Cargo's output directory. Invalid names, duplicate keys, empty values and malformed catalogs fail the build. Unknown keys, changing a plain message to a template, and incorrect format arguments fail compilation at the caller. Run `cargo test --locked --test application_text` to check for unused keys and test help with broken project catalogs. The existing Linux and macOS jobs run these checks. Keep literal expectations in tests.

## Language ownership

- Ordinary application messages stay English. The explicit `zh_tw` prefix selects an existing Traditional Chinese variant from `locales/zh-TW/`. The smaller directory contains only the variants the program already selects.
- Questionnaire and draft selection callers retain their own language decisions. In particular, `src/tui/questionnaire.rs::uses_chinese` checks the response language first and consults the workspace only when it is absent.
- `src/planning.rs` selects its built-in report annotations with the existing document language. Project translations, strict placeholder checks, source hashes and pins still belong to `src/locale.rs` and the Vault's `tools/locales/`. Keep application text out of `framework/starter.tsv` and release blobs.
- Tool and parameter descriptions, author instructions, reviewer instructions and research prompts have separate owners. The titles in `src/pm_command.rs` are display labels. Permission reasons remain beside the operation policy.

## Extraction inventory at 0.2.5

Counts are distinct JSON entries across both languages. There are 1,127 English and 41 Traditional Chinese entries, used at 1,252 sites. The inventory covers the following presentation surfaces.

| Catalogs | Entries |
| --- | ---: |
| help, cli, chat_cli, material_review_cli, operator_terminal | 181 |
| diagnostics, doctor, config, session_delete | 60 |
| backup, storage, upgrade, vault | 113 |
| planning | 15 |
| progress, including runtime notices | 21 |
| tui, view, answer_form, questionnaire | 392 |
| pm_command, tool_display, completion | 112 |
| form, file_argument, approval_prompt, transcript, project_link, refresh | 85 |
| delivery, materials, recovery, questions, scenarios, planner, inspection | 189 |

## Deliberate exclusions

The following counts identify specific retained groups. They do not measure every literal in the implementation.

- The CLI still filters two event prefixes in `src/main.rs`. The digest delimiter in `src/chat_cli.rs` and the confirmation token in `src/material_review_cli.rs` are input contracts. Five TOML diagnostic patterns in `src/config.rs` classify parser output.
- Five notice prefixes in `src/tui/view.rs` control error styling or approval parsing. Keep the leading bytes of corresponding messages intact, including `Error:` and `Input was not accepted;`. Two state checks in `src/tui/tool_display.rs` control attention. The approval envelope in `src/runtime.rs` feeds the notice parser.
- Four questionnaire marker constants, the question identity layout, the transcript source delimiter, command spellings, insertion text, paths and document property keys remain code. The Markdown body key in `src/tui/form/material.rs` must match `src/editing.rs`.
- Seven bilingual planning annotation pairs and the existing plan help moved. Table grammar, the Sprint header, report assembly, calculation failures and validation codes remain with planning. The twelve project-catalog diagnostics in `src/locale.rs` remain with the strict document renderer.
- Four permission reasons in `src/pm_command.rs` stay with authorization. Domain validation errors, persisted task messages, generated project content and protocol diagnostics outside the listed surfaces still need separate review for parser, hash and model dependencies. In particular this includes `src/runtime/grilling/`, `src/grounding.rs`, `src/validation.rs` and `src/editing.rs`.

## Embedded model instructions at 0.2.7

The 111 English Markdown fragments in `prompts/SHA256SUMS` are application source. The program embeds them with `include_str!`. A standalone executable needs no prompt directory. A Vault cannot supply or override a prompt. The starter inventory and release history contain no prompt assets. When validating or exporting a source checkout, the OKF profile recognizes only paths in the compiled inventory as application attachments, like `agent/AGENTS.md`. Other notes still require their usual metadata.

| Directory | Files | Selection and assembly |
| --- | ---: | --- |
| author | 14 | `runtime/step_context.rs` selects the core, interactive, response language, delivery, estimate and capacity guidance. `skills.rs` supplies the catalog and active-method framing. The existing Chinese example row appears only for the corresponding document language. |
| shared | 1 | `clarification.rs` owns delivery-focused policy shared with the reviewer and generated work packets. |
| reviewer | 31 | `grounding.rs` builds the policy and packet instructions for each draft type and decision state. `grounding/protocol.rs` supplies one-shot repair feedback. `runtime.rs` adds execution scope. The legacy and strict transports share the policy. |
| research | 1 | `research/mod.rs` supplies worker policy. The runtime sends the bounded packet as data. |
| task | 64 | `runtime/task.rs`, workflow history, selected draft, goal, readiness and pause, Continue, clarification, estimate, citation and revision guidance. Also includes application history controls, denied and discarded calls, and the compaction checkpoint. |

**Byte contract.** Read fragments literally. Some start with a space or newline, some end with a space or two newlines, and many have no final newline. Git pins LF. Do not trim, translate or render Markdown. Templates use Rust format syntax with explicit named arguments at the call site, including debug fields and doubled literal braces. Static fragments may contain literal JSON. The discard instruction sits inside a fixed JSON string and must need no escaping. Compilation checks paths and format arguments. The inventory test checks the bytes and references in both directions.

**Boundaries.** Rust retains the order, gates, separators, source locators, serialized data, evidence coordinates, history and hash inputs. Governance, Skill and Playbook bodies still come from the project under the existing rules. User input, records and provider replies are data. Authorization, version selection, validation errors, tool status envelopes, operational diagnostics, generated documents, protocol probes and synthetic evaluation inputs stay with their callers. The repair text sent back to the reviewer is part of the prompt, even when it also identifies a persisted defect. Terminal labels remain in the application locales. Tool descriptions and parameter guidance have their own catalogs below.

**Checks.** From `agent/`, run `cargo test --locked --test application_text` and `cargo test --locked --test integration embedded_prompts`. The latter checks two serialized requests and their terminal context hashes per protocol, language and clarification mode. The original 0685e75 matrix remains in tests/fixtures. The reviewed 0.2.10 digests live in tests/support/author_guidance.rs alongside CLI checks for the projected rules. A deliberate prompt edit requires reviewing the changed bytes and the affected fixtures before updating checksums. To reproduce the historical tool extraction parity check against v0.2.8, run `python3 tests/prompt_parity.py f321581` with the baseline commit available. This compares temporary archives and stabilizes generated UUIDs and timestamps before any document or context hash is computed. It compares every dispatch in order without masking any output fields.

## Embedded tool descriptions at 0.2.9

The seven JSON files in `tools/` contain 46 English strings. Search for `tool_text!(review.assessments)` to follow an entry to its schema. The build uses the same checked JSON reader as application messages and emits a separate literal macro for the library. These files are independent of locale selection, the starter and the runtime Vault.

| Catalog | Entries | Coverage |
| --- | ---: | --- |
| author | 10 | Context, discovery, delegation and PM operations, including the source prefix |
| clarification | 12 | Ask, related questions, resolution and the impact guidance shared with delivery review |
| read_document | 3 | Starter template list, expected hash and section guides |
| write_draft | 11 | Ordinary and selected descriptions, four BRD path hints, preview, content, expected hash and citations |
| review | 6 | Isolated reviewer, strict suffix, checked sources, assessments, optional decision annotations and finding impact |
| research | 2 | Worker finding and gap |
| external | 2 | MCP wrapper and synthetic provider probe |

Keep the leading space in the strict suffix. The reviewer packet fingerprint includes nested parameter descriptions. Even punctuation changes can invalidate stored previews. Rust owns tool names, schema shape, live roots, guide and template lists, decision IDs, role selection, transport and permissions. External MCP descriptions and schemas remain untrusted server data.

Use `tool_text!(fmt ...)` inside `format!` for the three dynamic templates. The compiler checks references and arguments. After reviewing intentional edits, regenerate the inventory from `resources/tools/` with `LC_ALL=C shasum -a 256 *.json > SHA256SUMS`. Run the application text and request checks above. The 14 loopback scenarios include the CLI probe, MCP approval, draft preview and strict selected review.

## Author guidance at 0.2.10

The Vault policy owns the clarification round and answer scope. Native instructions supply tool dispositions and distinguish publication from application in a current draft. The workflow router has no default Playbook. Keep essential handoff and independent design rules available even when no stage Playbook is active. The shared delivery policy also serves reviewer and packet paths.

Run `cargo test --locked --test integration author_guidance` for synthetic Chat turns. Run `cargo test --locked --test integration changed_author_guidance` for selected preview recovery. Set `PM_AGENT_029_CLI` to a trusted local v0.2.9 binary to publish the explicit answer and create the old preview with that executable. Fixed replies exercise outgoing instructions, receipts and gates. Evaluating whether a model chooses the correct disposition or fulfills every requirement needs a separately authorized live run.

Changed core or active methods change the review basis. Check the target and publication, discard stale pending work when appropriate and explicitly reselect for a new review. Retain verified publications. Use the [Vault upgrade preview](../Installation.md#upgrade-a-vault) to review managed policy, workflow and Backlog changes alongside local edits.
