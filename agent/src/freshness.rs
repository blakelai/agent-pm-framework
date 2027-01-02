//! Diagnostic comparison only. Never re-pin authored records or rewrite run history.
use crate::{
    records::{self, Records},
    workspace::{Document, hash},
};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Serialize)]
pub(crate) struct Issue {
    pub downstream: String,
    pub source: String,
    pub recorded: Option<String>,
    pub current: Option<String>,
    pub status: &'static str,
    pub impact: &'static str,
}

impl Issue {
    pub fn code(&self) -> &'static str {
        match self.status {
            "claim_proof" => "CLAIM_PROOF",
            "stale" => "SOURCE_PIN_STALE",
            "missing" => "SOURCE_PIN_MISSING",
            "unpinned" => "SOURCE_PIN_ABSENT",
            "malformed" => "SOURCE_PIN_MALFORMED",
            _ => "SOURCE_PIN_UNAVAILABLE",
        }
    }
    pub fn message(&self) -> String {
        if self.status == "claim_proof" {
            return format!(
                "{}: {}. Re-read the evidence and submit for review.",
                self.downstream, self.source
            );
        }
        format!(
            "{} → {}: {} (recorded {}, current {}). {}. Review the affected draft; pins were not updated.",
            self.downstream,
            self.source,
            self.status,
            self.recorded.as_deref().unwrap_or("unknown"),
            self.current.as_deref().unwrap_or("unknown"),
            self.impact
        )
    }
}

// Recover only the exact historical source used by a supported review of these
// exact TC bytes. Never read an arbitrary earlier working version by ID.
fn reviewed_pbi(r: &Records, tc: &Document, pbi: &Document, pin: &str) -> Option<Document> {
    let db = crate::storage::read_snapshot(&r.workspace.path(".pm-agent/runtime.sqlite3").ok()?)
        .ok()??;
    let text: String = db
        .query_row(
            "SELECT json_extract(src.value,'$.content')
         FROM sessions s, json_each(s.payload,'$.draft_reviews') review,
              json_each(review.value,'$.packet.sources') src
         WHERE json_extract(review.value,'$.outcome')='supported'
           AND json_extract(review.value,'$.packet.path')=?1
           AND json_extract(review.value,'$.packet.candidate_sha256')=?2
           AND json_extract(src.value,'$.path')=?3 AND json_extract(src.value,'$.sha256')=?4
         LIMIT 1",
            [&tc.path, &tc.hash, &pbi.path, pin],
            |row| row.get(0),
        )
        .ok()?;
    if hash(text.as_bytes()) != pin {
        return None;
    }
    let old = records::parse_document(&pbi.path, &text).ok()?;
    (old.kind == "pbi" && old.id.is_some() && old.id == pbi.id).then_some(old)
}

pub(crate) fn basis(doc: &Document) -> Value {
    let mut m = doc.metadata.clone();
    if let Some(obj) = m.as_object_mut() {
        for field in [
            "sprint",
            "ready_after",
            "due_date",
            "delivery_status",
            "acceptance_evidence",
            "dod_evidence",
        ] {
            obj.remove(field);
        }
    }
    m
}

fn impact(r: &Records, d: &Document, current: &Document, pin: &str) -> &'static str {
    if d.kind == "testcase"
        && current.kind == "pbi"
        && let Some(old) = records::read(&r.workspace, &current.path)
            .ok()
            .filter(|old| old.hash == pin && old.kind == "pbi" && old.id == current.id)
            .or_else(|| reviewed_pbi(r, d, current, pin))
    {
        if old.body == current.body && basis(&old) == basis(current) {
            return "unchanged_ac_basis";
        }
        // Equal labels (or even equal lines) cannot discharge a changed
        // paragraph, parent or other unstructured scope condition.
        let Ok(linked) = crate::traceability::case_criteria(r, d) else {
            return "review_required";
        };
        if !linked.iter().any(|(id, _)| Some(id) == current.id.as_ref()) {
            return "review_required";
        }
        let declared = |body: &str| {
            crate::traceability::declarations(body)
                .into_iter()
                .filter(|(ac, _)| {
                    linked
                        .iter()
                        .any(|(id, label)| Some(id) == current.id.as_ref() && ac == label)
                })
                .collect::<Vec<_>>()
        };
        if declared(&old.body) != declared(&current.body) {
            return "ac_declarations_changed";
        }
        return "same_declaration_lines_review_context";
    }
    "review_required"
}

