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
| Citable plan report | planning.rs and tests/planning.rs | Report bytes bind exact planning inputs, effective estimate state, business as-of and deterministic forecast. Wall time stays in the command result. | A no-op preserves the exact citation. Even a change hidden by rounding invalidates it. The first rebuild of a legacy timestamped report changes its hash once. Review older pins explicitly. |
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

## Conditional comparison in a discussion draft

The optional structured input is an operator-supplied synthetic scenario,
not a formal estimate. See `tests/fixtures/development-window.txt` for the
one-line JSON content of an archived Markdown asset. The test transcribes
the G3 inputs above, independently of the unmodified participant run.
Use explicit equal per-developer FTE and monthly absence, consecutive months
from start_month, per-month workdays and distinct development demand ranges
in person-days. Never infer missing fields, QA work or future availability.

In a new advisory_only delivery_plan draft under 09_Operations, use version
1, one current draft BRD parent, capacity_source pointing to the archived
asset, and capacity_question pointing to the resolved BRD Question. Pin
all three and the published answer. The condition must be the exact short
plain decision text. The application adds the comparison before review.
The reviewer checks the generated unit against both the structured source
and the published decision section. Preview and confirm the complete diff.
No structured input means no generated comparison. Normal prose still goes
through ordinary review. The output never changes pm plan or assigns work.

Run `cargo test --test integration conditional_capacity_discussion` for
ordinary and unresolved-order cases and `cargo test --lib discussion_comparison`
for malformed inputs. Check persisted bytes, not just a reviewer response.
