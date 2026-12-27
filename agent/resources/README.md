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
