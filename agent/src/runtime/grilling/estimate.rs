//! An operator-confirmed projection of one expected effort, never a resolution
//! of a combined sizing question. The application owns the entire plan delta.
use super::*;
mod source_review;
pub(super) use source_review::{Acceptance, Journal};

const UPDATE: &str = "@append-reviewed-estimate-risk";

pub(crate) fn estimate_command(args: &Value) -> bool {
    args["content"]
        .as_str()
        .is_some_and(|v| v.starts_with(UPDATE))
}

// A paragraph may start with its citation. Require visible prose after
// inline markup. Do not prefix definitions, images, or a bare link.
fn linked_prose(text: &str) -> bool {
    use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
    let mut events = Parser::new(text);
    if !matches!(events.next(), Some(Event::Start(Tag::Paragraph)))
        || !matches!(
            events.next(),
            Some(Event::Start(Tag::Link {
                link_type: LinkType::Inline,
                ..
            }))
        )
    {
        return false;
    }
    events
        .skip_while(|e| !matches!(e, Event::End(TagEnd::Link)))
        .nth(1)
        .is_some_and(|e| matches!(e, Event::Text(s) if s.contains(char::is_alphanumeric)))
}

// The wire may select old wording, never supply replacement prose. Keep
// the original visible for review. The plan hash binds the unit numbering.
fn qualify(body: &str, command: &str, language: &str) -> Result<String> {
    if command == UPDATE {
        return Ok(body.to_owned());
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Comparison {
        comparison_units: Vec<usize>,
    }
    let mut comparison = false;
    let selections: BTreeMap<usize, String> = {
        let raw=command.strip_prefix(UPDATE).and_then(|s|s.strip_prefix('\n')).context("Expected estimate command followed by a JSON list of [unit, exact old clause] pairs")?;
        let pairs: Vec<(usize, String)> = if raw.trim_start().starts_with('{') {
            comparison = true;
            serde_json::from_str::<Comparison>(raw)?
                .comparison_units
                .into_iter()
                .map(|id| (id, String::new()))
                .collect()
        } else {
            serde_json::from_str(raw)?
        };
        let count = pairs.len();
        let map: BTreeMap<_, _> = pairs.into_iter().collect();
        ensure!(
            (1..=16).contains(&count) && count == map.len(),
            "Select distinct original estimate units. For multiple clauses on one line use a single comparison_units entry for that unit."
        );
        map
    };
    let mut out = String::new();
    let mut unit = 0;
    let mut seen = 0;
    let mut fenced: Option<(char, usize)> = None;
    for line in body.split_inclusive('\n') {
        let t = line.trim_start();
        if let Some((c, n)) = fenced {
            if t.trim_end().len() >= n && t.trim_end().chars().all(|x| x == c) {
                fenced = None;
            }
        } else if t.starts_with("```") || t.starts_with("~~~") {
            let c = t.chars().next().unwrap();
            fenced = Some((c, t.chars().take_while(|&x| x == c).count()));
        }
        if !t.trim().is_empty() {
            unit += 1;
        }
        if !t.trim().is_empty()
            && let Some(old) = selections.get(&unit)
        {
            // Prefix only. Never splice a link, code span, or user-supplied
            // replacement into the pinned prose. Retain the original unit count.
            if comparison {
                let text = t
                    .strip_prefix("- ")
                    .or_else(|| t.strip_prefix("* "))
                    .or_else(|| t.strip_prefix("+ "))
                    .unwrap_or(t);
                ensure!(
                    fenced.is_none()
                        && !line.starts_with("    ")
                        && !line.starts_with('\t')
                        && (text.starts_with(char::is_alphanumeric) || linked_prose(text))
                        && !line.contains(['|', '<'])
                        && !text.starts_with("    "),
                    "Select a prose line in comparison_units, not markup or headings (unit {unit})"
                );
                out.push_str(&line[..line.len() - text.len()]);
                out.push_str(if language=="zh-TW"{
                    "【歷史情境對照：本段估值與衍生安排僅供比較，不能據此認定實際指派或驗收日。現行工作量見下方更新，其他限制仍有效。】"
                }else{
                    "Prior estimates and resulting schedule assumptions are historical comparison only, see the confirmed expected value below. They establish no actual staffing or acceptance date. Other constraints still apply. Original wording: "
                });
                out.push_str(text);
                seen += 1;
                continue;
            }
            ensure!(
                fenced.is_none()
                    && !t.starts_with(['#', '|', '>', '<', '`', '~'])
                    && !line.starts_with("    ")
                    && !line.starts_with('\t')
                    && !line.contains(['|', '<'])
                    && !old.contains('`')
                    && old.trim() == old
                    && !old.is_empty()
                    && !old.contains(['[', ']', '(', ')', '*', '_', '\n', '\r', '\\'])
                    && line.find(old.as_str()).is_some()
                    && line.find(old.as_str()) == line.rfind(old.as_str()),
                "Select one exact unambiguous plain estimate clause in prose unit {unit}"
            );
            let (before, after) = line
                .split_once(old.as_str())
                .context("Missing original clause")?;
            ensure!(
                // Only tolerate a complete, simple inline formula before the
                // selected prose. Never allow selection in code or a fence.
                (!line.contains('`')
                    || (!line.contains(['\\', '[', ']'])
                        && !line.contains("``")
                        && before.matches('`').count() == 2
                        && !after.contains('`')))
                    && before
                        .rfind(['[', '(', ']', ')'])
                        .is_none_or(|i| before[i..].starts_with([']', ')']))
                    && !before.ends_with("]")
                    && !after.starts_with("]("),
                "Do not select inside a link or combine inline code with link edits. For an estimate line with links or formulas use comparison_units with its pinned unit number instead."
            );
            out.push_str(before);
            if language == "zh-TW" {
                out.push_str(&format!(
                    "【原估算適用性說明（僅作歷史對照，確認範圍見下方預期值）：「{old}」】"
                ));
            } else {
                out.push_str(&format!("[Prior estimate applicability only, historical comparison only, see the confirmed expected value below: “{old}”]"));
            }
            out.push_str(after);
            seen += 1;
        } else {
            out.push_str(line)
        }
    }
    ensure!(seen == selections.len(), "Unknown plan unit");
    Ok(out)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Estimate {
    plan: String,
    // Absent on legacy combined questions. A separate pending question
    // never supplies a decision and is pinned independently of the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sibling: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    scope_pins: BTreeMap<String, String>,
    // Only newly reviewed ranges bind execution inputs. Never derive a
    // missing historical pin from the current working copy.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    execution_pins: BTreeMap<String, String>,
    pub(super) item: String,
    days: f64,
    pub(super) pins: BTreeMap<String, String>,
    pub(super) line: String,
    pub(super) risk: String,
}

fn expected_line(w: &Workspace, id: &str, days: f64) -> Result<String> {
    ensure!(days.is_finite() && days > 0., "Expected positive effort");
    Ok(if w.language()? == "zh-TW" {
        format!("{id}：本次範圍的整包預期工作量為 {days} 人日，僅確認預期值。")
    } else {
        format!(
            "{id}: only the expected effort for the whole current package is confirmed at {days} person-days."
        )
    })
}

// A closed answer grammar. Require a unit and consume the whole input.
// Unstructured replies (including bare numbers) cannot assign a meaning to days.
fn expected_answer(raw: &str) -> Option<f64> {
    if let Some(n) = raw.strip_prefix("/expected-days ") {
        return n.parse().ok();
    }
    let mut parts = raw.split(", ");
    let value = parts.next()?.strip_suffix(" expected days")?;
    match (parts.next(), parts.next()) {
        (None | Some("QA unknown" | "range unknown" | "QA and range unknown"), None) => {
            value.parse().ok()
        }
        _ => None,
    }
}

impl Session {
    // One operator statement about a pinned package. It does not authorize
    // editing a forecast or constructing the sibling/range estimate basis.
    pub(in crate::runtime) fn stage_expected_only(
        &mut self,
        w: &Workspace,
        question: &str,
        answer: &Value,
        decision: &Value,
        remainder: Option<&str>,
    ) -> Result<()> {
        let path = answer["affected"][0].as_str().context("Missing PBI path")?;
        let target = records::read(w, path)?;
        let id = target.id.as_deref().context("Missing PBI ID")?;
        ensure!(
            target.kind == "pbi"
                && target.hash == answer["target_hash"]
                && path.starts_with("05_Backlog/"),
            "Ask about one exact current PBI"
        );
        let scope = tools::string(decision, "scope")?;
        ensure!(
            [path, id, target.title.as_str()].contains(&scope),
            "Use the exact PBI ID, path or title as estimate scope"
        );
        let days = decision["expected_days"]
            .as_f64()
            .context("Supply expected_days")?;
        ensure!(days.is_finite() && days > 0., "Expected positive effort");
        // Closed input forms only. Never extract a number from unconstrained prose.
        let raw = tools::string(answer, "answer")?;
        ensure!(
            expected_answer(raw) == Some(days) && answer["selection"].is_null(),
            "Confirm only the expected person-days with /expected-days NUMBER"
        );
        ensure!(
            decision["conclusion"] == format!("{days} expected days only")
                || decision["conclusion"] == raw,
            "Use the exact answer or 'NUMBER expected days only'"
        );
        // A target pin identifies the document only. Retain the exact question,
        // including any exclusions. Never manufacture a whole-package assertion.
        let asked = tools::string(answer, "question")?;
        ensure!(
            !asked.contains("<!--") && !asked.chars().any(char::is_control),
            "Use a plain single-line question"
        );
        // Publish the typed quantity and any validated exclusions, not the
        // private input (which may contain an operator command).
        let mut line = format!("{id} — {asked} — {days} expected days only");
        if let Some((_, unknown)) = raw.split_once(", ") {
            line.push_str(" — ");
            line.push_str(unknown);
        }
        if let Some(scope) = remainder {
            self.stage_partial(w, question, &line, scope)?;
        } else {
            ensure!(
                self.stage_decision(w, question, &line)?,
                "Missing estimate reply"
            );
        }
        self.phase
            .replies
            .get_mut(question)
            .unwrap()
            .expected_target = Some((path.into(), target.hash));
        Ok(())
    }
}

// This is a second operator publication, not a rewrite of the first decision.
// A prose-only resolution advances the question but contributes no effort.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Transition {
    pub(super) before: String,
    pub(super) after: String,
    pub(super) publication: (String, String),
    pub(super) expected: Option<Remaining>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Remaining {
    pub(super) item: String,
    pub(super) days: f64,
    pub(super) line: String,
    pub(super) pins: BTreeMap<String, String>,
}

impl Session {
    pub(in crate::runtime) fn stage_remaining(
        &mut self,
        w: &Workspace,
        path: &str,
        args: &Value,
    ) -> Result<Value> {
        ensure!(
            args.get("pending_question").is_none(),
            "Expected only the remaining package"
        );
        let q = records::read(w, path)?;
        let next = self.remaining_estimate(
            w,
            &q,
            tools::string(args, "pbi_path")?,
            args["expected_days"]
                .as_f64()
                .context("Missing expected days")?,
        )?;
        ensure!(
            self.stage_decision(w, path, &next.line)?,
            "Requires a current operator reply"
        );
        self.phase.replies.get_mut(path).unwrap().remaining = Some(next);
        Ok(staging_notice(path))
    }

    pub(super) fn remaining_estimate(
        &self,
        w: &Workspace,
        q: &Document,
        item: &str,
        days: f64,
    ) -> Result<Remaining> {
        let mut matches = self.phase.sizing.iter().filter(|(_, b)| {
            b.scope
                .sibling
                .as_ref()
                .is_some_and(|(p, h)| p == &q.path && h == &q.hash)
        });
        let (key, b) = matches
            .next()
            .context("No matching published split estimate")?;
        let e = &b.scope;
        ensure!(
            matches.next().is_none()
                && !b.full
                && !self.phase.transitions.contains_key(&q.path)
                && self.phase.closed.get(&q.path) == Some(&q.hash)
                && q.metadata["session_id"] == self.id
                && q.metadata["workflow_status"] == "open"
                && !clarification::withdrawn(q)
                && item != e.item
                && e.packages().any(|p| p == item),
            "Expected the outstanding split package in this session"
        );
        let first = records::read(w, key)?;
        let (asset, digest) = &b.publication;
        ensure!(
            first.hash == b.question_hash
                && self.phase.closed.get(key) == Some(&first.hash)
                && first.metadata["session_id"] == self.id
                && first.metadata["workflow_status"] == "resolved"
                && first.metadata["answer_path"] == *asset
                && first.metadata["answer_sha256"] == *digest
                && clarification::answer(w, &first)? == e.line,
            "First split decision changed"
        );
        let mut pins = e.pins.clone();
        for p in e.packages() {
            ensure!(
                records::read(w, p)?.hash == e.pins[p],
                "Split package changed"
            );
        }
        let plan = records::read(w, &e.plan)?;
        // Only the exact original or the reviewed app-rendered risk addendum
        // belongs to this staged pair. A copied pending_decisions row isn't enough.
        if plan.hash != e.pins[&e.plan] {
            let reviewed = self
                .committed_risk_review(w, &plan.path, &e.pins[&plan.path], &plan.hash)?
                .filter(|r| {
                    r.packet
                        .partial_line
                        .as_ref()
                        .is_some_and(|(p, _, line)| p == asset && *line == e.line)
                })
                .context("Changed split estimate plan")?;
            for (path, sha) in reviewed.packet.pins() {
                pins.insert(path.clone(), sha.clone());
            }
        }
        pins.insert(plan.path, plan.hash);
        pins.insert(key.clone(), first.hash);
        pins.insert(asset.clone(), digest.clone());
        let id = records::read(w, item)?.id.context("Missing package ID")?;
        Ok(Remaining {
            item: item.into(),
            days,
            line: expected_line(w, &id, days)?,
            pins,
        })
    }
}

struct Update {
    old_units: Vec<grounding::Unit>,
    wire: Value,
    candidate: String,
    citations: Vec<Value>,
    pin: (String, usize, String),
}

impl Estimate {
    fn capture(
        w: &Workspace,
        q: &Document,
        item: &str,
        days: f64,
        pending: Option<&str>,
    ) -> Result<Self> {
        let m = &q.metadata;
        ensure!(
            m["workflow_status"] == "open"
                && m["blocking_scope"] == "records"
                && m["decision_impact"] == "decision"
                && m["clarification_schema"] == clarification::PROFILE
                && days.is_finite()
                && days > 0.,
            "Expected an open scoped question and positive expected effort"
        );
        let records = records::Records::load(w)?;
        let mut paths = clarification::active_roots(&records, m)?;
        let sibling = if let Some(path) = pending {
            let other = records::read(w, path)?;
            clarification::validate_recipient(
                &records,
                &other,
                &records::string(m, "session_id")?,
            )?;
            let meta = &other.metadata;
            ensure!(
                other.path != q.path
                    && other.kind == "question"
                    && meta["session_id"] == m["session_id"]
                    && meta["workflow_status"] == "open"
                    && !clarification::withdrawn(&other)
                    && meta["answer_path"].is_null()
                    && meta["clarification_schema"] == clarification::PROFILE
                    && meta["decision_impact"] == "decision"
                    && meta["blocking_scope"] == "records",
                "Expected a separate unanswered sizing question in this session"
            );
            let affected = clarification::active_roots(&records, meta)?;
            let shared = paths
                .iter()
                .find(|v| v.starts_with("09_Operations/"))
                .context("Missing shared plan")?;
            ensure!(
                paths.len() == 2
                    && paths.contains(item)
                    && affected.len() == 2
                    && affected.contains(shared)
                    && !affected.contains(item),
                "Require distinct package questions with the same plan"
            );
            paths.extend(affected);
            Some((other.path, other.hash))
        } else {
            None
        };
        let mut pins = BTreeMap::new();
        let mut scope_pins = BTreeMap::new();
        let mut work = BTreeMap::new();
        let mut plan = None;
        for path in &paths {
            let path = path.as_str();
            let d = records::read(w, path)?;
            ensure!(
                d.metadata["doc_status"] == "draft"
                    && ["owner", "sprint", "baseline_id"]
                        .iter()
                        .all(|k| d.metadata[*k].is_null())
                    && pins.insert(path.to_string(), d.hash.clone()).is_none(),
                "Require distinct unassigned draft inputs"
            );
            let id = d.id.as_deref().context("Missing ID")?;
            records::identifier(id)?;
            if path.starts_with("05_Backlog/")
                && d.kind == "pbi"
                && d.metadata["delivery_status"] == "proposed"
            {
                scope_pins.insert(path.to_string(), semantic_pin(&d)?);
                ensure!(
                    work.insert(path.to_string(), id.to_string()).is_none(),
                    "Duplicate item"
                );
            } else {
                ensure!(
                    path.starts_with("09_Operations/")
                        && d.kind == "delivery_plan"
                        && plan.is_none()
                        && crate::workspace::draft_workflow(&d.metadata)
                        && d.metadata["delivery_status"].is_null()
                        && d.metadata.get("forecast_version").is_none()
                        && d.metadata.get("pending_decisions").is_none()
                        && d.metadata["work_packages"].is_null(),
                    "Expected a single unassigned delivery draft"
                );
                records::positive_version(&d.metadata)?;
                plan = Some(path.to_string());
            }
        }
        let plan = plan.context("Missing draft plan")?;
        ensure!(work.len() == 2, "Expected two scoped work packages");
        let id = work.remove(item).context("Choose one affected PBI path")?;
        let other = work.into_values().next().unwrap();
        ensure!(id != other, "Ambiguous PBI IDs");
        let line = expected_line(w, &id, days)?;
        let risk = if w.language()? == "zh-TW" {
            format!(
                "{other} 的工作量仍待確認。原三點估算與容量僅供情境比較，容量不等於工作量。合計、交接與交付時間未定，未指派人員或迭代。"
            )
        } else {
            format!(
                "{other} effort remains open. Earlier ranges and capacity are comparisons only. Capacity is not effort. Total, handoff and dates remain open. No owner or iteration assigned."
            )
        };
        Ok(Self {
            sibling,
            scope_pins,
            execution_pins: BTreeMap::new(),
            plan,
            item: item.into(),
            days,
            pins,
            line,
            risk,
        })
    }
    pub(super) fn check(&self, w: &Workspace, q: &Document) -> Result<()> {
        let mut active = Self::capture(
            w,
            q,
            &self.item,
            self.days,
            self.sibling.as_ref().map(|s| s.0.as_str()),
        )?;
        if self.scope_pins.is_empty() {
            active.scope_pins.clear();
        }
        ensure!(*self == active, "Sizing inputs changed; review again");
        Ok(())
    }
}

impl Session {
    pub(in crate::runtime) fn stage_estimate(
        &mut self,
        w: &Workspace,
        path: &str,
        args: &Value,
    ) -> Result<Value> {
        let q = records::read(w, path)?;
        ensure!(
            self.current_reply(&q)
                && self.held_reply(&q).is_none()
                && q.metadata["session_id"] == self.id,
            "Expected a current substantive operator reply"
        );
        let pending = args
            .get("pending_question")
            .map(|_| tools::string(args, "pending_question"))
            .transpose()?;
        if let Some(other) = pending {
            ensure!(
                self.clarification_round.iter().any(|p| p == path)
                    && self.round_questions().any(|q| q.path == other)
                    && !self.phase.closed.contains_key(other),
                "Expected unanswered sibling in the active round"
            );
        }
        let estimate = Estimate::capture(
            w,
            &q,
            tools::string(args, "pbi_path")?,
            args["expected_days"]
                .as_f64()
                .context("Missing expected days")?,
            pending,
        )?;
        ensure!(
            !self
                .phase
                .replies
                .values()
                .any(|r| r.estimate.as_ref().is_some_and(|a| a.plan == estimate.plan)),
            "Only one partial update per plan"
        );
        let reply = self.phase.replies.get_mut(path).context("Missing reply")?;
        reply.decision = None;
        reply.ranges = None;
        reply.remaining = None;
        reply.estimate = Some(estimate);
        if pending.is_some() {
            reply.hold = None;
            return Ok(staging_notice(path));
        }
        reply.hold = Some(Hold::Deferred);
        Ok(
            json!({"status":"partial_estimate_staged","instruction":include_str!("../../../resources/prompts/task/partial-staged.md")}),
        )
    }

    // The latest completed write must own this exact transition. A supported
    // preview, an earlier identical packet or a copied plan cannot establish it.
    fn committed_risk_review(
        &self,
        w: &Workspace,
        path: &str,
        before: &str,
        after: &str,
    ) -> Result<Option<&grounding::Observation>> {
        let store = Store::read_only(&w.path(".pm-agent/runtime.sqlite3")?)?;
        for call in store.calls(&self.id)?.iter().rev() {
            let Some(save) = draft_history::DraftSave::completed(call)? else {
                continue;
            };
            if save.args["path"] != path {
                continue;
            }
            if !estimate_command(&save.args)
                || save.args["expected_hash"] != before
                || save.result["sha256"] != after
                || !save.confirmed_preview()
            {
                return Ok(None);
            }
            return Ok(save.review(self)?.filter(|r| {
                r.execution_id.as_deref() == Some(&save.execution_id)
                    && r.packet.partial_line.is_some()
                    && adoption::current_pins(w, r)
            }));
        }
        Ok(None)
    }

    /// Observe a committed risk addendum against its published basis.
    /// No preview is generated and no current file is used as its predecessor.
    pub(crate) fn confirmed_estimate_revision(
        &self,
        w: &Workspace,
        path: &str,
        before: &str,
        after: &str,
        packet: &str,
    ) -> bool {
        let Ok(Some(r)) = self.committed_risk_review(w, path, before, after) else {
            return false;
        };
        let Some((asset, _, line)) = &r.packet.partial_line else {
            return false;
        };
        r.packet_sha256 == packet
            && self.phase.estimate_keys().any(|key| {
                self.phase.previous_basis(key).is_some_and(|b| {
                    !b.full
                        && b.scope.plan == path
                        && b.scope.pins.get(path).is_some_and(|h| h == before)
                        && b.publication.0 == *asset
                        && b.scope.line == *line
                        && self.phase.closed.get(key) == Some(&b.question_hash)
                        && records::read(w, key).is_ok_and(|q| {
                            q.metadata["session_id"] == self.id && q.hash == b.question_hash
                        })
                        && w.read(asset)
                            .is_ok_and(|text| hash(text.as_bytes()) == b.publication.1)
                })
            })
    }

    fn estimate_update(&self, w: &Workspace, path: &str, command: &str) -> Result<Update> {
        let basis = self
            .phase
            .previous_basis(path)
            .context("Missing estimate")?;
        let e = &basis.scope;
        let q = records::read(w, path)?;
        let (asset, digest) = &basis.publication;
        let text = w.read(asset)?;
        let id = q.id.as_deref().context("Missing question ID")?;
        ensure!(
            !basis.full
                && basis.question_hash == q.hash
                && q.metadata["session_id"] == self.id
                && self.phase.closed.get(path) == Some(&q.hash)
                && !self.phase.has_reply(path)
                && hash(text.as_bytes()) == *digest,
            "Estimate scope changed"
        );
        let (open, marker) = if let Some((other, pin)) = &e.sibling {
            let open = records::read(w, other)?;
            ensure!(
                open.hash == *pin
                    && self.phase.closed.get(other) == Some(pin)
                    && !self.phase.has_reply(other)
                    && q.metadata["answer_path"] == *asset
                    && q.metadata["workflow_status"] == "resolved"
                    && clarification::answer(w, &q)? == e.line,
                "Split estimate question or answer changed"
            );
            for (p, h) in &e.pins {
                ensure!(
                    records::read(w, p)?.hash == *h,
                    "Sizing inputs changed; review again"
                );
            }
            (open, format!("<!-- decision:{id} -->"))
        } else {
            ensure!(
                self.held_reply(&q) == Some(Hold::Deferred),
                "Estimate scope changed"
            );
            e.check(w, &q)?;
            (q.clone(), format!("<!-- expected:{id} -->"))
        };
        ensure!(
            self.questions
                .iter()
                .any(|x| x.is_pending() && x.path == open.path)
                && text.matches(&marker).count() == 1
                && text.contains(&format!(
                    "{marker}\n{}\n<!-- {}:{id} -->",
                    e.line,
                    if e.sibling.is_some() {
                        "end"
                    } else {
                        "end-expected"
                    }
                )),
            "Changed partial conclusion"
        );
        let line = text
            .lines()
            .position(|l| l == marker)
            .context("Missing marker")?
            + 2;
        let wire = json!({"path":e.plan,"expected_hash":e.pins[&e.plan],"content":command,"citations":[{"path":asset,"sha256":digest}]});
        let base = w.read(&e.plan)?;
        ensure!(hash(base.as_bytes()) == e.pins[&e.plan], "Plan changed");
        let (mut meta, body) = parse_note(&base)?;
        let mut citations = meta["sources"]
            .as_array()
            .context("Missing plan provenance")?
            .iter()
            .map(|p| json!({"path":p["resource"],"sha256":p["sha256"]}))
            .collect::<Vec<_>>();
        ensure!(
            !citations.is_empty()
                && meta["evidence_paths"]
                    == json!(citations.iter().map(|p| &p["path"]).collect::<Vec<_>>()),
            "Preserve original source pins"
        );
        citations.extend(
            e.pins
                .iter()
                .filter(|(p, _)| *p != &e.plan)
                .map(|(p, h)| json!({"path":p,"sha256":h})),
        );
        citations.push(json!({"path":path,"sha256":q.hash}));
        if open.path != path {
            citations.push(json!({"path":open.path,"sha256":open.hash}));
        }
        citations.push(wire["citations"][0].clone());
        meta["pending_decisions"] = json!([{"id":open.id,"question":e.risk,"question_sha256":open.hash,"affected_path":e.plan}]);
        let body = qualify(&body, command, &w.language()?)?;
        let heading = grounding::risk_heading(&w.language()?);
        let content = note(
            meta,
            &format!("{body}\n\n## {heading}\n\n{}\n\n{}", e.line, e.risk),
        )?;
        let candidate =
            w.prepare_review_candidate(&e.plan, &content, Some(&e.pins[&e.plan]), &citations)?;
        let blockers = clarification::blockers(w, &e.plan, Some(&candidate), &citations)?;
        ensure!(
            blockers.len() == 1 && blockers[0].path == open.path,
            "Pending scope changed"
        );
        Ok(Update {
            old_units: grounding::review_units(&base)?,
            wire,
            candidate,
            citations,
            pin: (asset.clone(), line, e.line.clone()),
        })
    }

    pub(in crate::runtime) fn has_reviewed_risk_update(&self, w: &Workspace) -> bool {
        self.phase.estimate_keys().any(|key| {
            self.phase.previous_basis(key).is_some_and(|b| !b.full)
                && self.completed_source_context(w, key).is_some()
                && self.estimate_update(w, key, UPDATE).is_ok()
        })
    }

    pub(in crate::runtime) fn estimate_context(&self, w: &Workspace) -> String {
        self.phase
            .estimate_keys()
            .filter(|p| self.phase.previous_basis(p).is_some_and(|b| !b.full))
            .map(|path| match self.estimate_update(w, path, UPDATE) {
                Ok(Update {
                    wire,
                    old_units: prior,
                    ..
                }) => {
                    let old = serde_json::to_string(&prior).unwrap_or_default();
                    let current = self.completed_source_context(w, path);
                    if current.is_none() && self.needs_source_review(path) {
                        return include_str!("../../../resources/prompts/task/review-needed.md")
                            .to_owned();
                    }
                    let current = current.unwrap_or_default();
                    format!(
                        include_str!("../../../resources/prompts/task/partial-estimate.md"),
                        current = current,
                        wire = wire,
                        old = old
                    )
                }
                Err(_) => {
                    include_str!("../../../resources/prompts/task/changed-estimate.md").into()
                }
            })
            .collect()
    }

    pub(crate) fn estimate_packet(&self, w: &Workspace, args: &Value) -> Result<grounding::Packet> {
        let path = tools::string(args, "path")?;
        ensure!(
            self.goal.as_ref().is_none_or(|g| g.allows_draft(path)),
            "Outside goal scope"
        );
        for q in self.questions.iter().filter(|q| q.is_pending()) {
            ensure!(
                records::read(w, &q.path)?
                    .metadata
                    .get("clarification_schema")
                    .is_some(),
                "Resolve legacy question first"
            );
        }
        let source = tools::string(&args["citations"][0], "path")?;
        let key = self
            .phase
            .estimate_keys()
            .find(|p| {
                self.phase
                    .previous_basis(p)
                    .is_some_and(|b| !b.full && b.publication.0 == source && b.scope.plan == path)
            })
            .context("No confirmed partial estimate for this plan and source")?;
        ensure!(
            !self.needs_source_review(key) || self.completed_source_context(w, key).is_some(),
            "Recheck this estimate's source review and pending decisions before updating the plan"
        );
        let update = self.estimate_update(w, key, tools::string(args, "content")?)?;
        ensure!(
            update.wire == *args,
            "Use the exact pinned update without other instructions or changes"
        );
        let mut expanded = update.wire;
        expanded["citations"] = Value::Array(update.citations);
        let mut packet = grounding::Packet::from_candidate(w, &expanded, update.candidate)?;
        packet.partial_line = Some(update.pin);
        packet.bind_risk_basis(
            key,
            &self
                .phase
                .previous_basis(key)
                .context("Missing estimate")?
                .question_hash,
        )?;
        Ok(packet)
    }
}

// Only local, operator-published receipts establish applicability. A plan
// annotation can require review if the session is unavailable, never grant it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Basis {
    pub(super) scope: Estimate,
    pub(super) publication: (String, String),
    pub(super) question_hash: String,
    pub(super) full: bool,
}

fn semantic_pin(d: &Document) -> Result<String> {
    let mut meta = d.metadata.clone();
    // Assignment alone does not change the reviewed scope, dependencies or table.
    let fields = meta.as_object_mut().context("Invalid PBI")?;
    fields.remove("owner");
    fields.remove("sprint");
    Ok(hash(note(meta, &d.body)?.as_bytes()))
}

// Preserve all scope prose, original estimates, roles and dependency metadata.
// Only progress fields and a parsed remaining-effort table may vary.
fn execution_pin(records: &records::Records, d: &Document) -> Result<String> {
    execution_pin_with(records, d, None, &mut BTreeMap::new())
}

fn execution_pin_with(
    records: &records::Records,
    d: &Document,
    overlay: Option<&Document>,
    digests: &mut BTreeMap<String, Result<String>>,
) -> Result<String> {
    use crate::planning::{ESTIMATE, REMAINING, effort, estimate_range, estimate_rows};
    let m = &d.metadata;
    let state = records::string(m, "delivery_status")?;
    ensure!(
        d.kind == "pbi"
            && matches!(
                state.as_str(),
                "proposed" | "ready" | "in_progress" | "blocked" | "done"
            ),
        "Invalid execution state"
    );
    let executing = state != "proposed";
    if executing {
        ensure!(
            records::truth(&m["ready_by"])
                && records::truth(&m["ready_at"])
                && !records
                    .targets(m.get("readiness_evidence"), &[])?
                    .is_empty(),
            "Missing readiness record"
        );
    }
    let feature = matches!(m["work_type"].as_str(), Some("feature" | "migration"));
    let baseline = if executing && feature {
        Some(crate::baselines::approval(records, &records::string(m, "baseline_id")?)?.0)
    } else {
        ensure!(m["baseline_id"].is_null(), "Unexpected execution baseline");
        None
    };
    let mut inputs = BTreeMap::new();
    for key in ["parents", "satisfies", "origins", "evidence"] {
        for target in records.targets(m.get(key).filter(|v| !v.is_null()), &[])? {
            let target = overlay
                .filter(|edit| edit.path == target.path)
                .cloned()
                .unwrap_or(target);
            inputs.insert(target.path.clone(), target);
        }
    }
    for name in m["contexts"].as_array().into_iter().flatten() {
        let mut found = records
            .active
            .iter()
            .filter(|g| g.kind == "glossary" && g.metadata["context"] == *name);
        let g = found.next().context("Missing glossary")?;
        ensure!(found.next().is_none(), "Ambiguous glossary");
        inputs.insert(g.path.clone(), g.clone());
    }
    let mut upstream = BTreeMap::new();
    for (path, target) in inputs {
        let fingerprint = if matches!(target.kind.as_str(), "requirement" | "prd" | "glossary") {
            if let Some(manifest) = &baseline {
                let entry =
                    &manifest["documents"][target.id.as_deref().context("Missing input ID")?];
                ensure!(
                    entry["path"] == path,
                    "Missing execution scope in approved baseline"
                );
                records::string(entry, "content_sha256")?
            } else {
                records::content_hash(&target.metadata, &target.body)?
            }
        } else {
            target.hash
        };
        upstream.insert(path, fingerprint);
    }
    if let Some(sources) = m.get("sources").filter(|v| !v.is_null()) {
        for row in sources.as_array().context("Invalid estimate sources")? {
            let path = records::string(row, "resource")?;
            let pinned = records::string(row, "sha256")?;
            let snapshot = baseline
                .as_ref()
                .and_then(|m| m["documents"].as_object())
                .is_some_and(|docs| {
                    docs.values()
                        .any(|v| v["path"] == path && v["file_sha256"] == pinned)
                });
            if snapshot {
                continue;
            }
            let digest = if let Some(edit) = overlay.filter(|edit| edit.path == path) {
                &edit.hash
            } else {
                digests
                    .entry(path.clone())
                    .or_insert_with(|| crate::sources::citation_digest(&records.workspace, &path))
                    .as_ref()
                    .map_err(|error| anyhow::anyhow!("{error:#}"))?
            };
            ensure!(digest == &pinned, "Estimate source changed: {path}");
        }
    }
    let mut body = d.body.clone();
    let initial = crate::planning::estimates::initial(&d.metadata, &body)?;
    if let Some(mut range) = estimate_range(&body, REMAINING)? {
        if !estimate_rows(&body[range.clone()], REMAINING)?.is_empty()
            || matches!(state.as_str(), "in_progress" | "blocked")
        {
            ensure!(
                initial.keys().eq(effort(&body, true)?.keys()),
                "Remaining roles must match the original estimate"
            );
        }
        // Undo only the separator inserted by the structured editor.
        let original = estimate_range(&body, ESTIMATE)?.context("Missing estimate")?;
        if original.end + 2 == range.start && &body[original.end..range.start] == "\n\n" {
            range.start = original.end;
        }
        body.replace_range(range, "");
    } else {
        ensure!(
            !matches!(state.as_str(), "in_progress" | "blocked"),
            "Missing remaining effort"
        );
    }
    let mut meta = m.clone();
    let fields = meta.as_object_mut().context("Invalid PBI")?;
    for key in [
        "owner",
        "sprint",
        "delivery_status",
        "ready_by",
        "ready_at",
        "readiness_evidence",
        "baseline_id",
    ] {
        fields.remove(key);
    }
    Ok(hash(&serde_json::to_vec(&(note(meta, &body)?, upstream))?))
}

impl Estimate {
    fn packages(&self) -> impl Iterator<Item = &String> {
        self.pins.keys().filter(|p| p.starts_with("05_Backlog/"))
    }

    fn current(&self, d: &Document) -> bool {
        if let Some(pin) = self.scope_pins.get(&d.path) {
            return semantic_pin(d).is_ok_and(|digest| &digest == pin);
        }
        // Earlier partial publications only retained the original file hash.
        self.pins.get(&d.path) == Some(&d.hash)
    }

    fn range_marker(&self, path: &str) -> Result<String> {
        let scope = self
            .scope_pins
            .get(path)
            .context("Missing reviewed package")?;
        let pin = match self.execution_pins.get(path) {
            Some(execution) => hash(&serde_json::to_vec(&(scope, execution))?),
            None => scope.clone(),
        };
        Ok(format!("{path} ({pin})"))
    }
    pub(super) fn ranges(&self, w: &Workspace) -> Result<String> {
        let mut text=if w.language()?=="zh-TW" {"確認以下工作包的現行範圍適用所列三點估算（人日），不代表指派或承諾。"}else{"The following three-point estimates (person-days) apply to current scope. No assignment or commitment."}.to_owned();
        let records = records::Records::for_edit(w)?;
        for path in self.packages() {
            let d = records::read(w, path)?;
            ensure!(
                d.kind == "pbi"
                    && d.metadata["delivery_status"] == "proposed"
                    && d.metadata["baseline_id"].is_null()
                    && d.metadata["sprint"].is_null()
                    && self.current(&d),
                "Expected unassigned proposed packages"
            );
            if !self.execution_pins.is_empty() {
                ensure!(
                    self.execution_pins.get(path) == Some(&execution_pin(&records, &d)?),
                    "Execution scope changed; review the estimates again"
                );
            }
            let table = crate::planning::estimate_range(&d.body, &["Role", "O", "M", "P"])?
                .context("Missing estimate")?;
            crate::planning::estimates::initial(&d.metadata, &d.body)?;
            text += &format!(
                "\n\n{}\n\n{}",
                self.range_marker(path)?,
                d.body[table].trim()
            );
        }
        Ok(text)
    }
}

impl Session {
    pub(in crate::runtime) fn confirm_ranges(
        &mut self,
        w: &Workspace,
        path: &str,
    ) -> Result<Value> {
        let q = records::read(w, path)?;
        let previous = self
            .phase
            .previous_basis(path)
            .context("No previous partial scope")?;
        ensure!(
            !previous.full
                && previous.scope.sibling.is_none()
                && previous.question_hash == q.hash
                && q.metadata["session_id"] == self.id
                && hash(w.read(&previous.publication.0)?.as_bytes()) == previous.publication.1,
            "Changed estimate scope"
        );
        let mut scope = previous.scope;
        let paths: Vec<_> = scope.packages().cloned().collect();
        let records = records::Records::for_edit(w)?;
        for p in paths {
            let d = records::read(w, &p)?;
            scope
                .execution_pins
                .insert(p.clone(), execution_pin(&records, &d)?);
            ensure!(
                d.metadata["sprint"].is_null(),
                "Review unassigned packages only"
            );
            scope.scope_pins.insert(p.clone(), semantic_pin(&d)?);
            scope.pins.insert(p, d.hash);
        }
        let text = scope.ranges(w)?;
        ensure!(
            self.stage_decision(w, path, &text)?,
            "Requires a current operator answer"
        );
        self.phase
            .replies
            .get_mut(path)
            .context("Missing reply")?
            .ranges = Some(scope);
        Ok(staging_notice(path))
    }
}

impl Phase {
    fn estimate_keys(&self) -> impl Iterator<Item = &String> {
        self.sizing
            .keys()
            .chain(self.held.keys().filter(|p| !self.sizing.contains_key(*p)))
    }
    pub(super) fn previous_basis(&self, path: &str) -> Option<Basis> {
        self.sizing.get(path).cloned().or_else(|| {
            let held = self.held.get(path)?;
            Some(Basis {
                scope: held.estimate.clone()?,
                publication: held.receipt.clone()?,
                question_hash: held.question_hash.clone(),
                full: false,
            })
        })
    }
}

use crate::planning::{Applicability, EstimateState};

type Decisions = BTreeMap<String, Applicability>;

pub(crate) fn applicability(w: &Workspace, docs: &[Document]) -> Result<Decisions> {
    Ok(applicability_for_edit(w, docs, None)?.0)
}

// Verify each publication once. An edit may affect its own package and
// any package that pins the edited document as evidence.
pub(crate) fn applicability_for_edit(
    w: &Workspace,
    docs: &[Document],
    candidate: Option<&Document>,
) -> Result<(Decisions, Decisions)> {
    let mut digests = BTreeMap::new();
    let mut output = Decisions::new();
    let mut edited = Decisions::new();
    let index = std::cell::OnceCell::new();
    // A removed/replaced Question cannot silently restore old table values.
    for (session, phase) in published_phases(w)? {
        for key in phase.estimate_keys() {
            let Some(b) = phase.previous_basis(key) else {
                continue;
            };
            let question = docs.iter().find(|d| d.path == *key && d.kind == "question");
            let (asset, digest) = &b.publication;
            let source = w.read(asset).ok();
            let transition = b
                .scope
                .sibling
                .as_ref()
                .and_then(|(other, _)| phase.transitions.get(other));
            let valid = question.is_some_and(|q| {
                q.metadata["session_id"] == session
                    && q.hash == b.question_hash
                    && phase.closed.get(&q.path) == Some(&q.hash)
                    && source
                        .as_ref()
                        .is_some_and(|t| hash(t.as_bytes()) == *digest)
                    && if b.full {
                        q.metadata["workflow_status"] == "resolved"
                            && q.metadata["answer_path"] == *asset
                            // The exact published asset and resolved Question above
                            // bind the reviewed section, not a new proposal rendered
                            // from today's lifecycle state of both packages.
                            && clarification::answer(w,q).is_ok_and(|answer| {
                                b.scope.packages().all(|p| {
                                    b.scope.range_marker(p).is_ok_and(|marker| {
                                        answer.lines().any(|line| line == marker)
                                    })
                                })
                            })
                    } else if let Some((other, h)) = &b.scope.sibling {
                        q.metadata["workflow_status"] == "resolved"
                            && q.metadata["answer_path"] == *asset
                            && clarification::answer(w, q).is_ok_and(|v| v == b.scope.line)
                            && docs.iter().any(|d| {
                                if d.path != *other || phase.closed.get(other) != Some(&d.hash) {
                                    return false;
                                }
                                let Some(t) = transition else {
                                    return d.hash == *h;
                                };
                                t.before == *h
                                    && t.after == d.hash
                                    && d.kind == "question"
                                    && d.metadata["session_id"] == session
                                    && !clarification::withdrawn(d)
                                    && d.metadata["workflow_status"] == "resolved"
                                    && d.metadata["answer_path"] == t.publication.0
                                    && d.metadata["answer_sha256"] == t.publication.1
                                    && clarification::answer(w, d).is_ok_and(|text| {
                                        t.expected.as_ref().is_none_or(|v| v.line == text)
                                    })
                            })
                    } else {
                        q.metadata["workflow_status"] == "open"
                            && q.id.as_ref().is_some_and(|id| {
                                source.as_ref().is_some_and(|t| {
                                    t.contains(&format!(
                                        "<!-- expected:{id} -->\n{}\n<!-- end-expected:{id} -->",
                                        b.scope.line
                                    ))
                                })
                            })
                    }
            });
            for path in b.scope.packages() {
                let original = docs.iter().find(|d| d.path == *path);
                for (overlay, target) in std::iter::once((None, &mut output))
                    .chain(candidate.map(|edit| (Some(edit), &mut edited)))
                {
                    let doc = overlay.filter(|d| d.path == *path).or(original);
                    let current = valid
                        && doc.is_some_and(|d| {
                            if b.full && !b.scope.execution_pins.is_empty() {
                                index
                                    .get_or_init(|| records::Records::for_edit(w).ok())
                                    .as_ref()
                                    .is_some_and(|r| {
                                        execution_pin_with(r, d, overlay, &mut digests).is_ok_and(
                                            |pin| b.scope.execution_pins.get(path) == Some(&pin),
                                        )
                                    })
                            } else {
                                b.scope.current(d)
                            }
                        });
                    let second = transition.filter(|_| *path != b.scope.item);
                    let state = if current && b.full {
                        EstimateState::ThreePoint
                    } else if current && *path == b.scope.item {
                        EstimateState::ExpectedOnly(b.scope.days)
                    } else if current
                        && let Some(v) = second.and_then(|t| t.expected.as_ref())
                        && v.item == *path
                    {
                        EstimateState::ExpectedOnly(v.days)
                    } else {
                        EstimateState::Pending
                    };
                    let origin = b
                        .scope
                        .sibling
                        .as_ref()
                        .filter(|_| *path != b.scope.item)
                        .map_or(key, |(other, _)| other);
                    target
                        .entry(path.clone())
                        .and_modify(|existing| existing.state = EstimateState::Pending)
                        .or_insert(Applicability {
                            question: origin.clone(),
                            question_hash: docs
                                .iter()
                                .find(|d| d.path == *origin)
                                .map(|q| q.hash.clone())
                                .unwrap_or_default(),
                            source: second.map_or(asset, |t| &t.publication.0).clone(),
                            sha256: second.map_or_else(
                                || {
                                    source
                                        .as_ref()
                                        .map(|t| hash(t.as_bytes()))
                                        .unwrap_or_default()
                                },
                                |t| t.publication.1.clone(),
                            ),
                            state,
                        });
                }
            }
        }
    }
    // Pre-contract plans already present in portable Vaults keep explicit
    // pending scope and PBI source pins even if a local session is missing.
    for plan in docs.iter().filter(|d| d.kind == "delivery_plan") {
        for row in plan.metadata["pending_decisions"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            if row["affected_path"] != plan.path {
                continue;
            }
            let pins = plan.metadata["sources"].as_array().into_iter().flatten();
            let question = format!("07_Decisions/{id}.md");
            if !pins
                .clone()
                .any(|p| p["resource"] == question && p["sha256"] == row["question_sha256"])
            {
                continue;
            }
            let affected = docs
                .iter()
                .find(|d| d.path == question)
                .filter(|q| q.kind == "question")
                .and_then(|q| {
                    let records = index
                        .get_or_init(|| records::Records::for_edit(w).ok())
                        .as_ref()?;
                    clarification::active_roots(records, &q.metadata).ok()
                });
            for pin in pins {
                let Some(path) = pin["resource"]
                    .as_str()
                    .filter(|s| s.starts_with("05_Backlog/"))
                else {
                    continue;
                };
                if affected.as_ref().is_some_and(|list| !list.contains(path)) {
                    continue;
                }
                let entry = output.entry(path.into()).or_insert_with(|| Applicability {
                    question: question.clone(),
                    question_hash: String::new(),
                    source: plan.path.clone(),
                    sha256: plan.hash.clone(),
                    state: EstimateState::Pending,
                });
                if entry.question != question {
                    entry.state = EstimateState::Pending;
                    if let Some(other) = edited.get_mut(path) {
                        other.state = EstimateState::Pending;
                    }
                }
            }
        }
    }
    Ok((output, edited))
}

// Read only phase metadata for publications, never infer decisions from Chat text.
fn published_phases(w: &Workspace) -> Result<Vec<(String, Phase)>> {
    let Some(conn) = crate::storage::read_snapshot(&w.path(".pm-agent/runtime.sqlite3")?)? else {
        return Ok(vec![]);
    };
    let mut stmt = conn.prepare(
        "SELECT id, json_extract(payload,'$.phase') FROM sessions
         WHERE json_valid(payload) AND json_extract(payload,'$.id')=id
         AND (json_type(payload,'$.phase.sizing')='object' OR
              EXISTS (SELECT 1 FROM json_each(payload,'$.phase.held')
                      WHERE json_type(value,'$.estimate')='object'))",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    rows.map(|row| {
        let (id, data) = row?;
        Ok((
            id,
            serde_json::from_str(&data).context("Cannot verify published estimate scope")?,
        ))
    })
    .collect()
}

