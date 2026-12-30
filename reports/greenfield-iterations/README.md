# Greenfield iteration forecast

**Native capacity passed. Delivery forecasting remains partial.** With G3 defaults, `pm plan` now exits 0 and saves a forecast with four periods and twelve role capacities. The [earlier unconfigured run](../8693949/README.md) returned exit 2. The June 28 two-class pilot is conditional. The upper development estimate exceeds available capacity by 8.42 person-days before sequencing or QA constraints.

## Capacity and exposure

As of March 1, 2027. The fixture starts the next day and uses monthly periods. It assumes all 19 June working days are available through June 28 inclusive. These are synthetic defaults. No calendar or allocation is assumed from July onward. Two developer slots each contribute 0.75 FTE, QA and analysis each 0.5. Each uses G3 workdays, zero absence, focus 0.8 and reserve 0.15, with no second holiday deduction.

| Period | Workdays | Dev PD | QA PD | Analysis PD | Cumulative dev PD | Gap to 56 | Gap to 89 |
|---|---:|---:|---:|---:|---:|---:|---:|
| Mar 2–31 | 20 | 20.40 | 6.80 | 6.80 | 20.40 | 35.60 | 68.60 |
| Apr 1–30 | 19 | 19.38 | 6.46 | 6.46 | 39.78 | 16.22 | 49.22 |
| May 1–31 | 21 | 21.42 | 7.14 | 7.14 | 61.20 | 0 | 27.80 |
| Jun 1–28 | 19 | 19.38 | 6.46 | 6.46 | 80.58 | 0 | 8.42 |
| Total | 79 | 80.58 | 26.86 | 26.86 | | | |

The operator analysis sums the five [G3](../../participant/greenfield/Inbox/G3-規劃資源.md) development ranges on line 5 (12–18, 18–26, 10–16, 8–14, 8–15). The low case fits by the May cutoff on aggregate capacity alone. The high case requires reducing scope, adding capacity or deferring the pilot. The saved roadmap proposes synthetic prototyping, core registration, manual waitlist integration and a June rehearsal. Reassess test and analysis demand by May. Gate actual resident data on retention approval and pilot admission.

Native [planning.rs](https://github.com/blakelai/agent-pm-framework/blob/86939497959618c5af5a4843972c9ae4ccc8d38b/agent/src/planning.rs#L650-L656) takes demand from managed PBIs. G3 supplies no most-likely values, confirmed expected effort or detailed backlog. The native items list is empty and known_remaining, total_remaining and pending_items are zero for this empty set. These totals cannot establish zero project demand. The range comparison is a separate calculation against actual native capacity. QA and analysis effort and handoff date remain unknown. No new assignments or detailed PBIs were added.

## Evidence and reproduction

Run the [fixture commands](../../README.md) on fixture `0b69c536d8b74df6b61da77c16fb40973914569a` (tree `f416fa84b8c2e7d6088ec9376821bb76b50eff27`) and framework `86939497959618c5af5a4843972c9ae4ccc8d38b`. The macOS arm64 pm-agent 0.2.10 binary SHA256 is `d81055533dca5c9e39ddc775f732a17d62e69a9891b6dc1b293010d8ad831017`. ZIP SHA256 is `a12fcdb529c803d602eba80923b2f4831285eedafbf35f86b29d988b960f9f71`. Use isolated loopback fixture-model, max_steps 128. Each case used a new Vault. Native JSON replaces the local output root with $OUT. Each result records the original report hashes, approvals, saved bodies and evidence. Assessment rows contain unit ID, classification, inclusive source ranges and applicable Question IDs.

| Scripted run | Requests incl. reviews | Author calls | Reviewed saves | Validate errors / warnings | Native plan |
|---|---:|---:|---:|---:|---|
| [Responses G](responses-G.json) | 36 | 31 | 4 | 0 / 6 | [exit 0](responses-G-native.json) |
| [Chat Completions G](chat_completions-G.json) | 36 | 31 | 4 | 0 / 6 | [exit 0](chat_completions-G-native.json) |
| [Responses B-FULL](responses-B-FULL.json) | 79 | 64 | 14 | 0 / 11 | exit 0 |
| [Chat Completions B-FULL](chat_completions-B-FULL.json) | 79 | 64 | 14 | 0 / 11 | exit 0 |

Both protocols returned matching forecasts, checks and saved bodies after normalizing generated Question IDs. In G, setup, the Chat pm tool and final CLI forecast matched. Deferral at request 16 preceded partial BRD v1 at 19. Two scoped answers led to publication at 25, adoption at 31 and partial PLAN at 35. The original open data gate stayed pinned. Warnings retained unresolved dependencies, evidence review, draft and ownership follow-up. Brownfield retained eight current AC links and 3.0 unassigned person-days. All validate, coverage and trace exits were zero. No tool errors or manual retries occurred.

Preflight passed G, B-FULL and B-PARTIAL-FRESH. Reapplying G bootstrap changed zero files. Six in-memory negative controls rejected missing periods, zero capacity, false assigned effort, a late cutoff, duplicate roles and empty capacity. Synthetic operator actions used exact interaction IDs. Live model capability, independent semantic review, detailed partial estimate Chat, TUI, product execution and UAT were not exercised.
