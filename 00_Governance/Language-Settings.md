---
type: "Reference"
language: "en"
title: "Project document language"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Project document language

Set `document_language` in [Settings](Settings.md) using Obsidian Properties or `pm-agent --vault . pm settings --document-language TAG`. This changes the default for subsequent project output.

| Value | New project content |
|---|---|
| `en` or an English regional variant | English |
| `zh-TW` | Traditional Chinese (Taiwan) |
| Another tag, such as `ja-JP` | Agent-authored prose in that language. Generated reports require a reviewed catalog. |

For a new project, localize the editable charter, context map, source index, mappings and planning inputs during [setup](Project-Setup.md). For an existing project, name the records to migrate and follow the [migration rules](../90_Agent/Language-Policy.md#change-a-projects-language). For a new report language, follow the [catalog procedure](../90_Agent/Language-Policy.md#deterministic-tools).
