---
type: "Reference"
title: "Custom project Skills"
language: "en"
generated: {"by": "agent:codex", "at": "2026-12-05T12:49:10+08:00"}
---

# Custom project Skills

PM Agent discovers project-local Skills at `.agents/skills/<name>/SKILL.md`. Discovery lists metadata. Chat sends the project catalog as discovery metadata. The session stage supplies the default method when no explicit method is selected. For standalone, session-free context queries or deterministic commands, use the [tool Skill](../.agents/skills/pm-agent-tools/SKILL.md) with the CLI.

## Discover and select

Use `pm-agent --vault <vault> skills` for a JSON catalog without a model request. The catalog reports malformed Skills, missing instruction references, missing required Skills and dependency cycles. Invalid Skills do not disable unrelated valid Skills or document browsing.

In the TUI, type `$` at the start of the composer to open a filterable Skill popup. Up/Down or the wheel selects; Tab, Enter or a click inserts a candidate without submitting. Esc closes the popup. Discovery refreshes for a new `$` context, and only valid entries are suggested. `/skills` opens the full keyboard/mouse catalog, including invalid-entry diagnostics. Choosing a Skill inserts a leading `$skill-name` into the draft; nothing is sent until Enter. You can also type `$risk-review $pm-review Review the supplied evidence.` directly. Only leading tokens in an actual user message activate Skills. Mentions inside quoted source data, tool results or ordinary message prose do not activate anything.

The CLI supports repeatable `chat --skill risk-review --skill pm-review "Review the supplied evidence."`. An explicit selection replaces the stage default for this task. In ordinary Chat, answers, steering and Continue keep the current selection by default, including after reopening or compaction. On Continue or `--answer`, an explicit `--skill NAME` adds that Skill to the current task and keeps the existing explicit selections. For example, if `risk-review` is active, `chat --session ID --skill pm-review` continues with both Skills.

A new ordinary message starts a fresh task and clears the previous selections. Repeat any Skills needed for the new task. An active Goal keeps its scope across messages. Use `/skills clear` to return to the stage default, or `/new` for a new session. Selections cannot change while a tool is pending. There is no automatic selection from a description, global home-directory discovery, installation from remote repositories or script execution.

## File contract

The folder and name must match: 1–64 lowercase ASCII letters, digits or single hyphens; no leading/trailing or repeated hyphens. A nonempty description and instruction body are required. Skill prose must be English. Optional `language`, when present, must be `en`; structural validation does not certify the actual prose language.

This is a format example, not an installed project Skill:

```yaml
---
name: risk-review
description: Review documented project risks against supplied evidence.
language: en
pm_agent:
  version: "1.0"
  requires:
    - pm-review
  references:
    - references/checklist.md
---
```

Below the frontmatter, write English instructions with explicit inputs, outputs, evidence requirements and missing-information handling. Keep reusable workflow methods in a referenced Playbook. Project outputs follow `00_Governance/Settings.md`; source quotations and identifiers retain their original language.

The optional `pm_agent` block is this application's extension:

| Field | Meaning |
|---|---|
| version | Human-declared string; omitted versions remain undeclared |
| requires | Other project Skill names, resolved before this Skill |
| references | Local Markdown/text instruction files, relative to this Skill folder |

References are loaded only when the Skill is selected. Paths may address another location inside the allowed Vault knowledge scope. The loader rejects escaping paths, symlinks, non-text references and unreadable files. It deduplicates required Skills and rejects cycles. Declare instruction files needed on every activation. Use body links to the specific procedure for references read on demand. For native PM command arguments, use `args: ["--help"]`.

Native Skill adapters retain their runtime metadata format. Their knowledge representations are included by [OKF export](../90_Agent/OKF-Profile.md).

## Evidence and execution limits

Each runtime invocation records the active Skills, declared dependencies, versions and SHA256 hashes of the exact loaded instruction files. Each native stage Skill brings its Playbook, including through `requires`. Shared files appear once in the instructions. A selected decision draft loads the target method (BRD, PRD for PRD/REQ, Backlog for PBI/TC, Estimate for plans). A linked task retains its explicitly requested Skills. An independent operation loads only the target method and its dependencies. The author receives the verified decision section, current task, exact pins and live dependency status. The grounding reviewer sees its own policy and review packet.

When the BRD needs prerequisites, inspect the missing inputs. In a separate Chat, select `$pm-agent-tools` for a scoped evidence command or `$pm-language` for a sourced glossary. Specify the permitted source, locator and output. Check the saved records before continuing the original paused session. Continue rechecks applicability and leaves human decisions and draft confirmation to the operator.

The SQLite session retains activation history, and the English Run lists those activations. These are content fingerprints, not fabricated Git versions or semantic approval.

A selected Skill change is picked up on the next turn and recorded as another activation. If a tool is already pending, instruction changes block continuation until the recorded files are restored. Missing or invalid explicitly requested Skills fail before sending a model request.

Skills define methods and prompts; tools remain the existing native PM tools and MCP tools exposed by operator configuration. See [MCP tool selection](README.md#mcp-tools) for omitted, empty and explicit `allowed_tools` lists. Adding a Skill does not grant filesystem scope, shell execution, new tools or approval bypass. Bundled scripts are not executed. Governance, source provenance, mandatory clarification and baseline protections remain in effect.

See [terminal operation](README.md) and [interaction contract](Interaction.md).