fn direct(r: &Records, d: &Document, inputs: &mut Vec<String>) -> Vec<Issue> {
    let Some(raw) = d.metadata.get("sources") else {
        return vec![];
    };
    let rows = raw
        .as_array()
        .map(Vec::as_slice)
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| std::slice::from_ref(raw));
    let mut out = vec![];
    for row in rows {
        let path = row["resource"].as_str().unwrap_or("");
        let current = r.active.iter().find(|a| a.path == path);
        // Scope of a verified adoption is historical. Keep it in trace,
        // outside both freshness diagnostics and prerequisite ordering.
        if current.is_some_and(|t| crate::traceability::adoption::adopted(r, d, t)) {
            continue;
        }
        if raw.is_array() && row["resource"].is_string() {
            inputs.push(path.to_owned());
        }
        let pin = crate::traceability::digest(row);
        let mut issue = Issue {
            downstream: d.path.clone(),
            source: path.to_owned(),
            recorded: pin.map(str::to_owned),
            current: None,
            status: "malformed",
            impact: "review_required",
        };
        if let Some(pin) = pin
            && crate::vault_paths::readable_knowledge(path)
            && let Ok(file) = r.workspace.path(path)
        {
            let digest = current
                .map(|a| a.hash.clone())
                .or_else(|| crate::sources::citation_digest(&r.workspace, path).ok());
            if digest.as_deref() == Some(pin) {
                continue;
            }
            issue.status = match &digest {
                Some(_) => "stale",
                None if file.try_exists().ok() == Some(false) => "missing",
                None => "unavailable",
            };
            issue.current = digest;
            if let Some(source) = current {
                issue.impact = impact(r, d, source, pin);
            }
        }
        out.push(issue);
    }
    if crate::traceability::supports_case_mapping(d)
        && d.metadata.get("covers_ac").is_some()
        && crate::traceability::case_criteria(r, d).is_err()
    {
        out.push(Issue {
            downstream: d.path.clone(),
            source: "covers_ac".into(),
            recorded: None,
            current: None,
            status: "malformed",
            impact: "review_required",
        });
    }
    if crate::traceability::supports_case_mapping(d)
        && let Ok(links) = crate::traceability::case_criteria(r, d)
    {
        if d.metadata["version"].as_u64().is_some() {
            for (id, ac) in &links {
                let Ok(owner) = r.by_id(id) else { continue };
                if crate::records::positive_version(&owner.metadata).is_err()
                    || crate::traceability::verify_basis(r, owner, ac).is_err()
                {
                    out.push(Issue {
                        downstream: d.path.clone(),
                        source: format!("{id}#{ac}"),
                        recorded: None,
                        current: Some(owner.hash.clone()),
                        status: "unpinned",
                        impact: "review_required",
                    });
                }
            }
        }
        for id in links.into_iter().map(|(id, _)| id).collect::<BTreeSet<_>>() {
            if let Ok(item) = r.by_id(&id)
                && !rows.iter().any(|v| v["resource"] == item.path)
            {
                out.push(Issue {
                    downstream: d.path.clone(),
                    source: item.path.clone(),
                    recorded: None,
                    current: Some(item.hash.clone()),
                    status: "unpinned",
                    impact: "review_required",
                });
            }
        }
    }
    out
}

#[derive(Default)]
pub(crate) struct Inventory {
    pub issues: BTreeMap<String, Vec<Issue>>,
    edges: BTreeMap<String, Vec<String>>,
    excluded: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
}
impl Inventory {
    pub fn scan(r: &Records) -> Self {
        Self::inspect(r, None)
    }

    // A submission is asking for a new review. Its predecessor's proof
    // describes different bytes and cannot attest or veto the proposed unit.
    // Keep all candidate pin diagnostics and all upstream receipt checks.
    pub fn for_submission(r: &Records, candidate: &Document) -> Self {
        Self::inspect(r, Some(&candidate.path))
    }

