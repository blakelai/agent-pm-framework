---
type: "Reference"
language: "en"
title: "Language policy"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Language policy

## Resolve the language before writing

Read [Settings](../00_Governance/Settings.md) before writing Vault knowledge, including direct Skill or Playbook use. For read-only lookups, consult Settings when the task concerns language. Reply in the user's preferred conversational language.

| Content | Language |
|---|---|
| Project records, including requirements, glossaries, decisions, tests and delivery plans | `document_language` |
| Framework guides, navigation, AGENTS, Skills, Playbooks, canonical procedures and schemas | English |
| Work packets, Runs, evaluations, operational reports, diagnostics and snapshot metadata wrappers | `agent_language`, fixed to `en` |
| Templates | English blueprints. Localize human-facing headings and prose in new records. |
| Originals, extractions, quotations, snapshots, immutable baselines and historical evidence | Preserve source content and language. |
| Keys, enums, IDs, paths, anchors, code identifiers, parser-consumed headers and numbers | Preserve the technical contract. |

## Author or update project content

Use the applicable glossary and sources. Label explanatory translations and retain exact quotations and locators where needed. Apply the [OKF profile](OKF-Profile.md) and set `language` to the effective tag. Use English framework filenames. Name new project records with stable IDs or names in the configured language.

For cross-language terms, preserve context boundaries, stable term IDs, original aliases and parser markers such as `Avoid`. Record the target-language canonical term explicitly and keep unconfirmed mappings in draft. Review wording, grammar and terminology and record the reviewed scope in the English Run.

## Change a project's language

Settings applies to subsequent output. Inventory `language` metadata and report missing or different tags. Migrate only the records in the user's scope. Preserve immutable inputs and follow [Baselines and changes](../00_Governance/Baselines-and-Changes.md) for approved documents. Keep IDs, links and test expectations consistent, update incoming links for authorized renames, and review changes in business meaning separately.

## Deterministic tools

Use `pm-agent --vault . pm settings` to inspect the effective settings. Project wrappers and forecasts use `en` or `zh-TW` catalogs, with English variants sharing `en`. User-entered claims, names and excerpts retain their content.

For another language, translate `tools/locales/en.json` into `tools/locales/TAG.json` with all keys and formatting placeholders intact. Review natural language and terminology, then run `validate` and the affected generator. An absent or incomplete catalog stops publication and leaves prior output historical. Validation checks settings, catalog structure and metadata. Confirm the actual prose during review.
