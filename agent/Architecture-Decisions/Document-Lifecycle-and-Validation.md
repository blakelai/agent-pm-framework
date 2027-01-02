---
type: "Reference"
title: "Document lifecycle and validation"
language: "en"
---

# Document lifecycle and validation

Accepted target design for contributors. This decision stays outside Vault governance and model instructions. The existing draft lifecycle, trace graph and grounding checks implement parts of it. The migration matrix distinguishes this change from future work.

## Lifecycle

Use the existing Draft Lifecycle for BRD, PRD, REQ, PBI, TC, Plan (Delivery Plan) and version-managed glossary, design and contract documents. Specialize content constraints only. Start at v1. The program rejects stale predecessors and advances the version exactly when effective content or supporting basis (including evidence) changes. Preserve approved immutable history, exact pins, review history and receipts. Determine confirmation by operation risk and authority across document types. Always enforce mandatory confirmation. Publish new upstream versions independently and flag consumers for reassessment without cascading edits or automatic repinning. Preserve current operational status and sprint field behavior pending a separate decision.

## Validation and execution

One deterministic validation module owns shared predicates and typed diagnostics. Its interface answers separate questions about saving, review and downstream readiness. A partial or conditional draft can be safe to save while lacking readiness or approval. Report the affected artifact, field or material decision, stage and exact repair operation. Check structure, identity, scope, predecessor, provenance, protected state and freshness even for partial work. The independent pm validate audit applies the same predicates across the whole Vault including external Obsidian edits. Unrelated existing errors must never become global write blockers.

A rule needs an operation scope, proof basis and enforcement action. Changing severity alone cannot turn historical evidence into current proof.

| Rule | Operation scope | Proof basis | Enforcement |
| --- | --- | --- | --- |
| Whole-Vault health | All records, including external edits | Recorded, with a separate freshness assessment | Report historical validity and current reassessment independently |
| Candidate readiness | Proposed record in the overlay | Current inputs and pins | Reject stale proof for new work |
| Upstream revision | Other records before and after the overlay | Recorded, with a snapshot of previously valid inherited consumers | Compare diagnostics by file, code, message and occurrence count. Allow a newly stale inherited link to remain for reassessment without rewriting it. Never excuse a newly introduced unrelated error or promote pre-existing invalid proof |
| Completion | Recorded done state versus a new transition to done | Historical execution evidence versus currently applicable proof | Preserve recorded completion and require current valid execution and freshness for the transition |

1. Receive the candidate, operation scope and exact pins.
2. Preflight before spending a reviewer request. Code enforces deterministic invariants. Derive canonical hold IDs, scopes and rendering from verified sources. Never infer authority or silently rewrite substantive statements.
3. When required, independent semantic review assesses meaning, evidence and authority. Return supported, revise_draft for author correction, or needs_clarification for a material authority decision. Invalid responses are execution contract errors. Correct only the affected units and bound retries to unchanged candidate, policy, evidence and execution identity. Keep exact evidence checks. A supported statement and an unknown held issue can coexist when genuinely disjoint.
4. Apply existing preview and confirmation rules, recheck exact pins and commit atomically under guards.
5. Persist exact receipt, version and freshness. Publication alone does not establish adoption. Task Runtime verifies pending relevant targets, schedules work, hands off context, verifies completion and resumes the original Workflow Goal. Never report completion for missing work.

Use one traceability graph. Declare immediate typed edges and cite claims by source_id with inclusive line ranges. Link TC to AC first, derive REQ and BRD through the graph and require recorded execution proof. Preserve historical semantics and read-only legacy records where proof is missing.

## Implemented in the v0.2.10 candidate

For a BRD with an empty evidence list, preflight returns possible EVD records when an exact original pin identifies a unique claim or the author already cites a matching claim. Read the claim before linking its ID in `evidence` and pin both records. Original bytes alone cannot prove which claim applies. Partial saves, including drafts that omit evidence or lack a project glossary, can report `readiness.status = partial` and the fields to repair. Run `pm validate` for the full audit.

Resolve each pending Question independently against the target and typed lineage. For a direct PRD question, record the PRD path and leave its BRD unchanged. For inherited scope, verify the original Question pin and one matching row on every intervening record through the furthest registered ancestor. Keep other ancestors outside that check. The same draft can carry both kinds of scope. Preserve type constraints, including the owning PBI for a covered AC. An unknown line cannot count as a test instruction or execution proof.

For managed design drafts and conditional delivery plans, require one visible linked line per held scope with the exact words outside the link. For a split, verify the current sibling and recover the outstanding words from the original Question’s section of its pinned publication. Candidate preparation, commit recheck and native audit share the rendering check. A native `PENDING_DECISIONS` error detects removed, duplicate and unlinked holds after external edits. A valid link establishes no semantic support. The reviewer must classify the line as unknown without evidence or decision adoption. A `PLAN_HOLD_SCOPE` result gives the verified scope and path to use before review. In a reviewed packet, `plan_holds` identifies linked candidate units. If the reviewer incorrectly accepts an unresolved scope, the existing single contract repair allowance applies to the same pinned packet.

### Applicability of open Questions

A missing range manifest means the coordinates are unknown. It never opts a document out of a hold. Discover referenced open clarification Questions from sources, evidence paths and ranges. Check each applicable direct or inherited Question against one current source pin, its pending row and its visible scope. An applicable open row without a matching pin is invalid. A historical estimate risk addendum outside the discussion contract can retain its warning after closure. An open Question still triggers the full check even if the advisory flag was removed.