    fn inspect(r: &Records, replacing: Option<&str>) -> Self {
        let mut index = Self::default();
        for d in &r.active {
            if replacing != Some(d.path.as_str()) {
                let proof = crate::claims::report(&r.workspace, &d.path, &d.hash, 1, 0);
                if matches!(
                    proof["state"].as_str(),
                    Some("review_required" | "unavailable")
                ) {
                    index.issues.entry(d.path.clone()).or_default().push(Issue {
                        downstream: d.path.clone(),
                        source: proof["reason"]
                            .as_str()
                            .unwrap_or("Claim proof unavailable")
                            .into(),
                        recorded: None,
                        current: None,
                        status: "claim_proof",
                        impact: "review_required",
                    });
                }
            }
            if d.metadata.get("sources").is_some() {
                let mut inputs = Vec::new();
                index
                    .issues
                    .entry(d.path.clone())
                    .or_default()
                    .extend(direct(r, d, &mut inputs));
                index.edges.insert(d.path.clone(), inputs);
                if let Ok(edges) = crate::traceability::excluded_edges(r, d)
                    && !edges.is_empty()
                {
                    index.excluded.insert(d.path.clone(), edges);
                }
            }
        }
        index
    }

    pub fn upstream(&self, d: &Document) -> Vec<&Issue> {
        let mut seen = BTreeSet::new();
        let mut todo = vec![&d.path];
        let mut out = vec![];
        while let Some(path) = todo.pop() {
            if seen.insert(path) {
                let relevant = |source: &str| {
                    !self
                        .excluded
                        .get(&d.path)
                        .and_then(|e| e.get(path))
                        .is_some_and(|blocked| blocked.contains(source))
                };
                out.extend(
                    self.issues
                        .get(path)
                        .into_iter()
                        .flatten()
                        .filter(|i| relevant(&i.source)),
                );
                todo.extend(
                    self.edges
                        .get(path)
                        .into_iter()
                        .flatten()
                        .filter(|p| relevant(p)),
                );
            }
        }
        out
    }
}

// Only the new transition is gated. A legacy case without a pin inventory
// remains subject to its existing execution-baseline and passing-run checks.
pub(crate) fn check_transition(r: &Records, item: &Document) -> Result<()> {
    let map = crate::traceability::acceptance(r, item)?;
    let index = Inventory::scan(r);
    for tc in map.values().flatten().collect::<BTreeSet<_>>() {
        let case = r.by_id(tc)?;
        for issue in index.upstream(case) {
            ensure!(
                issue.impact == "unchanged_ac_basis",
                "Review {tc} before marking this PBI done. {}",
                issue.message()
            );
        }
    }
    Ok(())
}

// This projection describes work to inspect, never authority to write. A
// relationship (e.g. satisfies) is not a recorded version of a source.
#[derive(Default, Serialize)]
pub(crate) struct Review<'a> {
    pub(crate) frontier: Vec<&'a str>,
    steps: Vec<Step<'a>>,
}
#[derive(Serialize)]
struct Step<'a> {
    path: &'a str,
    target_sha256: &'a str,
    state: &'static str,
    upstream: Vec<&'a str>,
    issues: &'a [Issue],
}

impl Review<'_> {
    pub(crate) fn is_current(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn summary(&self) -> String {
        if self.steps.is_empty() {
            return String::new();
        }
        let mut text = String::from(
            "Source re-review (recorded versions only). Inspect current evidence and resubmit supported drafts upstream first. Recompute after each save.\n",
        );
        for step in &self.steps {
            text.push_str(&format!("- {} {}\n", step.state, step.path));
            for issue in step.issues {
                text.push_str(&format!("  - {} {}\n", issue.status, issue.source));
            }
            if !step.upstream.is_empty() {
                text.push_str(&format!("  - upstream: {}\n", step.upstream.join(", ")));
            }
        }
        text
    }
}

