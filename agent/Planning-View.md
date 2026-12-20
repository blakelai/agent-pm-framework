---
type: "Reference"
title: "Interactive scheduling and capacity views"
language: "en"
---

# Interactive scheduling and capacity views

Press F5 in Browse or click Planning to open the planning view. It is a local project view and needs no model connection. Finish an active operation first. Esc returns to the document browser; the unfinished chat draft remains intact.

The view reads the current project records and calculates a snapshot using the same native engine as /pm plan. It shows the supplied forecast as_of and the actual load time. Opening or refreshing the view does not save records or replace a historical Plan-Report. [Automatic refresh](Automatic-Refresh.md) detects external knowledge edits; R requests an immediate refresh. The selected record and reading position are retained when possible. A destination picker closes after changes so its choices can be reviewed again.

## Views and navigation

| Control | Behavior |
|---|---|
| 1 / 2 / 3, or click the top labels | Schedule / Capacity / Signals |
| Left / Right, or select an iteration | All PBIs, unscheduled work or a recorded iteration |
| Tab | Change focus between iterations, PBIs and details |
| Up / Down | Select a row or scroll the focused details |
| PgUp / PgDn, wheel, right scrollbar | Read longer details and allocation tables |
| Enter in the PBI list | Return to the document browser and read the selected PBI |
| M, right-click a PBI, or Move | Choose a proposed iteration assignment |
| S, or Scenarios | Compare saved simulations and review one for application |
| E / P / I / A, or footer buttons | Edit selected PBI / People / Iterations / forecast date |
| R / Esc | Refresh from files / return to Browse |

Schedule lists actual project PBIs, including unknown estimates and historical completed/cancelled records. Detail shows supplied owner, dependencies, readiness window, required date, execution baseline and source content. Original and remaining effort come from the forecast; unavailable results remain explicitly unavailable. Templates are excluded.

Capacity shows role demand, available capacity and balance in remaining person-days. Its bars compare demand with capacity; numerical balances and OVER identify excess demand. These values do not assign individual PBIs to people or turn effort into calendar duration. Supplied allocation rows include all projects so that shared-person allocations remain visible; only this project's rows contribute to its calculated capacity. No capacity row means unavailable, not zero.

Signals are project-wide, regardless of the iteration selection. They include the existing dependency, blocked-work, readiness-window and deadline checks, plus arithmetic capacity excess and unknown effort. They do not produce a risk score, probability of delivery or project readiness approval. Use project validation for readiness, baseline and acceptance checks.

## Review a scheduling proposal

1. Select a PBI and press M, or right-click its row. Choose a recorded iteration or Unscheduled. This changes only an in-memory proposal.
2. Inspect the editor preview: destination, changed properties, planning notes, and before/after capacity, demand and balance for affected roles. The time basis is displayed explicitly. If prior inputs could not produce a forecast, the comparison says so instead of manufacturing a baseline.
3. Press Ctrl+S to save the reviewed proposal. Esc returns to editing; Ctrl+D discards with confirmation. Invalid inputs remain in the form for correction. A scheduling selection does not itself save anything.
4. After a successful save, the planning view reloads the actual files. The English edit record includes the reviewed changes and planning impact. An existing Plan-Report remains historical until /pm plan is run.

Moving work uses the same [structured editor](Editing.md) checks as manual PBI editing. Unknown scheduled estimates, invalid iteration references and missing readiness/baseline/acceptance inputs must be resolved. Forecast warnings such as excess demand or a dependency conflict are review inputs, not an automatic business decision. Empty setup inputs can leave a forecast unavailable; a reviewed record change does not establish an available delivery plan.

The selected PBI hash must still match the loaded view. The editor then checks project inputs again before saving. External changes require refresh, reconciliation or a new preview. These are optimistic checks, not a transaction with other editors. Completed/cancelled PBIs cannot be moved through the scheduling picker, and approved records retain their existing protection.

## Compare planning scenarios

Prepare a JSON file with two through eight alternatives. Each alternative contains one through twenty sprint moves for distinct active PBIs. Use a recorded sprint number or an explicit `null` to unschedule an item.

```json
{
  "scenarios": [
    {"id":"Swap","moves":[{"pbi":"PBI-A","sprint":2},{"pbi":"PBI-B","sprint":1}]},
    {"id":"Defer","moves":[{"pbi":"PBI-B","sprint":null}]}
  ]
}
```

```sh
pm-agent --vault . scenario compare alternatives.json --id NOV-PLAN
pm-agent --vault . scenario show NOV-PLAN
pm-agent --vault . scenario review NOV-PLAN Swap
pm-agent --vault . scenario apply NOV-PLAN Swap --expect-review REVIEW_SHA256
```

All forecasts in a comparison use the same captured project, People, Iterations, Planning, Settings, locale and PBI versions. The report records each input path and SHA-256 and labels results as simulations. Each alternative includes role capacity and demand, PBI effort and assignments, and forecast signals such as later or unscheduled dependencies. A blocked alternative shows its diagnostic beside any valid alternatives. Saved comparisons in `.pm-agent/planning-scenarios/` retain the original results and require a new ID for a fresh comparison.

Create the comparison with the CLI, then open **F5 Planning → S Scenarios**. Select a comparison with Enter and use Up/Down to switch alternatives. The detail shows the selected simulation against the recorded schedule. Enter opens an application review. Scroll with PgUp/PgDn and press Ctrl+S to apply that exact review. The CLI uses the `review_sha256` printed by `scenario review` for the same confirmation.

