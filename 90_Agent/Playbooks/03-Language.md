---
type: "Playbook"
language: "en"
title: "Ubiquitous Language"
generated: {"by": "agent:codex", "at": "2026-12-09T10:06:16+08:00"}
---

# Ubiquitous Language

Apply the [project authoring checks](../../AGENTS.md#project-authoring) to the resulting records.

1. Use the [context map](../../CONTEXT-MAP.md) and relevant glossaries. Compare concrete examples to distinguish synonyms from meanings that vary by context.
2. Draft source-backed terms with brief definitions and stable block IDs in CONTEXT. Put implementation identifiers in [Code mappings](../../02_Domain/Code-Mappings.md). Use `Avoid` only for aliases explicitly deprecated by evidence or decision. Omit `Avoid` when no deprecated alias is evidenced. Raise a question when a specific disputed meaning or mapping affects the requested work.
3. Apply terms within their contexts and require a decision record for formal consensus. For approved meanings, use [Baselines and changes](../../00_Governance/Baselines-and-Changes.md) and `impact LANG-ID` to review affected requirements, PBIs, contracts and tests.

Finish with a context and source for each changed term. For unresolved conflicts, identify the decision needed, its owner and needed date when known.