impl Inventory {
    // impact includes descendants of the requested source and their prerequisites.
    // A failed draft instead needs only the evidence feeding its own citations.
    pub fn review<'a>(&'a self, r: &'a Records, source: Option<&str>) -> Review<'a> {
        self.project(r, source, None)
    }
    pub(crate) fn project<'a>(
        &'a self,
        r: &'a Records,
        source: Option<&str>,
        roots: Option<&[String]>,
    ) -> Review<'a> {
        let docs = r
            .active
            .iter()
            .map(|d| (d.path.as_str(), d))
            .collect::<BTreeMap<_, _>>();
        let mut ids = BTreeMap::new();
        let mut children: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut parents: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (&path, d) in &docs {
            if let Some(id) = &d.id {
                *ids.entry(id).or_insert(0usize) += 1;
            }
            for input in self.edges.get(path).into_iter().flatten() {
                children.entry(input).or_default().insert(path);
                if docs.contains_key(input.as_str()) {
                    parents.entry(path).or_default().insert(input);
                }
            }
        }
        let mut scope = BTreeSet::new();
        if let Some(source) = source {
            let mut todo = vec![source];
            while let Some(p) = todo.pop() {
                if scope.insert(p) {
                    todo.extend(children.get(p).into_iter().flatten().copied());
                }
            }
        }
        if let Some(roots) = roots {
            scope.extend(roots.iter().map(String::as_str));
        }
        let mut todo: Vec<_> = scope.iter().copied().collect();
        while let Some(p) = todo.pop() {
            for &input in parents.get(p).into_iter().flatten() {
                if scope.insert(input) {
                    todo.push(input);
                }
            }
        }
        let mut remaining = docs
            .keys()
            .copied()
            .filter(|p| source.is_none() && roots.is_none() || scope.contains(p))
            .map(|p| (p, parents.get(p).map_or(0, BTreeSet::len)))
            .collect::<BTreeMap<_, _>>();
        let mut ready = remaining
            .iter()
            .filter_map(|(&p, &n)| (n == 0).then_some(p))
            .collect::<BTreeSet<_>>();
        let mut result = Review::default();
        let mut affected = BTreeSet::new();
        while let Some(p) = ready.pop_first() {
            remaining.remove(p);
            let d = docs[p];
            let upstream = parents
                .get(p)
                .into_iter()
                .flatten()
                .copied()
                .filter(|s| affected.contains(s))
                .filter(|s| {
                    !self
                        .excluded
                        .get(p)
                        .is_some_and(|edges| edges.contains_key(*s))
                        || self
                            .upstream(d)
                            .iter()
                            .any(|issue| issue.downstream != d.path)
                })
                .collect::<Vec<_>>();
            let issues = self.issues.get(p).map(Vec::as_slice).unwrap_or_default();
            let state = if d.id.as_ref().is_some_and(|id| ids[id] > 1) {
                "ambiguous_id"
            } else if issues.iter().any(|x| x.status != "stale") {
                "resolve_source"
            } else if !upstream.is_empty() {
                "wait_for_upstream"
            } else if !issues.is_empty()
                && (d.metadata["doc_status"] != "draft"
                    || !d.metadata["baseline_id"].is_null()
                    || d.kind == "question"
                    || crate::draft_lifecycle::check_decision(&d.metadata).is_err())
            {
                "controlled_review"
            } else if !issues.is_empty() {
                result.frontier.push(p);
                "review_now"
            } else {
                "current"
            };
            if state != "current" {
                affected.insert(p);
                result.steps.push(Step {
                    path: p,
                    target_sha256: &d.hash,
                    state,
                    upstream,
                    issues,
                });
            }
            for &next in children.get(p).into_iter().flatten() {
                if let Some(count) = remaining.get_mut(next) {
                    *count -= 1;
                    if *count == 0 {
                        ready.insert(next);
                    }
                }
            }
        }
        // Kahn residual includes consumers depending on a cycle. Do not
        // misidentify all residual vertices as cycle members.
        for &p in remaining.keys() {
            result.steps.push(Step {
                path: p,
                target_sha256: &docs[p].hash,
                state: "cycle_or_downstream",
                upstream: parents[p]
                    .iter()
                    .copied()
                    .filter(|s| remaining.contains_key(s) || affected.contains(s))
                    .collect(),
                issues: self.issues.get(p).map(Vec::as_slice).unwrap_or_default(),
            });
        }
        result
    }
}

pub(crate) fn hint(w: &crate::workspace::Workspace, args: &Value) -> String {
    let roots = args["citations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x["path"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let mut message = String::from(
        " Run pm validate and inspect source_review. Re-read changed evidence before resubmitting.",
    );
    if let Ok(r) = Records::for_edit(w) {
        let inventory = Inventory::scan(&r);
        let view = inventory.project(&r, None, Some(&roots));
        if !view.frontier.is_empty() {
            message.push_str(&format!(" Review first: {}.", view.frontier.join(", ")));
        } else if let Some(step) = view.steps.first() {
            message.push_str(&format!(" {}: {}.", step.state, step.path));
        }
    }
    message
}
