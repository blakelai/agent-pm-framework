# Offline replay of ordinary Chat on 8693949

The four scripted runs completed. Both protocols produced the same saved bodies after replacing generated Question IDs, the same ordered document paths and versions, and equal call counts, validation counts, coverage rows, native forecasts and exit codes. Each run used a new Vault. These results measure fixed tool and interaction behavior. They give no score for autonomous authoring, independent human semantics, product execution or UAT.

## Reproduce

Check out fixture `6d6fab7995540f5da5f5f31f98c5277ac0d6a3b0` (tree `0fffcf8170f80714a8578a0add63613f1638492c`). Run the [fixture commands](../../README.md) with the macOS arm64 package built from framework `86939497959618c5af5a4843972c9ae4ccc8d38b`.

- pm-agent 0.2.10 binary SHA256 `d81055533dca5c9e39ddc775f732a17d62e69a9891b6dc1b293010d8ad831017`
- Package ZIP SHA256 `a12fcdb529c803d602eba80923b2f4831285eedafbf35f86b29d988b960f9f71`
- The disposable provider served only loopback HTTP at 127.0.0.1 on an ephemeral port under /v1 with fixture-model, tools enabled and max_steps 128. No live requests, reported tokens, MCP or remote source access. The isolated reviewer uses fixed line mappings. No real reviewer model ran.
- Preflight passed B-FULL, B-PARTIAL-FRESH and G, including repeated imports and a changed-input control on a separate copy. Partial estimate Chat, historical owner simulation, assisted partial resume and TUI are **not_run** in this suite. The full estimates cannot establish the partial-estimate behavior.
- Each JSON is the corresponding result.json. The nested setup record ends before Chat. The top-level events and gates cover Chat and final audits. Each assessment lists the unit ID, classification, inclusive source ranges and applicable Question IDs. The cited index holds file hashes. The documents contain actual saved bodies with full-file hashes. Generated IDs, times and hashes of files containing them vary across runs. Raw session data stays local.

| Run | HTTP requests including reviews | Author tool calls | Supported saves | Text / defer | Publish approvals | Validation errors / warnings | Native plan exit |
|---|---:|---:|---:|---:|---:|---:|---:|
| [Responses B-FULL](responses-B-FULL.json) | 79 | 64 | 14 | 2 / 0 | 2 | 0 / 11 | 0 |
| [Chat Completions B-FULL](chat_completions-B-FULL.json) | 79 | 64 | 14 | 2 / 0 | 2 | 0 / 11 | 0 |
| [Responses G](responses-G.json) | 35 | 30 | 4 | 2 / 1 | 1 | 0 / 6 | 2 |
| [Chat Completions G](chat_completions-G.json) | 35 | 30 | 4 | 2 / 1 | 1 | 0 / 6 | 2 |

All 36 saves had separate synthetic operator preview approvals. All 52 interactions used inspect and the corresponding response ID. No manual Continue, retry, denied call, rejected tool or failed tool in these four runs. Native validate, trace and coverage exited zero in all four. The expected Greenfield native planning failure is recorded separately below. During harness development an asset ID read required the returned path, strict review required nullable fields, repository search needed a literal and a blank line broke estimate parsing. Only fresh runs on the recorded fixture commit count here.

## B-FULL

- **Pass** for intake, glossary, EVD-B1 and snapshot evidence. BOOKING revision `38a303b6d55b1881fd742526dca52769c6a065b7` contains the Wiki claim at Receipt.md line 3, payload at src/receipt.py line 4, actual rendering at line 11 and test expectation at tests/test_receipt.py line 6. The conflict concerns this snapshot only.
- **Pass** for checkpoint A. The reply at request 23 authorized blank first print alone. Publication at 25 preceded BRD adoption at 29. The PRD, REQ, proposed development and QA items and TC were saved in order. Request 44 recorded TC-PRINT v1. Its third scenario checks 未編號, no backfill and unchanged room/time. Blank reprint remained pending in the BRD and PRD. Coverage showed three AC per PBI with no fourth mapping.
- **Pass** for checkpoint B. A separate reply at 47 and publication at 49 preceded revised BRD at 54. Revised PRD, REQ and PBIs preceded TC v2 at 74. Its fourth scenario checks blank reprint, unchanged room/time, no new case and no backfill. One current TC covers all eight declared links to REQ-PRINT across two PBIs. No test execution, release or formal readiness is implied.
- **Pass** for conditional forecast. PLAN-PRINT at 78 and native unassigned rows agree on development 2.0 and QA 1.0 person-days. A capacity 1.2 leaves a 0.8 shortfall. B development 2.4 and C QA 1.6 permit a conditional Jan 22 handoff. Neither package consumes assigned capacity. Warnings retain evidence review, unknown ownership and draft status.

## G

- **Pass** for intake, glossary, EVD-G1, partial BRD and separate adoption. The operator deferred retention and live-data admission at 16. BRD v1 at 19 preceded the pilot and waitlist replies at 21 and 23. The consolidated publication at 25 kept the deferred question open. BRD v2 at 31 and advisory PLAN-CLASS at 34 retained the same pending Question hash. Both BRD versions and the plan returned partial readiness. Trace still reports the blocker.
- **Pass** for the conditional roadmap. March through June covers synthetic rehearsal and a two-class June 28 target. July and August are optional. The plan keeps manual waitlist work distinct from unresolved automation and gates production data. Development demand 56–89 person-days against 80.58 leaves 8.42 high-end exposure. QA and analysis effort are unknown. No downstream product designs were requested or scored. Coverage was empty.
- **Partial** for forecasting. The saved analysis is available. The native forecast itself was blocked, exit 2, forecast null, “Planning is not configured: add periods to 06_Delivery/Iterations.md”. No fictitious periods or staffing were installed. Warnings retain the pending dependencies, evidence review, draft status and ownership follow-up.