impl Session {
    // A pending projection alone can also indicate an invalid receipt. Require
    // the live split pair, its original sibling pin and a valid first decision.
    pub(crate) fn design_pair(
        w: &Workspace,
        r: &records::Records,
        q: &Document,
    ) -> Result<(String, String, Value)> {
        let states = applicability(w, &r.active)?;
        let mut pair = None;
        for (session, phase) in published_phases(w)? {
            if q.metadata["session_id"] != session
                || phase.closed.get(&q.path) != Some(&q.hash)
                || phase.has_reply(&q.path)
            {
                continue;
            }
            for key in phase.estimate_keys() {
                let Some(b) = phase.previous_basis(key) else {
                    continue;
                };
                let s = &b.scope;
                if b.full
                    || !s
                        .sibling
                        .as_ref()
                        .is_some_and(|(p, h)| p == &q.path && h == &q.hash)
                {
                    continue;
                }
                let path = s
                    .packages()
                    .find(|p| **p != s.item)
                    .context("Missing second package")?;
                let first = states.get(&s.item).context("Missing published estimate")?;
                let pending = states.get(path).context("Missing pending estimate")?;
                ensure!(
                    pair.is_none()
                        && first.state == EstimateState::ExpectedOnly(s.days)
                        && first.question == *key
                        && pending.state == EstimateState::Pending
                        && pending.question == q.path
                        && pending.source == first.source
                        && pending.sha256 == first.sha256
                        && s.pins.get(path) == Some(&records::read(w, path)?.hash)
                        && clarification::active_roots(r, &q.metadata)?
                            == [path.clone(), s.plan.clone()].into_iter().collect(),
                    "Expected one current split estimate publication"
                );
                pair = Some((path.clone(), s.plan.clone(), json!(first)));
            }
        }
        pair.context("Requires a published split estimate with its original unanswered sibling")
    }
}

