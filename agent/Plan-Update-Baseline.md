---
type: "Reference"
title: "Plan update acceptance baseline"
language: "en"
---

# Plan update acceptance baseline

Use the native integration fixtures before any live comparison. The evaluation
runner (src/evaluation/stages.rs and checks.rs) observes model calls and
artifacts. A stage score cannot prove publication, durability or allocation.

| Boundary | Authority | Positive checkpoint | Matched rejection |
|---|---|---|---|
| Read to candidate | Exact path, digest and reviewed line ranges in grounding.rs | Original evidence and decision section | Stale source or neighboring section |
| Answer to publication | runtime/grilling.rs journal and confirmed receipt | One decision, sibling pending, ID or path roots | Prose alone, stale scope, wrong plan |
| Publication to projection | runtime/grilling/estimate.rs | Current expected value, no invented range | Historical QA or unverified total |
| Revision to preview | Pinned plan version, selected old wording and program-owned risk text | Whole candidate reviewed, old assumption visibly historical | Unknown selector, change to other fields, stale target |
| Confirmation to disk | draft_preview.rs, runtime.rs | Reviewed bytes once, reload same version | Changed asset, question, PBI or plan |
| Discussion | Pinned BRD, manual fallback and open order | Conditional windows only | Settled order or formal commitment |
| Projection to scheduling | planning.rs, schedule.rs and editing.rs | Separate owner, role range, capacity and dependency checks | Expected-only or stale estimates cannot authorize assignment |
| Execution | Current remaining role effort, preserved original scope | Valid progress keeps original receipt | Changed scope or original range requires review |

Run from agent with an isolated configuration and loopback allowed.

    cargo test --locked --offline --test integration -- partial_estimate_review standalone_delivery_discussion joint_scope_only
    cargo test --locked --offline
    cargo fmt --check
    cargo clippy --locked --offline --all-targets -- -D warnings

The partial test covers legacy combined and split decisions, both orders,
reopening and interrupted publication. Check plan bytes and version, question
identity and hashes, published line, pending count, known effort, nullable
total and assigned count. Preview alone earns no write credit. Never infer
a schedule from a draft or execution from design coverage.

For live comparisons freeze binary, fixture commit, language, mode and START.
Separate replay of a published checkpoint from fresh participant-only cases.
Record author calls and first errors, reviewer dispositions, interventions,
saved paths and hashes, validate, coverage and plan output. Count an unreached
stage separately. Keep grading data outside the Vault. Never reuse a live
response as a CI oracle.

Priority gaps are conflicting old applicability wording and loss of pending
state across projections. Demand from prose needs verified scope and units
before comparison. Do not infer business calendars or staffing from a range.

## Revision protocol

After a partial publication only, the session supplies a pinned
`@append-reviewed-estimate-risk` call. Keep the original form if no wording
is stale. Otherwise append a newline to its content followed by a JSON
array such as `[ [3,"Applicability not confirmed"],[9,"Scope cost unknown"] ]`.
Use one exact plain clause per nonempty body unit, up to 16 distinct units.
The program qualifies the retained words as historical, renders the receipt
and pending risk, and submits the entire next version. Reviewers must reject
misleading selections. Review the diff before applying. A selector is never
evidence or permission to change effort. Tables and links are outside this
operation. If the plan or evidence changed, review current inputs anew.

## Conditional capacity control

Run `cargo test --lib conditional_manual_fill_capacity` and
`cargo test --lib partial_estimate_review_captured_plan_units`. The latter
keeps the original two synthetic statements with sanitized link targets.
For the former, G3 lines 3 and 5 are manually transcribed into structured
inputs. The shared capacity formula and balance give 56–89 development
person-days against 80.58 available, high case short by 8.42. This is for
manual fill in March–June only. It establishes no June 28 fit, July funding,
QA effort, delivery order or approval. Live extraction from prose remains
subject to evidence review. The calculation control cannot certify it.
