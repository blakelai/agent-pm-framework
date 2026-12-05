---
id: "PLAN-CONFIG"
type: "planning_config"
as_of: null
language: "en"
title: "Rolling forecast rules"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Rolling forecast rules

## Forecast inputs

Set `as_of` to an ISO date (YYYY-MM-DD). Supply actual iterations and remaining Workdays and Absence after that date. Use [People](People.md) as the sole capacity input, and use supplied holidays and consumed hours. Empty starter inputs leave the forecast unconfigured.

- `proposed` and `ready` use original O/M/P. `in_progress` and `blocked` require a separate Remaining O/M/P table from fresh estimates of the remaining work. Percent complete alone cannot establish remaining effort. `done` and `cancelled` consume no future capacity.
- Unscheduled PBIs use `sprint: null`. Leave unknown estimates blank and use zero only for no effort. Missing scheduled estimates block forecasting.
- Use `ready_after` for external readiness and `due_date` for required delivery. Leave unknown dates open.

## Calculations and output

- Sum a person's FTE across roles and projects in each Sprint. Keep it within their available proportion and at most 1. Use consistent remaining Workdays and count only this project's rows in its capacity.
- Capacity equals `(FTE * Workdays - Absence) * Focus * (1 - Reserve)`. Absence is allocated person-days. Count each allowance once.
- Expected three-point effort equals `(O + 4*M + P)/6`, measured in person-days of effort. Calendar duration depends on allocation and dependencies. A probability forecast needs comparable historical delivery data and explicit assumptions.

The tool checks windows and dependencies. Review critical paths separately. Preserve English parser-consumed headers. The generated Plan-Report uses `document_language`.