A native audit can also detect stripped references from a verified completed Document v2 save for the same path, ID, type and version, while the original Question remains open at the recorded hash. This optional read-only check recovers only public paths. It cannot authorize a claim or replace a missing pin. Vaults without local history still use public provenance. Where neither public provenance nor such a receipt survives, an open Question alone cannot establish that a historical document incorporated it. Never backfill evidence or apply a receipt across revisions.

### Evidence coordinates and replay

For author citations and reviewer evidence the two endpoints denote an inclusive set of one-based physical lines. Prefer ascending wire order. Normalize reversed endpoints against the same immutable source. Check each original quote, digest, length, scope and authority before using it. In one assessment and one source, 19–23 plus 22–26 denotes exactly 19–26. Keep disjoint spans separate. Never use a union to acquire decision authority, satisfy an exact marker or bridge two pinned intervals. Keep valid components when a joint quote would exceed a pin or length limit. Retain the original reviewer response and reproduce the canonical result during replay. A completed historical repair chain still requires its original conflict marker and matching bytes.

An invalid coordinate is a failed review contract. Report the affected coordinates together. One eligible mechanical reassessment can use the existing operation allowance after checking evidence, execution, authorization, steering and remaining budget again. No repairs for transport failures or to overturn a valid verdict. On exhaustion keep the candidate and diagnostic in the private observation. Return a rejected, unapplied result to the author for independent work. Identical repeated submissions remain bounded. A valid revision request goes directly to the author even if the reviewer sent its endpoints in reverse order.

### Domain context readiness

A versioned draft BRD, PRD, requirement or unscheduled proposed PBI can lack a defined context. Both clarification modes expose this as a partial draft and a CONTEXT warning during inventory. Strict validation still counts warnings. Owner checks remain mode-specific. Missing context blocks formal readiness, promotion and checks on required dependencies. A declared context must resolve uniquely, and the author must pin the actual glossary. Invalid list shape, unknown or ambiguous references and unapproved terminology on an approved record remain errors. No placeholder glossary or automatic context selection follows from the diagnostic. Inspect the context map and sources, establish clear domain terms with evidence and ask only when a meaningful ambiguity affects the work.

## Document review v3

Ordinary Chat prepares the exact structural candidate once per check. `Runtime::prepare_document` uses the scoped dependency graph to choose ordinary or provisional rendering. A structural error ends preparation. The same entry point runs before a mechanical repair, at preview confirmation and under the write lock. Compare the complete packet, base and applicable baseline before allowing the atomic replacement. Preserve the operation receipt for reconciliation. Neither a review nor a publication silently advances other files.

The write overlay compares inbound and outbound diagnostics with their prior occurrences. Inspect the rendered record with the same current-proof predicates used by the native audit. A successful `ValidationReport` identifies the subject, candidate hash, related records, severity, proof basis, required review, downstream gaps, blocked operations and consumers to reassess. Hard errors reject before review. Save eligibility applies only to the proposed draft and still requires applicable review and confirmation. Partial readiness, semantic support and formal approval are independent. A failed inventory does not establish readiness.

Resolve the Question identity from its current unique record, including its hash, declared IDs and exact paths. Keep planned absences. Only direct membership grants adoption. Dependency reachability adds checks. Resolve split scope against the original and the pinned published sibling. Build pending rows from the applicable open inventory and require exact current pins. For a held BRD or conditional delivery plan, require one visible linked unknown line per scope and independent support for separate assertions. Reject missing or repeated scopes with the verified path and wording. A publication can remain pending on one target after another target reflects it.

The packet carries `contract: document_v3` and Authoring Standard v11. Hash the policy, schema, packet, source inventory and computed line eligibility together. A reviewer sees the candidate and numbered evidence without author history, private answers, author methods or operational tools. `eligible_ranges` contains inclusive intervals for each source. Intersect the author's original pins with verified decision sections. Empty means context only. Preserve interval boundaries even where separate pins overlap. Check every original span before normalization. Mark adoption only on supported units implementing the applicable conclusion.

A supported assessment and a separate finding used to disagree about the same unit. This also hid valid defects on other units. Decode the raw document_v3 arguments with unique member names in every JSON object, including nested evidence. A duplicate is a JSON failure before schema validation, repair or semantic judgment. Retain the original response and the historical decoder for pre-v3 receipts. Use one closed response with `checked_sources` and `units`. Keep the source inventory explicit. Require every source ID and every unit ID exactly once. The reviewer returns one status, a reason and evidence per unit. An issue status names the next action. The reason explains what to change or which material choice is needed and why. There is no independent action, findings list, overall verdict or question on the wire.

Normalize one schema-checked response into the shared proof checker. Only supported units can apply published decisions. Structural and unknown units require empty evidence. Validate every supplied span, even on a negative unit. Preserve independent revisions and decisions in the author result, attaching each exact candidate line. One material decision determines the overall disposition without discarding corrections. A malformed response has no semantic verdict. Only isolated eligible mechanical defects may consume the existing single repair allowance. Preserve the raw response and the policy-bound receipt.

The reviewer checks submitted units. The author compares the requested outcomes with current published scope, reflected changes and outstanding choices. Do not infer adjacent behavior from an approved exception. An origin-only enabler describes verifiable technical work without inventing a product requirement. The same product AC and TC lineage rules continue to apply to product behavior.

Completed `document_v2` packets through standard v10 and untagged earlier packets retain their original policy, schema, decoder and replay checks. Unchanged v10 proof stays attributable to v10. Do not claim a fresh review or advance a design version because the wire changed. New submissions and pending operations require current authority. No Vault or session rewrite is required.

