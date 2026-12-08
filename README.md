---
type: "Reference"
language: "en"
title: "Agent PM Framework"
generated: {"by": "agent:codex", "at": "2026-12-05T12:49:10+08:00"}
---

# Agent PM Framework

An Obsidian-compatible workspace for agent-assisted management of internal systems and integration projects. It connects source materials and repository evidence to business requirements, product requirements, backlog items, staffing forecasts, verification and release decisions.

This repository contains reusable procedures, Skills, templates, local tools and tests. Project-specific folders start empty; no demonstration requirements, people, schedules, snapshots or execution records are included.

## Start a project

1. Copy or clone the entire repository, including `.agents` and `.obsidian`, into a dedicated project workspace. Open that folder as an Obsidian Vault and start at [HOME](HOME.md).
2. Follow [Project setup](00_Governance/Project-Setup.md) to set the project ID, owners, scope and decision rights. Complete only facts confirmed for the real project.
3. Set `document_language` in [Settings](00_Governance/Settings.md). Framework documentation, filenames and agent instructions are English. Project documents use the selected language; English is the starter default.
4. Give an agent this workspace and ask it to follow [AGENTS](AGENTS.md). Select a [Skill](90_Agent/Skills-Index.md) for the requested outcome. Use `pm-workflow` for work across stages or `pm-agent-tools` for a lookup or specific command. See [Working with agents](90_Agent/Working-with-Agents.md).

## Workflow

```mermaid
flowchart LR
    S[Materials] --> E[Reviewed evidence]
    R[OpenWiki and code] --> E
    E --> B[BRD: problem and outcomes]
    B --> P[PRD: product behavior]
    P --> Q[Atomic requirements]
    Q --> I[Backlog and acceptance criteria]
    I --> F[Effort and capacity forecast]
    F --> V[Verification and release]
    V --> O[Operations and benefits]
    G[Context glossary] --> B
    G --> P
    G --> I
```

Use the [workflow](00_Governance/Workflow.md) for stage criteria and ownership. Evidence, baseline decisions and acceptance results remain separate records. Agent drafts and structural validation do not constitute business approval or a team commitment.

Agents must ask for clarification or relevant material whenever task information is unclear or missing. Unsupported inference is prohibited, including filling a gap with an agent-created assumption. Dependent conclusions stay pending while supported independent work continues. See [Evidence and clarification policy](90_Agent/Evidence-and-Clarification-Policy.md).

## Local tools

Prebuilt macOS Apple Silicon and Linux x86_64 artifacts include the executable and a clean starter. Follow [native package installation](agent/Installation.md) for checksum verification, installation and upgrades. The commands below are for building from a full repository checkout.

Build the Rust application on macOS or Linux with Rust 1.96+ and a C toolchain. All deterministic tools run locally without a model or Python. Git enables repository revision and dirty-state capture; registered source code is read, not executed.

```sh
cargo build --manifest-path agent/Cargo.toml --locked
agent/target/debug/pm-agent --vault . pm settings
agent/target/debug/pm-agent --vault . pm validate
agent/target/debug/pm-agent --vault . tui
```

See [application setup](agent/README.md) for model configuration, [the tool manual](tools/README.md) for commands and exit codes, and [test setup in the source repository](https://github.com/blakelai/agent-pm-framework/blob/main/tests/README.md) for development-only dependencies.

A fresh workspace reports `PROJECT_SETUP` until the charter is configured. Forecasting is blocked until the forecast date, iterations and allocations are supplied. Generated reports and imported project data belong to the project copy; they are not framework release artifacts.

## Language and knowledge format

Project language is configurable independently of conversational language. The deterministic tools include English and Traditional Chinese catalogs; other languages require a reviewed catalog. Original evidence and immutable baselines retain their original bytes. See [Language settings](00_Governance/Language-Settings.md).

The [OKF v0.3 profile](90_Agent/OKF-Profile.md) applies to authored knowledge. `okf-export` produces a separate portable knowledge bundle with typed Skill representations and standard Markdown links. Native Skill files retain the host format in the working Vault.

## Development

Use the [application contributor guide in the source repository](https://github.com/blakelai/agent-pm-framework/blob/main/agent/AGENTS.md) for changes under `agent/`.

The [Rust PM Agent](agent/README.md) adds a terminal workbench, model adapters, a durable Agent runtime and MCP connections to this framework. See its [implementation milestones](agent/Implementation.md) for the current executable increment and remaining work.

Tests create synthetic records in temporary directories and remove them afterward. They cover source preservation, planning, baseline integrity, traceability, language settings, exports and clean-workspace behavior. They do not certify agent reasoning or business readiness. Use the [evaluation method](90_Agent/Evals/Evaluation-Method.md) for actual agent outcomes.