#[cfg(test)]
mod revision_tests {
    use super::*;
    #[test]
    fn plan_comparison_lines_keep_links_and_formulas() {
        let raw = "# 原計畫\n\n依[原決定](../07_Decisions/QUESTION-A.md)，以 `(O+4M+P)/6` 計，兩包期望分別 2 與 1 人日。\n\n- B 開發、C 測試僅為可討論的順序。\n\n排除電子郵件。";
        let cmd = |ids: Value| format!("{UPDATE}\n{}", json!({"comparison_units":ids}));
        let linked = "[團隊會議原文](../01_Sources/Assets/cap.md)的原整包估算：開發 1／2／3 人日；測試尚待確認。";
        let prefixed = qualify(linked, &cmd(json!([1])), "zh-TW").unwrap();
        assert!(prefixed.starts_with("【歷史情境") && prefixed.ends_with(linked));
        for invalid in [
            "[id]: destination",
            "[only](doc.md)",
            "![image](doc.md)",
            "[link](doc.md) | column",
            "[ ] task",
            "[broken](path",
        ] {
            assert!(qualify(invalid, &cmd(json!([1])), "en").is_err());
        }
        let candidate = qualify(raw, &cmd(json!([2, 3])), "zh-TW").unwrap();
        assert_eq!(candidate.matches("歷史情境").count(), 2);
        assert!(candidate.contains("依[原決定](../07_Decisions/QUESTION-A.md)，以 `(O+4M+P)/6` 計，兩包期望分別 2 與 1 人日。"));
        assert!(candidate.contains("- 【") && candidate.ends_with("排除電子郵件。"));
        for ids in [
            json!([]),
            json!([1]),
            json!([2, 2]),
            json!([0]),
            json!([9]),
            json!(["2"]),
        ] {
            assert!(qualify(raw, &cmd(ids), "zh-TW").is_err());
        }
        for v in [
            "# Heading",
            "    code",
            "| column |",
            "~~~\nline\n~~~",
            "> quote",
            "<a>",
        ] {
            assert!(qualify(v, &cmd(json!([1])), "en").is_err());
        }
        assert!(
            qualify(
                raw,
                &format!(
                    "{UPDATE}\n{}",
                    json!({"comparison_units":[2],"replace":"Approved"})
                ),
                "en"
            )
            .is_err()
        );
    }
    #[test]
    fn partial_estimate_review_captured_plan_units() {
        assert_eq!(grounding::risk_heading("zh-TW"), "估算風險更新");
        let standalone = format!("{UPDATE}\n{}", json!([[1, "尚未確認"]]));
        let original = "依 `(FTE × 5 − 0) × 0.8`，估算尚未確認。";
        let marked = qualify(original, &standalone, "zh-TW").unwrap();
        assert!(marked.starts_with("依 `(FTE × 5 − 0) × 0.8`，估算【原"));
        for bad in [
            "依 `尚未確認`。",
            "依 `FTE 尚未確認",
            "依 ``FTE`` 尚未確認",
            "依 \\`FTE` 尚未確認",
        ] {
            assert!(qualify(bad, &standalone, "zh-TW").is_err());
        }
        let old = include_str!("../../../tests/fixtures/estimate-prior.txt");
        let a = "尚未取得團隊對此顯示方式是否包含在原整包估算內的確認";
        let b = "缺號顯示的估算適用性未確認";
        let command = |entries: Value| format!("{UPDATE}\n{entries}");
        let revised = qualify(old, &command(json!([[3, a], [9, b]])), "zh-TW").unwrap();
        assert_eq!(qualify(old, UPDATE, "zh-TW").unwrap(), old);
        let mut restored = revised.clone();
        for text in [a, b] {
            let label =
                format!("【原估算適用性說明（僅作歷史對照，確認範圍見下方預期值）：「{text}」】");
            assert!(revised.contains(&label));
            restored = restored.replacen(&label, text, 1);
        }
        assert_eq!(restored, old);
        for invalid in [
            json!([[3, a], [3, a]]),
            json!([[9, a]]),
            json!([[0, b]]),
            json!([[3, "BRD"]]),
            json!([[3, "QA confirmed"]]),
            json!([[3, a, "approved"]]),
            json!([[6, "列印"]]),
        ] {
            assert!(qualify(old, &command(invalid), "zh-TW").is_err());
        }
        let select = command(json!([[1, "old"]]));
        for body in [
            "old old",
            "# old",
            "| old |",
            "[old](dest)",
            "[x](old)",
            "    old",
        ] {
            assert!(qualify(body, &select, "en").is_err());
        }
        assert!(qualify("```\nold\n```", &command(json!([[2, "old"]])), "en").is_err());
    }
}