Regression coverage uses both provider protocols and native submission. Check conflicting old fields, duplicate units, missing sources, invalid nulls, unsupported structural evidence, simultaneous correction and decision, retained unknowns, strict optional adoption fields and historical replay. Check handoff against independent choices and separate publication and adoption receipts. Fixed responses test the contract, not autonomous discovery.

## Migration and acceptance matrix

| Routes | Scope | Proof |
| --- | --- | --- |
| Ordinary write_draft and selected decision create/revise | Share targeted metadata and held Plan checks now | Incomplete versus ready lineage, stale pins, independent holds and exact receipts |
| pm validate | Reuse targeted predicates now, retain full audit | External edits and unrelated prior errors |
| PBI New/Edit in editing.rs | Later, share equivalent write and version contract | Editor parity and unchanged revisions |
| Source renewal, forecast input, decision scope/adoption | Later, share applicable predicates | Authority, freshness and resumption |
| Trace, impact, inspect and fingerprint | Later, converge remaining graph consumers | Historical proof and downstream reassessment |
| Actual material reviews, decision publication, TestRun, UAT, Release, Benefit and computed pm plan reports | Keep domain authority separate, share safe primitives only | Protected routes and compatibility |

Require stable offline replay through both provider protocols, independent review and then real Brownfield and Greenfield acceptance. A universal writer and migration of every adapter are outside this slice. Deviations require an explicit design decision and regression proof.

## Document Authoring Standard v1

The packaged standard owns the shared meaning of a reviewable unit, evidence, uncertainty and document purpose. Keep the core and short type clauses together. The write tool offers every target on every turn, so its contract carries the core and the compact type index before a model can batch its first write. The isolated reviewer receives the identical core and the candidate's clause. Long method instructions remain on demand. The author owns missing outcomes and human questions. The reviewer assesses submitted units and never fills in missing authority. Native code owns paths, identity, pins, version, lineage, estimate syntax, readiness and approvals.

Bind the selected text digest into the review packet and therefore the authorization fingerprint. Rebuild it with the candidate before commit. A completed pre-standard review keeps its frozen policy for replay. A policy change alone neither rewrites unchanged bytes nor proves current support. Historical proof cannot authorize a pending write under different instructions.

A discussion plan is a conditional draft with one BRD parent and no scheduled items, forecast contract or assignment. Prefer an advisory delivery_plan for new work. An existing plain plan with this same shape retains its identity and type. Resolve its purpose from structure for both review and audit, including the original parent in lineage, without retyping or granting approval. A scheduled plan or computed forecast cannot gain this treatment by claiming advisory status. Apply the same current Question and decision pins to each affected document independently.

The estimate table is the only numeric source for ordinary three-point estimates. Forecast, editor and audit share its exact row span. Adjacent prose is outside the span. Ambiguous rows, duplicate roles and invalid numbers require correction. Missing estimates remain unknown. A parsed estimate gives neither assignment nor a commitment.

## Conditional plans and Document Authoring Standard v2

Classify a provisional plan from the whole record. An advisory flag or forecast version alone establishes no exception. Discussions require one BRD and no assignment, scheduled items or package fields. A separate unassigned proposal must pin the open scope and the verified decision for the same proposed work. A package forecast needs the exact operator receipt, the confirmed BRD and its outstanding ledger, original input and complete locators. Verify the calculated text by rendering it again. The confirmed parent ledger preserves historical package inputs whose Questions were not separately repeated in the BRD source list. An unrelated change or closed historical record grants no new authority.

Standard v2 adds conditional clauses for capacity and package inputs and moves provisional test evidence into the testcase clause. The author sees the compact index before choosing a target. The reviewer sees the core, the document clause and only applicable input clauses. The selected bytes determine the authoring digest. The packet, protocol instructions and tool schema determine the full review fingerprint. Keep response formatting separate from shared acceptance rules.

Before changing a released standard, freeze its effective text, conditional additions, schema and packet instructions. The v1 snapshot in `src/grounding/document-v1.json` reconstructs completed proof only. A v1 packet had a selected digest and no version field. Reviews created under v2 carry an explicit version. A pending approval cannot replay prior instructions. The managed evidence policy carries the handoff check through Vault initialization and reviewed upgrades. Preserve local edits through the normal conflict procedure.

## Editable holds and generated package forecasts

Standard v3 scopes the linked unknown line to editable drafts. The author submits only the fixed `# Conditional package forecast` body heading for a confirmed package forecast. Native code renders the body from verified input and the BRD ledger. The reviewer checks those generated units, original evidence, pending conditions and calculations without asking the author to add links to generated text. Confirmation grants no decision or delivery approval.

The frozen v2 standard retains its exact selected bytes and capacity instruction. It shares the immutable v1 reviewer, schema and decision annotations. The frozen v3 snapshot shares this bundle and preserves its separate standard. The frozen v4 standard retains its exact selected bytes and the same immutable reviewer bundle. New reviews bind v5. Pending previews must still match the originating standard, packet and input. Completed v2 proof remains historical.

## Document claims and evidence resolution

Markdown owns the statement, OKF attribution and document version. A claim
identifies one reviewed unit within a document. An assessment classifies the
unit in the context of the whole candidate. Neither a positive assessment nor
a published conclusion proves delivery, implementation or formal approval.

