//! An operator-confirmed projection of one expected effort, never a resolution
//! of a combined sizing question. The application owns the entire plan delta.
use super::*;

pub(crate) const UPDATE: &str = "@append-reviewed-estimate-risk";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Estimate {
    plan: String,
    // Absent on legacy combined questions. A separate pending question
    // never supplies a decision and is pinned independently of the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sibling: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    scope_pins: BTreeMap<String, String>,
    pub(super) item: String,
    days: f64,
    pub(super) pins: BTreeMap<String, String>,
    pub(super) line: String,
    pub(super) risk: String,
}

struct Update {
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
                && m["affected_ids"] == json!([])
                && m["clarification_schema"] == clarification::PROFILE
                && days.is_finite()
                && days > 0.,
            "Expected an open scoped question and positive expected effort"
        );
        let paths = m["affected_paths"]
            .as_array()
            .context("Missing affected paths")?;
        let mut paths = paths.clone();
        let sibling = if let Some(path) = pending {
            let other = records::read(w, path)?;
            clarification::validate_recipient(
                &records::Records::load(w)?,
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
                    && meta["blocking_scope"] == "records"
                    && meta["affected_ids"] == json!([]),
                "Expected a separate unanswered sizing question in this session"
            );
            let affected = meta["affected_paths"]
                .as_array()
                .context("Missing pending scope")?;
            let shared = paths
                .iter()
                .find(|v| v.as_str().is_some_and(|s| s.starts_with("09_Operations/")))
                .context("Missing shared plan")?;
            ensure!(
                paths.len() == 2
                    && paths.contains(&json!(item))
                    && affected.len() == 2
                    && affected.contains(shared)
                    && !affected.contains(&json!(item)),
                "Require distinct package questions with the same plan"
            );
            let additional = affected
                .iter()
                .find(|v| *v != shared)
                .context("Missing other package")?
                .clone();
            paths.push(additional);
            Some((other.path, other.hash))
        } else {
            None
        };
        let mut pins = BTreeMap::new();
        let mut scope_pins = BTreeMap::new();
        let mut work = BTreeMap::new();
        let mut plan = None;
        for p in paths {
            let path = p.as_str().context("Expected path")?;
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
                        && d.metadata["workflow_status"].is_null()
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
        let (line, risk) = if w.language()? == "zh-TW" {
            (
                format!("{id}：本次範圍的整包預期工作量為 {days} 人日，僅確認預期值。"),
                format!(
                    "{other} 的工作量仍待確認。原三點估算與容量僅供情境比較，容量不等於工作量。合計、交接與交付時間未定，未指派人員或迭代。"
                ),
            )
        } else {
            (
                format!(
                    "{id}: only the expected effort for the whole current package is confirmed at {days} person-days."
                ),
                format!(
                    "{other} effort remains open. Earlier ranges and capacity are comparisons only. Capacity is not effort. Total, handoff and dates remain open. No owner or iteration assigned."
                ),
            )
        };
        Ok(Self {
            sibling,
            scope_pins,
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
        reply.estimate = Some(estimate);
        if pending.is_some() {
            reply.hold = None;
            return Ok(staging_notice(path));
        }
        reply.hold = Some(Hold::Deferred);
        Ok(
            json!({"status":"partial_estimate_staged","instruction":"Keep the original question open. Stop for /finish-grilling review. Do not ask again or write yet."}),
        )
    }

    fn estimate_update(&self, w: &Workspace, path: &str) -> Result<Update> {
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
        let wire = json!({"path":e.plan,"expected_hash":e.pins[&e.plan],"content":UPDATE,"citations":[{"path":asset,"sha256":digest}]});
        let (mut meta, body) = parse_note(&w.read(&e.plan)?)?;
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
        meta["version"] = json!(
            records::positive_version(&meta)?
                .checked_add(1)
                .context("Version overflow")?
        );
        meta["pending_decisions"] = json!([{"id":open.id,"question":e.risk,"question_sha256":open.hash,"affected_path":e.plan}]);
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
            wire,
            candidate,
            citations,
            pin: (asset.clone(), line, e.line.clone()),
        })
    }

    pub(in crate::runtime) fn estimate_context(&self, w: &Workspace) -> String {
        self.phase.estimate_keys().filter(|p|self.phase.previous_basis(p).is_some_and(|b|!b.full)).map(|path|{
            match self.estimate_update(w,path){
                Ok(Update {wire,..})=>format!("\nThe partial estimate is ALREADY published; do not request /finish-grilling again. Operator confirmed only one expected effort. Keep the outstanding estimate question open. For the independent risk update use write_draft with exactly these arguments. The application preserves prior pins and renders only the reviewed addendum. Do not rewrite PBIs, re-ask or schedule. {wire}\n"),
                Err(_)=>"\nNo repeat update: prior plan or evidence changed. Inspect existing plan first. Keep residual estimates open.\n".into()
            }
        }).collect()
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
        let update = self.estimate_update(w, key)?;
        ensure!(
            update.wire == *args,
            "Use the exact pinned update without other instructions or changes"
        );
        let mut expanded = update.wire;
        expanded["citations"] = Value::Array(update.citations);
        let mut packet = grounding::Packet::from_candidate(w, &expanded, update.candidate)?;
        packet.partial_line = Some(update.pin);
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

    pub(super) fn ranges(&self, w: &Workspace) -> Result<String> {
        let mut text=if w.language()?=="zh-TW" {"確認以下工作包的現行範圍適用所列三點估算（人日），不代表指派或承諾。"}else{"The following three-point estimates (person-days) apply to current scope. No assignment or commitment."}.to_owned();
        for path in self.packages() {
            let d = records::read(w, path)?;
            ensure!(
                d.kind == "pbi"
                    && d.metadata["delivery_status"] == "proposed"
                    && d.metadata["baseline_id"].is_null(),
                "Expected unassigned proposed packages"
            );
            let table = crate::planning::estimate_range(&d.body, &["Role", "O", "M", "P"])?
                .context("Missing estimate")?;
            crate::planning::effort(&d.body, false)?;
            text += &format!(
                "\n\n{} ({})\n\n{}",
                path,
                semantic_pin(&d)?,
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
        for p in paths {
            let d = records::read(w, &p)?;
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

pub(crate) fn applicability(
    w: &Workspace,
    docs: &[Document],
) -> Result<BTreeMap<String, Applicability>> {
    let mut output = BTreeMap::new();

    let mut add = |path: &str, value: Applicability| {
        output
            .entry(path.to_owned())
            .and_modify(|existing: &mut Applicability| existing.state = EstimateState::Pending)
            .or_insert(value);
    };
    // A removed/replaced Question cannot silently restore old table values.
    for (session, phase) in published_phases(w)? {
        for key in phase.estimate_keys() {
            let Some(b) = phase.previous_basis(key) else {
                continue;
            };
            let question = docs.iter().find(|d| d.path == *key && d.kind == "question");
            let (asset, digest) = &b.publication;
            let source = w.read(asset).ok();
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
                            && clarification::answer(w, q)
                                .is_ok_and(|answer| b.scope.ranges(w).is_ok_and(|t| t == answer))
                    } else if let Some((other, h)) = &b.scope.sibling {
                        q.metadata["workflow_status"] == "resolved"
                            && q.metadata["answer_path"] == *asset
                            && clarification::answer(w, q).is_ok_and(|v| v == b.scope.line)
                            && phase.closed.get(other) == Some(h)
                            && docs.iter().any(|d| d.path == *other && d.hash == *h)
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
                let current = valid && docs.iter().any(|d| d.path == *path && b.scope.current(d));
                let state = if current && b.full {
                    EstimateState::ThreePoint
                } else if current && *path == b.scope.item {
                    EstimateState::ExpectedOnly(b.scope.days)
                } else {
                    EstimateState::Pending
                };
                let origin = b
                    .scope
                    .sibling
                    .as_ref()
                    .filter(|_| *path != b.scope.item)
                    .map_or(key, |(other, _)| other);
                add(
                    path,
                    Applicability {
                        question: origin.clone(),
                        question_hash: docs
                            .iter()
                            .find(|d| d.path == *origin)
                            .map(|q| q.hash.clone())
                            .unwrap_or_default(),
                        source: asset.clone(),
                        sha256: source
                            .as_ref()
                            .map(|t| hash(t.as_bytes()))
                            .unwrap_or_default(),
                        state,
                    },
                );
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
                .and_then(|q| q.metadata["affected_paths"].as_array());
            for pin in pins {
                let Some(path) = pin["resource"]
                    .as_str()
                    .filter(|s| s.starts_with("05_Backlog/"))
                else {
                    continue;
                };
                if affected.is_some_and(|list| !list.iter().any(|p| p == path)) {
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
                }
            }
        }
    }
    Ok(output)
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
