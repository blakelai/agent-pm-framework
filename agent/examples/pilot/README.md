---
type: "Reference"
language: "en"
title: "Synthetic procurement pilot"
---

# Synthetic procurement pilot

This example exercises the PM Agent workflow on an internal equipment purchase request. Its project documents use Traditional Chinese. The sample separates the project Vault, repository, operator answer and execution evidence.

## Create a fresh instance

Use Git, Python 3.9 or newer, a PM Agent executable and a clean framework directory unpacked from a native PM Agent package or created in a fresh directory with `pm-agent --vault /path/to/clean-starter vault init`. Pass a new output directory whose parent already exists. Setup expands the Markdown templates, imports the interview, initializes a standalone repository, pins its OpenWiki and code, seeds draft Vault records, runs repository tests, and saves native validation, coverage, impact and clarification records.

```sh
bash agent/examples/pilot/setup.sh /path/to/pm-agent /path/to/package/framework /path/to/new-pilot
```

| Output | Contents |
|---|---|
| repository | Standalone Git repository with the OpenWiki, routing implementation and unit tests |
| vault | Obsidian-ready project with sources, pinned snapshots, glossary, intake BRD, PRD, requirement, proposed PBI, boundary question and test design |
| operator | Synthetic future policy to supply once the paused question has been inspected |
| checks | Actual setup checks and local repository test results |

Open the generated Vault in Obsidian or run `pm-agent --vault /path/to/new-pilot/vault tui`. Model Chat uses the operator's existing provider configuration.

## Rehearse the case

1. Inspect the generated Vault's project charter and OpenWiki. Ask Chat to compare the pinned Wiki and implementation in the registered repository, review the scoped routing question, and continue the independent intake work if needed. The Wiki and static implementation give different thresholds. The seeded records preserve both observations.
2. Confirm the routing question remains open and the routing PRD is absent. Retain the question and session identifiers as evidence.
3. Resume the Chat session and submit the held policy through the explicit answer action for QUESTION-PILOT-ROUTING. Ask Chat to draft the routing PRD under BRD-PILOT-ROUTING, followed by the requirement, PBI and a linked boundary test design. Confirm the exact PRD preview before applying it.
4. Use native validation and coverage to compare the resulting traceability with the initial intake coverage. Check the routing requirement just below, at and above the threshold confirmed by the submitted policy. Use a separate human reviewer to rehearse semantic review. Record a test result only for an actual test execution.

The repository unit tests exercise the captured implementation. The Vault records, interview and policy are synthetic. Mark trial findings as rehearsal evidence when using this example for milestone 5.

## Review the workflow with a PM

Give a PM who did not design the framework the generated Vault and the [participant brief](operator/pm-trial.md). Provide the brief as a separate file. Keep these facilitator checks and the operator answer private until the exercise calls for them. Retain the completed observation table alongside the trial checks and identify any actual model sessions separately.

### Facilitator checks

- **Scope and work type.** Inspect `pm questions` for the affected paths and `context REQ-PILOT-INTAKE` for the independent intake evidence. Validate the investigation PBI in the copy. Check its question origin, numeric timebox and measurable learning outcome. Keep the future policy pending until the operator answers.
- **Coverage and release.** Compare the PBI, case, matching runs and release columns in `checks/coverage.json` with `pm delivery`. The repository tests exercise routing. Identify the separate evidence needed to accept the intake requirement. Ask the PM how they would handle a proposed release spanning two baselines using the [release scope procedure](../../Delivery-Workflows.md#planning-a-release-scope).
- **Forecast history.** Run `pm plan` on the seeded Vault and retain the response, including a blocked result. In a separate disposable copy, use a synthetic two-day Sprint with two available developer days. Schedule the intake PBI with O/M/P all equal to one day, then repeat with all three equal to three days and the same capacity. Save each command's JSON under a distinct name outside the Vault. Compare the role demand, capacity, report path and report hashes. To reproduce a forecast later, retain the corresponding input versions as well.

Use observed errors or repeated manual work to decide whether stage-specific coverage, forecast archiving or a broader release contract merits implementation. Record who encountered the problem and which decision it affected.