Keep immutable, portable JSON snapshots under `01_Sources/Claims/`, outside
the knowledge inventory. Address them by the SHA-256 of the document ID and the digest of the
serialized proof. The page records the exact Markdown digest. A snapshot contains statement hashes and line locators, public support
edges, classification, revision and receipt fingerprints. It carries no
transcript, private answer or model rationale. Preserve predecessors. Allocate
identity in the program, carry a unique unchanged unit across movement,
advance its proof revision when the proof or context changes, and retire
unmatched identities. Ambiguous edits get new identities. Never infer semantic
equivalence by similarity. Reassess the complete candidate on substantive
edits, including headings and adjacent qualifications.

The writer stages immutable proof under the same lock before replacing the
Markdown. Markdown selects a snapshot and the completed save receipt authenticates
it. Neither an orphan snapshot nor a copied JSON file grants authority. Verify
the exact receipt, policy, document, current sources and upstream proof before
reuse. A missing local trust anchor leaves the portable evidence inspectable
but unverified. Retain historical documents without backfilling provenance.
External edits remain possible. A mismatch requires review and cannot refresh
a dependent by association. Only the affected graph loses eligibility.

Anchor the document ID, version and normalized design digest in the completed
local receipt. Compare against it even on recreation. A changed design advances
the version, while an identical recheck can restore proof at that version.
For earlier receipts without this anchor, require the authenticated predecessor
snapshot before writing. The version floor alone never restores support.

Source reads, typed claim and decision handles converge on pinned ranges.
Only a reviewed, current, explicitly cited upstream unit on the typed lineage
can support derived behavior. Resolve the same typed parent for a decision
and an inherited claim before indexing a new child, including a discussion
plan's BRD. Structural lines can accompany a supported unit but cannot prove
a claim alone. Unknown or uncovered lines break the eligible interval. The independent reviewer decides whether it
actually entails the proposed assertion. A pending sibling imposes no blanket
original-only rule. A new exception, estimate, decision or expanded scope
still needs appropriate support. Keep the AC-first test rule and all adoption
checks. Author and reviewer share the same versioned policy. A changed policy
invalidates pending authority and leaves completed evidence historical.