The application review checks each PBI with the structured editor, verifies the combined forecast and rechecks the pinned planning and validation inputs before writing. If planning inputs changed, create a new comparison. If only validation inputs changed, inspect a fresh review. Applying the selected alternative updates sprint assignments and writes an English edit audit. The Plan-Report remains historical until `pm plan` is run.

An interrupted batch keeps a local recovery journal. Run `scenario recover` to finalize an application whose audit was committed or restore the previous assignments. A conflicting external edit leaves recovery pending for reconciliation. Forecast recalculation, scenario application and Vault backup require a consistent schedule.

## Scope

Planning supports individual reviewed moves, batch sprint scenarios and typed editing of existing planning inputs. Scenario capacity, dependency relationships, estimates and forecast dates come from the pinned records. Delivery workflows handle Change, UAT, Release and Benefit separately. Calendar-duration modelling and broader live-project evaluation remain future work. [Delivery workflows](Delivery-Workflows.md)

See [planning rules](../06_Delivery/Planning.md), [interaction controls](Interaction.md) and [implementation milestones](Implementation.md).

### Conditional work-package proposal in Chat

Use this optional path when a BRD has an open scoped decision and a proposal needs a conditional forecast. An operator translates the original pinned Markdown estimate source into a UTF-8 JSON sheet. The forecast does not infer that unanswered business decisions are irrelevant. Ordinary plans (including null or empty legacy `work_packages`) use the usual flow.

1. Set `version` to 1. Supply `parent` (the BRD path), `parent_sha256`, `source` (the archived asset path), and `source_sha256`. The BRD must already pin the source. Supply the ordered `periods` array, each with a unique `id` and a `capacity` object mapping role names to **net available thousandths of a person-day**. Supply `packages` in prerequisite order. Among independent packages, list order is priority: each package takes the first eligible period with enough remaining capacity for its role. A pending row describes this candidate only. To evaluate another priority, reorder independent packages and preview the sheet again. Each has the following fields:

   - `id`, `role`, `scope`, `exceptions`, and `prerequisite` are explicit single-line text. Describe the full scope, exceptions and business prerequisite. Mark uncertainties as open or unknown.
   - `state` is `satisfied`, `open` or `unknown`. `after` lists predecessor package IDs. Whole packages consume capacity in one period, strictly after their predecessors.
   - `independent_of` maps an open question ID to its exact current question-file SHA-256 **only when the operator has verified that this package is independent of that decision**. Leave it empty when uncertain. This does not answer or resolve the question. An unclear prerequisite, unmapped question, unscheduled predecessor or lack of capacity yields a pending row without a period.
   - `estimate` is the ordered O/M/P triple in thousandths of a person-day. `lines` maps `scope`, `estimate`, `dependency`, `periods` and `capacity` to one-based physical line numbers in the original source.

2. Preview with `pm-agent --vault VAULT forecast-input --file sheet.json`. Compare the full original and each question against the structured interpretation and forecast. Correct any unsupported interpretation before confirmation. Run again with `--review` in an interactive controlling terminal. Inspect the full question bodies, original source, scope, exceptions, prerequisites and proposed dispositions shown in this session. Enter the displayed confirmation phrase to record that interpretation; Enter cancels. The command rechecks the input and project pins under the workspace lock. Redirected stdin cannot confirm. This interaction does not establish identity or protect against processes controlling that terminal or writing directly to the account’s files. Receipts from older noninteractive versions require fresh terminal review. This shell-only action provides no approval for acceptance, baseline or scheduling.
3. Give Chat the receipt fingerprint and locators from the preview. The plan draft uses `forecast_version: 1`, `forecast_input`, the returned `work_packages`, and the BRD parent. Use the title `Conditional package forecast` and sole body line `# Conditional package forecast`. Chat must pin the affected questions, BRD and original. Inspect the complete generated draft, including each package's scope, exceptions, prerequisites and lines of evidence, before applying its separate review preview. Changing a pinned input requires fresh review.

This calculation handles ordered named periods and roles with supplied net capacities. It does not update formal planning inputs or reserve capacity. The operator verifies the interpretation of prose and net capacity; the program checks pins, states, dependency order, arithmetic and capacity consumption.

Use `## Estimates and assumptions` with `| Role | O | M | P |`. For in-progress and blocked work add `| Role | Remaining O | Remaining M | Remaining P |` in the same section. Only the first cell can also use the zh-TW role alias shown in `pm plan --help`. Cell edges are trimmed, case and order matter. Keep role values identical to People. Existing standalone estimate tables directly under the document title remain supported. Tables in unrelated sections and fenced examples are not estimates. A missing or empty estimate has `estimate_issue.kind=missing`. An unreadable attempt has `invalid` with a repair message. Neither contributes capacity or permits scheduling.

For each active PBI, inspect `forecast.items[].assignment_status` in plan JSON. An `estimated_unassigned` item has known effort but consumes no Sprint capacity. An `unestimated` item has no usable remaining estimate. Only `assigned` consumes scheduled capacity. Closed work is `inactive`. Keep role O/M/P estimates and dependencies on the proposed PBI, with null owner and sprint until an actual owner is known. Describe conditional sequencing and capacity in a separate advisory plan or use scenario compare. Simulation does not assign work. Recording the owner changes the comparison inputs: simulate again before review and application.