This extends the [OKF profile](../../90_Agent/OKF-Profile.md) with local proof
storage. [OpenWiki grounded claims](https://github.com/langchain-ai/openwiki/blob/main/openwiki/concepts/grounded-claims.md)
informs identity and reconciliation. PM decisions and readiness remain native
domain responsibilities.


### Verification and interruption

Starting with v4, the standard permits inherited assertions from supported units on the direct
typed parent. Every nonblank line in an inherited interval must be an
eligible assertion or an independently classified structural unit. At least
one supported assertion is required. Do not bridge an unknown, a new claim or
a gap in citation authority. Include the direct claim revision and original
span frontier. Resolve a decision through its published Question and exact
conclusion. Check that scope again for the child. Current snapshots use the
selected standard digest. Complete prior packets retain the policy under
which they were reviewed.

The transaction that completes a native write records the immutable snapshot
digest in the document ledger. Pre-replacement interruption can leave an
unselected object. Interrupted replacement without a completed receipt stays
unverified until reconciled and reviewed. A human observation cannot mint
a review. Resume after a recorded save returns its receipt without another
write. Preserve the prior snapshot when rechecking identical bytes. Recheck
without a design change retains the Markdown version. If Markdown was edited
outside the application without advancing the design version, compare the
normalized design with the last verified snapshot on submission.

Verify at the CLI boundary with both provider protocols. Cover a supported
parent assertion alongside local and inherited holds, a separate material
finding, confirmed split adoption through one decision handle, fresh reads
after external changes, a copied snapshot without its local receipt, and a
modified proof. Inspect the generated document and verify the saved edges,
not just a preview.

### Scoped design evidence (standard v5)

A parent path selects context. Only a current supported claim on that edge
can carry an assertion. Resolve every typed edge and verify its pin before
deduplicating shared ancestors. An open Question follows the branches that
actually depend on its target. Recording an open scope never grants its
answer, and a sibling requirement cannot supply another AC's proof.
A raw parent range and a claim handle can both carry a verified decision.
For a raw range, require a matching read receipt on the selected claim,
its exact published body and Question pins, and direct target membership.
An adjacent claim outside that range grants nothing. Recording a decision
as reflected still requires reviewed implementation and an actual save.

For a test case, resolve each covers_ac through its owner and exact physical
declaration to the mapped requirement. The application verifies current
receipts and ranges for inheritance. The reviewer decides whether natural
steps and observations faithfully implement that expectation. Extra rights,
new audit behavior and execution results require independent evidence.
Wholly inherited cases need supported citations for every selected AC.
A direct original remains eligible on its own merits. Neither a template
token nor acceptance mapping alone proves a test design or execution.

The same selection applies before and during a hold. Reviewed acceptance
lines come from the portable claim snapshot anchored to the native receipt.
The earlier literal intent grammar applies only to earlier packet contracts.
Completed v4 packets retain their interpretation. Prior parent proof may
contribute only under equivalent selected rules and current scoped checks.
A new review and an unchanged historical receipt remain distinct.


#### Positions and pending scope

The Markdown parser locates each AC label in the original body, before
removing comments or ignoring examples. The review packet and claim snapshot
use the same nonblank line sequence. A literal example with identical text
occupies a separate unit and cannot take the declaration's mapping. Recheck
recorded upstream edges against the actual label before issuing new evidence
handles. An old mismatched receipt remains history and requires review.

Walk each Question from its directly affected ancestors down the selected
edges. Validate the Question ID, title, digest, source pin and scope on
each branch before merging. Keep one visible hold and one ledger row per
Question. A single root uses `affected_path`. Multiple roots use the sorted
unique `affected_paths` array. A pre-existing singular anchor can identify
one verified root but never narrows the derived set. The full graph remains
authoritative. A test case verifies the owner's complete ledger and inherits
only branches selected by its own AC mapping.

### Original passages and calculations (standard v6)

A passage identifies a source version and inclusive physical lines. A synthesis (EVD) records an observation at its original locator. It remains optional. A reviewable BRD can cite the original passage directly. No lookup of unselected observations may change that result. Declared EVDs still require their own exact pins and originals. Omission and an empty list express the same selection. Downstream semantic reuse requires an exact supported unit with a current native receipt. A list, matching hash or graph edge alone cannot establish that support.

Chat and native submit resolve an extraction by its registered SRC identity and exact archived bytes. Reproduce intake extraction and compare the full representation before adding the original integrity pin. Only the submitted text interval is quotable. Recheck the pair on preparation, confirmation and proof reuse. Neither extraction nor intake establishes source review, visual interpretation or approval. Missing or changed inputs require reassessment of affected claims.

Allocation capacity is a derived calculation in person-days. Share the allocation parser, input checks and arithmetic with the scheduler. The packet binds the project, all relevant People rows and the exact Planning formula line. The claim records the derivation when the assessed unit cites all required rows and the formula. Only an applicable independently evidenced confirmation can establish the corresponding premises as confirmed. A settings edit or report confers no such authority. Otherwise the result describes a scenario. Nominal capacity does not consider calendar feasibility, demand or actual work. Require separate support for those claims. Keep the stricter confirmed package and capacity observation contracts intact.

Freeze v5 with its unchanged v4 reviewer and schema. Historical design claims retain only their previously eligible origins under matching frozen rules. New submissions use v6. Do not reinterpret a completed decision, manufacture a receipt or republish old Markdown on upgrade.

### Verified passages and calculation applications (standard v7)

An extraction has two coordinate spaces. The complete rendered note is readable context. Only the inclusive intervals emitted for original text in each verified chunk are evidence. Recreate these intervals from the pinned bytes while rendering, never by matching words in the rendered note. An author selection may include context. Intersect it with each original interval for the Reviewer. A supporting quote must fit wholly inside one intersection. A generated heading, warning or empty-page placeholder grants no authority, even if a different chunk contains identical original text. This rule also applies to test design. A case relying solely on reviewed AC still needs all mapped declarations.

For a Question affecting a plan, record the Project, People and Planning revision together at input request time. Include its digest in the exact publication preview and verified section. This snapshot only limits a later application. The user approves the interpreted conclusion and the independent Reviewer must explicitly apply that decision to the supported calculation unit. A different revision cannot inherit this confirmation. Recalculate as a scenario without applying the decision, or obtain confirmation for the changed premises. A change after preview invalidates the pending write. A later change makes the saved proof stale. The revision covers entire input files conservatively, including non-numeric edits.

Recognize the canonical Planning rule as a complete line. For nominal capacity, verify the printed person-day figures against the native role total or the ordered period series and total. Separate roles with semicolons and keep unrelated numbers on separate lines. A range comparison may give the quoted or summed demand endpoints, capacity, then the two absolute differences in upper and lower order. Record the checked figures with the unit. The program checks arithmetic. The Reviewer checks which intervals apply, meaning, direction, scenario status and exclusions. Other presentation formats may need to be split or reformatted. A general citation to settings cannot make a calculation a commitment.

Keep the v6 standard with its frozen Reviewer and schema. Preserve completed receipts unchanged. Recheck v6 design proof against reconstructed passage boundaries before reuse, including inherited evidence. v6 plan calculations need reassessment. A historical preview cannot authorize a v7 submission.

### Allocation evidence belongs to the physical claim (standard v8)

The candidate and the scoped People role inventory determine the quantities to check before assessment. A reviewer selects evidence and evaluates meaning. Leaving out a premise cannot turn a calculation into an ordinary decision-backed assertion. Each supported calculation must cite the project’s People rows and canonical Planning formula. Any applied confirmation must match the input revision captured with the answer. A scenario needs the same arithmetic without inheriting confirmation.

Name the exact roles on the line with the values. Use a total, ordered periods and total, or a demand interval followed by capacity and both differences. Every named role must match independently, even for a shared series. An unlabeled total cannot acquire a role by coinciding with that role’s number. Keep unrelated numbers separate. Dates, independently sourced estimates and nonnumeric choices are distinct from allocation outputs. Review still determines whether a comparison is meaningful, whether it describes a shortfall or surplus, and whether a decision actually confirms those premises.

The packet exposes candidate unit, physical line, labels and quantities. The saved proof records the checked outputs and exact inputs. A negative review returns its findings without granting evidence. Retain the v7 standard and historical calculation decoder for completed receipts. Reassess old plans before reuse under v8. Unchanged design receipts can retain their original scope.

### Planning proof and decision jurisdiction (standard v9)

The same editable plan can contain distinct claims. Select the proof per physical unit. The reviewer assesses scope and meaning. The program owns the calculation, the units and the authority to reuse inputs.

- A sourced demand interval, either endpoint and its itemized sum use the cited original ranges. A role name alone creates no allocation requirement. Source-only scenarios need positive independent evidence and receive no native calculation or confirmation credit.
- A configured capacity uses the exact project, People rows and Planning rule. A decision alone cannot substitute for those inputs. Capture the current input revision separately when preparing a plan with decisions. Validate the revision wherever a decision is applied to an allocation or setting, even when the author or reviewer omits the inputs. A qualitative choice independent of those settings remains separately applicable.
- A comparison also needs the demand range. A person-day is unscaled. The expected balances sent for review and the checked calculation in the saved claim both use capacity minus demand at the low and high bounds. Positive means surplus. Negative means shortfall. The calculation names the role, ordered sprint IDs, person-days and formula version. The reviewer must reject prose that reverses the interpretation. The program does not infer arbitrary natural-language direction or certify assignments, dates or execution.

A missing operand produces an allocation proof diagnostic and no write. Completed v8 records retain their packet and interpretation. Design proofs remain subject to exact frozen scope and current dependency checks. Historical plans require reassessment.

A published decision may govern the pilot or behavior on the same line as a resource scenario. Only a verified Question with a captured input revision can bind allocation premises. Intersect those Questions with the unit's actual applications before checking the grant and persisting calculation scope. Other decisions keep their own adoption edges. They confer no input authority and cannot stand in for independent sources.

### Explicit allocation authority (standard v10)

This replaces v9's input grant rule. A snapshot can invalidate a grant. It cannot establish one. The same plan and even the same physical unit can apply a business decision and show a hypothetical calculation.

- A business Question captures its affected documents. An operational count can cite the corresponding approved decision directly. A person-day calculation still requires the project, applicable People rows and canonical Planning rule.
- An allocation premise names the exact affected plan paths. Show the operator the current project's input rows, formula, totals and revision. Check the revision at answer capture and proposal. Bind a single complete answer, affected set and the exact proposed publication to independent operator approval. Recheck under the publication journal's input pins. Deferral, denial, an open remainder or a generic answer supplies no grant.
- On adoption require the verified Question request and its matching published allocation section for this target. Intersect these with the decisions applied to each reviewed unit. Verify the project, People and Planning revision even when citations are omitted. Only those grants enter the calculation's applied scope. Business decisions retain their own edges. The calculation never assigns staff or commits a date.
- Inputs without an applicable grant are scenario assumptions. They need no confirmation to appear in a correctly evidenced conditional plan. After inputs change, recalculate the scenario or obtain an explicit current confirmation to claim confirmed inputs. Independent decisions remain applicable. Whole-file hashes conservatively invalidate a grant even for a formatting edit.
- Replay completed v9 records using their frozen policy. Reassess historical plans before reuse without changing their original bytes, receipts or versions. A historic generic snapshot never becomes a v10 grant.

Exercise both protocols with ordinary and mixed decisions, operational counts, attempted escalation, stale inputs before and after preview, unchanged and revised scenarios, missing calculation evidence, signed comparisons and historical proof. The program checks the declared scope and arithmetic. The operator checks that the proposed interpretation matches the answer. The reviewer checks what the prose asserts.

## Named calculations and planning scope

A discussion cites work without scheduling it. Reserve items for formal scheduling. Planning references select pinned document context, never an assignment, an estimate or an exception to open decisions. Review the applicability of each selected source to an authored scope statement. Dependent behavior stays conditional. A whole-package estimate cannot price a subset. A scoped estimate needs a separately evidenced scope and role. Unestimated is distinct from zero.

Use a standalone calculation slot and a declarative definition in Markdown metadata. Resolve physical source coordinates against the same evidence manifest as the draft. Programme-owned output records the exact operands, period identities, formula version, dimensions and result. Recompute before review and under the ordinary write lock, and audit using the same evaluator. Any changed basis follows the existing design revision rule. Compare signed capacity minus demand at each named bound. Never select operands by the order in which numbers occur in prose.

Keep the generated output visible as context. Only the authored scope statement can establish relevance and must pass independent review against the selected inputs. No output can approve its premises, authorize execution, settle a Question or establish a commitment. Preserve the historical evaluator and policy for replay. A stale source or altered rendering is a proof failure, not an invitation to repair the record in place.

### Independent review and reusable proof (standard v12)

Freeze v11 policy, schema and interpretation for replay. On new submissions the independent reviewer returns a text reason on supported, structural and unknown rows. Every revision or decision request identifies a unit, a rule, a specific rationale and a proposed correction. The decoder keeps both kinds of findings. A malformed packet has no verdict. At most eight independently locatable suggestions may survive as nonbinding feedback. Duplicate JSON members remain invalid.

Review the original evidence and assumptions at the authored line immediately before each generated line. The packet lists only editable IDs requiring assessment. A reviewer verdict on a generated line fails the contract. The runtime rechecks the input hashes, eligible row coordinates, arithmetic and rendered bytes. Internal structural rows complete the receipt without granting citation authority. The calculation definition, source pins and rendering remain part of the candidate digest.

On revision, retain only unique supported prose in the same physical unit, between the same neighbors and under unchanged structural context. Require a current verified predecessor in the session, identical review policy and source frame, unchanged metadata except version, and no decision, hold, forecast or allocation ambiguity. Pass the full candidate as context and recheck the combined roster. A changed unit must account for contradictions with retained text. When in doubt, review the full candidate. A missing receipt, changed input or external edit cannot grant reuse.

The native plan result exposes discussion_scenarios separately from the scheduled forecast and its totals. Resolve each expression from the current reviewed page and its dependency closure. Return review_required without amounts when the receipt is unavailable. Only formal items enter scheduled effort. The generated report snapshot retains its existing schedule-only meaning.

For example, a discussion comparing two development demand ranges can store the following canonical Vault definition in calculations, cite the original Markdown asset and the settings ranges, and place {{calc:build}} below the authored applicability line.

```json
[{"name":"build","role":"dev","scope":"pilot","source":"01_Sources/Assets/<digest>.md","line":5,"operation":{"op":"compare","periods":[1,2],"demand":[[3,5],[2,4]]}}]
```

The source line must supply the complete intervals in that order. The scope statement must explain why they apply together. For scoped three-point estimates cite an original data row with exactly five cells in scope, role, optimistic, likely and pessimistic order. A narrative or existing aggregate estimate can inform discussion without becoming such a row. Separate period capacity, proposed sequencing, reviewed estimates and commitment. The program does not infer a split from a package estimate.

### Calculation ownership and review (standard v13)

Only the generated unit owns a result. Its preceding authored unit states qualitative applicability and names the selected role. Put quantities, period numbers and dates in separate sourced input lines. Use the generated row for totals and balances. Preparation and native audit enforce this split before accepting the calculation. The scope assessment still needs the original source pin and all applied grants still require current jurisdiction. It receives no derived proof. Reviewers assess meaning, including ambiguous or misleading role descriptions.

Formula revision 2 records zero-based, half-open UTF-8 byte spans in the pinned original line for the complete ordered demand vector. Complete calendar dates in year-month-day or year/month/day form consume one token. Supply a dedicated line of demand intervals if the line also has unrelated ranges. Ambiguous chains, omitted, reordered or extra operands fail. Public citations remain inclusive physical lines.

An objection at a scope unit names the calculation, a subject, an exact premise excerpt, and a source ID, line and excerpt from the original operand or applicable People, Planning or iteration input. Verify both excerpts and line eligibility before accepting a blocking finding. The reviewer owns the semantic connection and actionable repair. An unlocated objection yields a contract error and no verdict. The program never asks for a verdict on the generated unit.

Retain the v12 standard, reviewer instructions, schema and decoding for historical replay. Require reassessment of prior calculated documents before current reuse. Do not modify stored evidence or approve an older preview against the newer policy.

### Structured calculation inputs and editable projections (standard v14)

The author supplies a calculation name, source_ref, physical line and operation in metadata.calculations. For capacity and compare, supply the exact role and period numbers. A capacity input can be the selected People row. Compare uses the original complete ordered demand intervals. Both still require the applicable project, calendar, People and formula evidence. Derive the period label from the selection. Explain applicability immediately before the standalone calculation slot. Review assesses that explanation while the native evaluator renders and verifies the result. Keep the signed-balance, dimensional and objection rules above.

For pert, select the original scoped row or an eligible reviewed native PBI estimate row. Derive scope, role and all operands directly from that row. A PBI row applies to its entire package. Reuse the native estimate in ordinary forecasts without creating a calculation slot. Never assign a package amount to a subset by implication.

A planning_refs entry uses source_ref and an optional single-line description. Resolve it to a pinned document identity and context-only use. Preserve natural punctuation and localized descriptions. Reject a malformed description independently of a changed identity or hash. Explicit edits to stale calculations require renewed inputs. Rehydrate slots only from exact rendered rows. Freeze the v13 standard and reviewer text for historical proof. New previews require current policy and input digests. An incompatible receipt remains inspectable without acquiring current support.

A native PBI estimate creates a narrow claim edge. Verify the exact reviewed physical row and its current original provenance. Permit inheritance only on the applicability unit immediately preceding that named output. Other rows, other units and other work packages receive no authority from that selection. The PBI does not become a product parent of the discussion plan.

## Claim-bearing draft identity

The lifecycle owns the author kind list, required sections and separate baseline set. BRD, PRD, requirement, PBI, testcase and both plan types retain their section and workflow constraints. Glossary, design, contract, system analysis, risk, issue, change, action, benefit and draft decision use the existing allowed draft roots and domain validators. Only BRD, PRD, requirement, glossary, design and contract support baselines. Evidence is a native operation, not an eighteenth ordinary creation type. Recorded decisions remain immutable.

Every reviewed page requires identity, positive version and the exact candidate digest before review and confirmation. An unversioned predecessor without a trusted floor starts at v1 on its first normal authorized save. Reading never upgrades it. Existing positive revisions and trusted proof floors survive replacement. Invalid versions and conflicting identities fail closed. Identical design and basis retain the revision. Review materializes claims only after the candidate passes, under the existing locked recheck and journal.

## Authoring Standard v15

Freeze v14 text, schema and objection interpretation for completed proof. For new packets eligible ranges constrain every quotation. Independent ranges show the original evidence subset. Inherited lines retain their own unit exclusions and decision limits. Registration and planning context alone cannot establish implementation, execution or demand.

A compiled slot binds a single authored premise to one verified result. The packet lists the premise unit and a key derived from its candidate, unit text and proof. The same mapping validates any objection and its exact conflicting source passage. Ordinary scope findings omit the objection. Nominal allocation context supplies no such key. Generated results stay outside the reviewer roster. Invalid responses have no verdict, even if they contain useful suggestions.

### Selecting arithmetic inputs

Read and Chat's pm plan project session-local operand_ref values from current reads. A selection replays the native row calculation and binds all used input hashes and physical lines. No operand table or session handles enter Markdown. The compiled native definition is sufficient to recheck the result. A prior verified result can project its still-current operands, never promote its prose into a source. Reread after input drift.

Compare selects one calendar capacity (single period or complete available horizon) and one full demand row. A labeled person-day interval line uses all intervals in order. The reviewer checks applicability, exclusions, overlap and scenario assumptions. A PERT row retains exact work scope and role. A whole PBI supplies its own expected effort, never an allocation to one AC. A single estimate yields equal low and high bounds. Do not mix roles or treat a missing quantity as zero. All balances are capacity minus demand in person-days. Selection grants neither resource approval nor scheduling authority.

## Authoring Standard v16 — evidence visibility and review recovery

Keep the v15 schema, substantive requirements and authorization boundaries. Freeze the v15 text and interpretation for receipt replay. New packets expose three different facts:

* Author selections bound the possible quotations. The existing source and decision checks still restrict those intervals.
* Qualification depends on the unit. Show independent originals, inherited lines with exclusions, and the selected input row for a compiled premise. A background record can explain context without proving an assertion. Eligible lines alone cannot establish semantic support.
* Validate actual Reviewer selections. An exact inherited line survives a second, wider context citation in either order. Deduplicate identical coordinates. Never collapse a qualified claim into a wider unqualified quotation.

A failed positive is invalid, not a negative verdict. Report affected units, selections, eligible lines and verified origin locators where available. Preserve independent suggestions without conferring authority. Structural and unknown rows still carry no evidence. The Reviewer can request a substantive revision or decision under the existing contract.

Only a unique qualified row within one overbroad locator can use the existing single repair allowance. First check a diagnostic copy against the complete contract. Discard that copy even on success. Any other defect, ambiguous choice or missing proof prevents this retry. Recheck the unchanged packet and execution authority before requesting a fresh assessment. Retain the original response and repair marker. Only the full valid response can support a save.

## Authoring Standard v17 — calculation inputs and narrative evidence

The program owns a calculation only when it can rebuild the exact definition and result from the selected current inputs. The premise names the role and explains applicability. It can include dates, identifiers, raw source amounts and assumptions. No number in narrative creates an operand, grants resource authority or establishes a result. Review the meaning and attribution of authored statements against eligible evidence. Request a named slot for a hand calculation. An explicit PERT result written with the native formula cannot acquire support as authored arithmetic. Check direct named output conflicts against the selected result. General prose and a proposal's business validity remain semantic judgments.

The calculation definition, source pins and calculation_proofs form one record. A comparison retains the complete demand, ordered periods, formula and signed capacity minus demand at each endpoint. Estimate scope belongs to the source row. A whole PBI has no sub-estimates by implication. Equal roles and units allow a scenario suggestion. The Author must still choose the entire relevant scope and calendar and explain dependencies. Only an explicit current allocation_capacity grant can confirm configuration premises. A scenario never schedules or assigns work.

For a managed PBI the ordered estimates array is the whole-package O/M/P input in person-days. Render its table deterministically and check the projection on submission, planning and validation. Use the typed rows to compute effort. Remaining effort and an operator's expected-effort answer retain their distinct meanings. An unchanged legacy table can remain in place. Import a new or edited native table at the write boundary. Existing Markdown alone never earns a reusable estimate. Selecting a PBI row also requires its current supported claim and original provenance. No edit, version increment or new approval occurs on read.

For original material, accept a selected scoped table row or a declared O/M/P block. A block has one person-day definition, an ordered numeric row with one scope and role, and the conditions through the end of the source, at most 64 lines from the declaration. Reject missing coverage, ambiguous rows, conflicting recognized units and malformed input. Read the full block to obtain a handle. Persist the selected source digest, definition and row locations, covered lines and operation. Recheck them during review, commit and audit. Inspect existing results through their current original inputs. Never persist session handles or treat copied results as original facts.

The Reviewer sees the verified result as context and checks the authored applicability against eligible input lines. An objection addresses the actual conflicting premise. An invalid review grants no support. Earlier completed receipts retain their archived standards, schemas and historical interpretation, including the v16 evidence eligibility and recovery rules.

## Authoring Standard v18 — requirement scope and clarification

The current request and the selected requirement or acceptance criterion define the work. The full source is available to check conflicts. It does not make every feature on that page part of the revision. Resolve technical details locally. A change to business scope needs the user's authorization and a normal upstream revision.

An impact list identifies files to reassess. It does not amend their versions. Walk the selected typed branches from their registered roots. A Question reference, evidence range or pending row on an affected ancestor requires its exact current registration and all intervening pins. Never infer a registration from the affected path alone. A later open impact on a design branch, with no current or inherited registration, selection or split obligation, is visible to review as `impact_only`. Check the current public Question and its sibling links across conversations. Private captures and deferrals cannot change this classification or grant another conversation permission to rely on an answer. A direct local hold, explicitly selected Question or held remainder still needs its own pins and visible unknown. Keep actual adoption separate from all of these. Only a reviewed implementation at a saved version reflects a published decision.

A material choice needs a candidate unit and a located obligation. Use an eligible selected original or inherited requirement or criterion, or quote the current request. Validate the locator mechanically. The independent Reviewer must explain why changing the answer changes this outcome. A speculative extension is optional. Record unresolved in-scope behavior honestly when a conditional draft suffices. Neither an unknown nor a request quote supplies evidence of approval.

Freeze v17 text and schema for historical verification. Pending work binds the exact v18 task and Question context through review and confirmation. A byte-identical no-op checks the saved packet basis without the later conversational instruction. An instruction-free submission already stores this basis as its full packet digest. Both adapters compare the same basis regardless of which saved first. This check cannot approve a change. A changed review context precludes reusing individual assessments. No existing Markdown or receipt is rewritten.
