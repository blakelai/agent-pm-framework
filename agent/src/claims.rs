//! Immutable review projections. The Markdown selects the revision and the
//! completed native write authenticates its public projection.
use crate::{
    grounding::{Classification, Packet, Review, Support},
    workspace::{Workspace, hash, parse_note},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const ROOT: &str = "01_Sources/Claims/";
pub(crate) fn reserved(path: &str) -> bool {
    path.to_ascii_lowercase()
        .starts_with(&ROOT.to_ascii_lowercase())
}
fn digest(v: impl Serialize) -> Result<String> {
    Ok(hash(&serde_json::to_vec(&v)?))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Claim {
    claim_id: String,
    revision: u64,
    unit: usize,
    line: Option<usize>,
    statement_sha256: String,
    context_sha256: String,
    classification: Classification,
    support: Vec<Value>,
    applies_decisions: Vec<String>,
}
#[derive(Debug, Serialize, Deserialize)]
struct Page {
    schema: u8,
    document_id: String,
    path: String,
    version: i64,
    markdown_sha256: String,
    design_sha256: String,
    predecessor: Option<String>,
    policy_sha256: String,
    standard_version: u8,
    packet_sha256: String,
    review_sha256: String,
    pins: BTreeMap<String, String>,
    upstream: BTreeMap<String, String>,
    claims: Vec<Claim>,
    retired: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Receipt {
    pub path: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    design: Option<Design>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Design {
    document_id: String,
    version: i64,
    digest: String,
}
impl From<&Page> for Design {
    fn from(page: &Page) -> Self {
        Self {
            document_id: page.document_id.clone(),
            version: page.version,
            digest: page.design_sha256.clone(),
        }
    }
}
fn location(id: &str, sha: &str) -> String {
    format!("{ROOT}{}/{sha}.json", hash(id.as_bytes()))
}

// An untrusted page never selects its own digest or filesystem location.
fn prior(w: &Workspace, path: &str) -> Result<Option<Receipt>> {
    let db = w.path(".pm-agent/runtime.sqlite3")?;
    if !db.try_exists()? {
        return Ok(None);
    }
    let store = crate::store::Store::read_only(&db)?;
    store.claim_receipt(path)
}
fn load(w: &Workspace, r: &Receipt, path: &str) -> Result<Page> {
    ensure!(reserved(&r.path), "Invalid claim location");
    let raw = std::fs::read_to_string(w.path(&r.path)?)?;
    ensure!(hash(raw.as_bytes()) == r.sha256, "Claim snapshot changed");
    let page: Page = serde_json::from_str(&raw)?;
    ensure!(
        page.schema == 1 && page.path == path && location(&page.document_id, &r.sha256) == r.path,
        "Claim identity mismatch"
    );
    Ok(page)
}
fn resolve(
    w: &Workspace,
    path: &str,
    sha: &str,
    seen: &mut BTreeSet<String>,
) -> Result<(Receipt, Page)> {
    ensure!(
        seen.len() < 32 && seen.insert(path.into()),
        "Cyclic or deep proof at {path}"
    );
    let r = prior(w, path)?.context("No native review receipt")?;
    let p = load(w, &r, path)?;
    let current = w.read(path)?;
    ensure!(
        hash(current.as_bytes()) == sha,
        "Document changed during verification"
    );
    ensure!(p.markdown_sha256 == sha, "Markdown changed at {path}");
    ensure!(
        p.standard_version == crate::grounding::STANDARD_VERSION
            && p.policy_sha256 == crate::grounding::current_standard(&parse_note(&current)?.0),
        "Historical review policy"
    );
    for (source, pin) in &p.pins {
        ensure!(
            !seen.contains(source)
                && !reserved(source)
                && hash(&std::fs::read(w.path(source)?)?) == *pin,
            "Stale or cyclic source: {source}"
        );
        if let Some(proof) = p.upstream.get(source) {
            ensure!(
                resolve(w, source, pin, seen)?.0.sha256 == *proof,
                "Upstream proof changed: {source}"
            );
        }
    }
    // Decisions also depend on the current publication journal, not just Markdown.
    let questions = p
        .claims
        .iter()
        .flat_map(|c| roots(&c.support))
        .filter_map(|e| e["decision"]["path"].as_str())
        .collect::<BTreeSet<_>>();
    if !questions.is_empty() {
        let records = crate::records::Records::for_edit(w)?;
        for q in questions {
            crate::runtime::Session::verify_published_source(
                w,
                &records,
                &crate::records::read(w, q)?,
            )?;
        }
    }
    seen.remove(path);
    Ok((r, p))
}
pub(crate) fn report(w: &Workspace, path: &str, sha: &str, first: usize, last: usize) -> Value {
    match prior(w, path) {
        Ok(None) => {
            return json!({"state":"unverified","reason":"No local review receipt. Submit the document for independent review before reuse."});
        }
        Err(_) => return json!({"state":"unavailable"}),
        _ => (),
    }
    match resolve(w, path, sha, &mut BTreeSet::new()) {
        Ok((r, p)) => {
            let rows = p
                .claims
                .into_iter()
                .filter(|c| c.line.is_some_and(|n| first <= n && n <= last))
                .take(256)
                .collect::<Vec<_>>();
            json!({"state":"current","receipt":r,"document_id":p.document_id,"version":p.version,"claims":rows})
        }
        Err(e) => json!({"state":"review_required","reason":e.to_string()}),
    }
}
pub(crate) fn base(w: &Workspace, path: &str) -> Result<Option<String>> {
    prior(w, path)?
        .map(|r| {
            digest((
                &r,
                std::fs::read(w.path(&r.path)?).ok().map(|raw| hash(&raw)),
            ))
        })
        .transpose()
}

pub(crate) struct Publication {
    bytes: Vec<u8>,
    pub receipt: Receipt,
    base: Option<String>,
    path: String,
}
impl Publication {
    pub(crate) fn stage(&self, w: &Workspace) -> Result<()> {
        ensure!(self.base == base(w, &self.path)?, "Claim base changed");
        let file = w.path(&self.receipt.path)?;
        if !file.try_exists()? {
            crate::workspace::atomic_create(&file, &self.bytes)?;
        }
        ensure!(
            std::fs::read(file)? == self.bytes,
            "Conflicting claim snapshot"
        );
        Ok(())
    }
}

// The completed native receipt retains a version floor even if the
// public projection or the Markdown disappears. Older receipts require
// the exact authenticated page. A version floor never grants claim credit.
pub(crate) fn design_version(
    w: &Workspace,
    path: &str,
    m: &Value,
    body: &str,
) -> Result<Option<i64>> {
    let Some(receipt) = prior(w, path)? else {
        return Ok(None);
    };
    let last = match &receipt.design {
        Some(d) => d.clone(),
        None => Design::from(
            &load(w, &receipt, path)
                .context("Restore the original claim snapshot to verify the predecessor version")?,
        ),
    };
    ensure!(
        m["id"] == last.document_id,
        "Document path belongs to a different reviewed identity"
    );
    let changed = crate::draft_lifecycle::design_digest(m, body)? != last.digest;
    Ok(Some(
        last.version
            .checked_add(i64::from(changed))
            .context("Document version overflow")?,
    ))
}

pub(crate) fn verified(w: &Workspace, p: &Packet) -> Result<Option<Receipt>> {
    let Ok((r, page)) = resolve(w, &p.path, &p.candidate_sha256, &mut BTreeSet::new()) else {
        return Ok(None);
    };
    Ok((page.packet_sha256 == p.fingerprint()?).then_some(r))
}

// Each derived edge keeps immediate claim identities and a de-duplicated
// frontier of exact original spans, never a recursive copy of upstream pages.
fn roots(edges: &[Value]) -> impl Iterator<Item = &Value> {
    edges.iter().flat_map(|e| {
        e["origins"]
            .as_array()
            .map_or_else(|| std::slice::from_ref(e), Vec::as_slice)
    })
}
fn support(packet: &Packet, e: &Support) -> Value {
    let mut claims = Vec::new();
    let mut origins = Vec::new();
    if eligible(packet, e) {
        for c in packet
            .inherited
            .iter()
            .filter(|c| !c.structural && c.covers(e))
        {
            claims.push(json!({"document_id":c.document_id,"version":c.version,"claim_id":c.claim_id,"revision":c.revision}));
            for original in roots(&c.support) {
                if !origins.contains(original) {
                    origins.push(original.clone());
                }
            }
        }
    }
    let kind = if !claims.is_empty() {
        "upstream"
    } else if e.path.starts_with("01_Sources/Assets/CLARIFICATION-") {
        "decision"
    } else if !primary(&e.path) {
        "context"
    } else {
        "source"
    };
    let source = packet
        .sources
        .iter()
        .find(|s| s.path == e.path)
        .and_then(|s| parse_note(&s.content).ok())
        .map(|(m, _)| m)
        .unwrap_or_default();
    let decision = packet.claim_decision(e);
    let mut edge = json!({"kind":kind,"id":source["id"],"version":source["version"],"decision":decision,"path":e.path,"sha256":e.sha256,"start_line":e.start_line,"end_line":e.end_line,"claims":claims});
    if !origins.is_empty() {
        edge["origins"] = Value::Array(origins);
    }
    edge
}
pub(crate) fn prepare(w: &Workspace, p: &Packet, review: &Review) -> Result<Publication> {
    let (m, body) = parse_note(&p.candidate)?;
    let id = m["id"].as_str().context("Claim document ID")?;
    let prior = prior(w, &p.path)?;
    let old = prior
        .as_ref()
        .and_then(|r| load(w, r, &p.path).ok())
        .filter(|o| o.document_id == id);
    let offset = p.candidate.lines().count() - body.lines().count();
    let lines = body
        .lines()
        .enumerate()
        .filter_map(|(i, l)| (!l.trim().is_empty()).then_some(i + offset + 1))
        .collect::<Vec<_>>();
    let mut claims = Vec::new();
    let mut heading = String::new();
    let mut table = String::new();
    let mut used = BTreeSet::new();
    for u in &p.units {
        let a = review
            .assessments
            .iter()
            .find(|a| a.unit_id == u.id)
            .context("Missing reviewed unit")?;
        let statement_sha256 = hash(u.text.as_bytes());
        let unique = p.units.iter().filter(|unit| unit.text == u.text).count() == 1;
        let mut matches = old
            .iter()
            .flat_map(|page| &page.claims)
            .filter(|c| c.statement_sha256 == statement_sha256);
        let previous = matches
            .next()
            .filter(|_| unique && matches.next().is_none());
        let claim_id = previous.map(|c| c.claim_id.clone()).unwrap_or(digest((
            id,
            &p.candidate_sha256,
            u.id,
            &prior,
        ))?);
        used.insert(claim_id.clone());
        if u.text.starts_with('#') {
            heading.clone_from(&u.text);
        }
        if !u.text.trim_start().starts_with('|') {
            table.clear()
        } else if table.is_empty() {
            table.clone_from(&u.text);
        }
        let support = a.evidence.iter().map(|e| support(p, e)).collect::<Vec<_>>();
        let adjacent = (
            u.id.checked_sub(2).and_then(|i| p.units.get(i)),
            p.units.get(u.id),
        );
        let context_sha256 = digest((
            &heading,
            &table,
            adjacent.0.map(|u| &u.text),
            adjacent.1.map(|u| &u.text),
            &p.authoring_sha256,
            &p.plan_holds,
            &p.resolved_answers,
            &support,
            &a.classification,
            &a.applies_decisions,
        ))?;
        let revision = previous.map_or(1, |c| {
            c.revision + u64::from(c.context_sha256 != context_sha256)
        });
        claims.push(Claim {
            claim_id,
            revision,
            statement_sha256,
            unit: u.id,
            line: lines.get(u.id - 1).copied(),
            classification: a.classification.clone(),
            support,
            context_sha256,
            applies_decisions: a.applies_decisions.clone(),
        });
    }
    let retired = old
        .iter()
        .flat_map(|o| &o.claims)
        .filter(|c| !used.contains(&c.claim_id))
        .map(|c| c.claim_id.clone())
        .collect();
    let page = Page {
        schema: 1,
        document_id: id.into(),
        path: p.path.clone(),
        version: crate::records::positive_version(&m)?,
        markdown_sha256: p.candidate_sha256.clone(),
        design_sha256: crate::draft_lifecycle::design_digest(&m, &body)?,
        predecessor: prior.map(|r| r.sha256),
        policy_sha256: p.authoring_sha256.clone().context("Missing policy")?,
        standard_version: p.authoring_version.context("Missing standard")?,
        packet_sha256: p.fingerprint()?,
        review_sha256: digest(review)?,
        pins: p.pins().map(|(k, v)| (k.clone(), v.clone())).collect(),
        upstream: p
            .inherited
            .iter()
            .map(|c| (c.path.clone(), c.proof.clone()))
            .collect(),
        claims,
        retired,
    };
    let bytes = serde_json::to_vec_pretty(&page)?;
    let sha256 = hash(&bytes);
    Ok(Publication {
        receipt: Receipt {
            design: Some(Design::from(&page)),
            path: location(id, &sha256),
            sha256,
        },
        bytes,
        base: base(w, &p.path)?,
        path: p.path.clone(),
    })
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inherited {
    pub path: String,
    pub proof: String,
    pub document_id: String,
    pub version: i64,
    pub claim_id: String,
    pub revision: u64,
    pub line: usize,
    pub structural: bool,
    pub support: Vec<Value>,
}
impl Inherited {
    fn covers(&self, e: &Support) -> bool {
        e.path == self.path
            && e.start_line.is_some_and(|n| n <= self.line)
            && e.end_line.is_some_and(|n| self.line <= n)
    }
}

// Only typed parent edges can supply inherited claims. Never let a secondary
// document outside the candidate's lineage become an original by citation.
// Resolve the same typed parent paths for a proposed document before
// indexing it, whether selecting a decision or inheriting a claim.
fn parents(
    records: &crate::records::Records,
    meta: &Value,
    target: &str,
) -> Result<BTreeSet<String>> {
    let kind = crate::tools::string(meta, "type")?;
    if kind == "testcase" {
        return crate::traceability::metadata_criteria(records, meta)?
            .into_iter()
            .map(|(id, _)| Ok(records.by_id(&id)?.path.clone()))
            .collect();
    }
    let edge = if crate::draft_lifecycle::discussion(meta, target)
        || (target.starts_with("04_Requirements/")
            && crate::grounding::discussion_pair(meta, target))
    {
        Some(("parents", "brd"))
    } else {
        crate::grounding::design_parent(kind)
    };
    let Some((key, expected)) = edge else {
        return Ok(BTreeSet::new());
    };
    Ok(records
        .targets(meta.get(key), &[expected])?
        .into_iter()
        .map(|d| d.path)
        .collect())
}

pub(crate) fn primary(path: &str) -> bool {
    [
        "01_Sources/Assets/",
        "03_Systems/Snapshots/",
        "00_Governance/",
        "07_Decisions/QUESTION-",
    ]
    .iter()
    .any(|root| path.starts_with(root))
}

fn original(edge: &Value) -> bool {
    let Some(path) = edge["path"].as_str() else {
        return false;
    };
    edge["start_line"].is_number()
        && edge["end_line"].is_number()
        && (path.starts_with("01_Sources/Assets/")
            || path.starts_with("03_Systems/Snapshots/")
            || path.starts_with("00_Governance/")
            || edge["kind"] == "upstream")
}

pub(crate) fn bind(w: &Workspace, p: &mut Packet) -> Result<()> {
    let m = parse_note(&p.candidate)?.0;
    let lineage = std::cell::OnceCell::new();
    for (index, s) in p.sources.iter().enumerate() {
        if !(s.path.starts_with("04_Requirements/") || s.path.starts_with("05_Backlog/")) {
            continue;
        }
        if !lineage
            .get_or_init(|| {
                crate::records::Records::for_edit(w)
                    .and_then(|r| parents(&r, &m, &p.path))
                    .unwrap_or_default()
            })
            .contains(&s.path)
        {
            continue;
        }
        let ranges = p.eligible_ranges(index, &m);
        if ranges.is_empty() {
            continue;
        }
        let Ok((proof, page)) =
            resolve(w, &s.path, &s.sha256, &mut BTreeSet::from([p.path.clone()]))
        else {
            continue;
        };
        for c in page.claims {
            let Some(line) = c.line else { continue };
            let structural = matches!(c.classification, Classification::Structural);
            if !ranges.iter().any(|[a, b]| *a <= line && line <= *b)
                || (!structural
                    && (!matches!(c.classification, Classification::Supported)
                        || !c.support.iter().any(original)))
            {
                continue;
            }
            if m["type"] == "testcase"
                && !p
                    .reviewed_ac_lines
                    .get(&s.path)
                    .is_some_and(|lines| lines.contains(&line))
            {
                continue;
            }
            // A decision never leaves its verified scope through a secondary citation.
            if roots(&c.support).any(|e| e["kind"] == "decision" && !p.covers_decision(e)) {
                continue;
            }
            p.inherited.push(Inherited {
                path: s.path.clone(),
                proof: proof.sha256.clone(),
                document_id: page.document_id.clone(),
                version: page.version,
                claim_id: c.claim_id,
                revision: c.revision,
                line,
                structural,
                support: c.support,
            });
        }
    }
    Ok(())
}

pub(crate) fn eligible(p: &Packet, e: &Support) -> bool {
    if p.authoring_version != Some(crate::grounding::STANDARD_VERSION) {
        return false;
    }
    let (Some(a), Some(b)) = (e.start_line, e.end_line) else {
        return false;
    };
    // Do not bridge a gap in authority with an adjacent supported statement.
    let Some(source) = p.sources.iter().find(|s| s.path == e.path) else {
        return false;
    };
    let mut found = false;
    for (i, line) in source
        .content
        .lines()
        .enumerate()
        .take(b)
        .skip(a.saturating_sub(1))
    {
        if line.trim().is_empty() {
            continue;
        }
        let Some(c) = p
            .inherited
            .iter()
            .find(|c| c.path == e.path && c.line == i + 1)
        else {
            return false;
        };
        found |= !c.structural;
    }
    found
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Reference {
    path: String,
    sha256: String,
    first: u64,
    last: u64,
    proof: Option<String>,
    decision: Option<(String, String, u64, u64)>,
}
pub(crate) type Handles = BTreeMap<String, Reference>;
impl Reference {
    fn issue(self, handles: &mut Handles, session: &str) -> Result<String> {
        let key = format!(
            "{}{}",
            if self.decision.is_some() { "D" } else { "E" },
            digest((session, &self))?
        );
        handles.insert(key.clone(), self);
        Ok(key)
    }
    pub(crate) fn expand(
        &self,
        w: &Workspace,
        path: &str,
        m: &Value,
        decision: bool,
    ) -> Result<Vec<(String, String, u64, u64)>> {
        ensure!(
            self.path != path && self.decision.is_some() == decision,
            "Wrong proof kind or self-citation"
        );
        let text = w.read(&self.path)?;
        ensure!(
            hash(text.as_bytes()) == self.sha256,
            "Referenced document changed. Read again."
        );
        let mut items = vec![(
            self.path.clone(),
            self.sha256.clone(),
            self.first,
            self.last,
        )];
        if let Some((asset, pin, start, end)) = &self.decision {
            let records = crate::records::Records::for_edit(w)?;
            let q = crate::records::read(w, &self.path)?;
            let body = crate::runtime::Session::verify_published_source(w, &records, &q)?;
            ensure!(
                hash(body.as_bytes()) == *pin && q.metadata["answer_path"] == *asset,
                "Stale published decision"
            );
            let impact = crate::clarification::declared_impact(&records, &q)?;
            ensure!(
                impact.contains_key(path)
                    || impact.contains_key("*")
                    || parents(&records, m, path)?
                        .iter()
                        .any(|p| impact.contains_key(p)),
                "Decision outside the target scope"
            );
            items.push((asset.clone(), pin.clone(), *start, *end));
        } else {
            let (receipt, page) = resolve(
                w,
                &self.path,
                &self.sha256,
                &mut BTreeSet::from([path.to_string()]),
            )?;
            ensure!(
                Some(receipt.sha256) == self.proof
                    && parents(&crate::records::Records::for_edit(w)?, m, path)?
                        .contains(&self.path)
                    && page
                        .claims
                        .iter()
                        .any(|c| c.line == Some(self.first as usize)
                            && matches!(c.classification, Classification::Supported)),
                "Claim not on this typed parent edge. Read its current evidence."
            );
            let c = page
                .claims
                .iter()
                .find(|c| c.line == Some(self.first as usize))
                .context("Missing claim")?;
            // Only the selected assertion's reviewed spans may accompany it. Published
            // conclusions additionally need their exact Question and current scope.
            for edge in c.support.iter().chain(roots(&c.support)) {
                let (Some(lo), Some(hi)) = (edge["start_line"].as_u64(), edge["end_line"].as_u64())
                else {
                    continue;
                };
                let source = crate::tools::string(edge, "path")?;
                ensure!(source != path && !reserved(source), "Cyclic claim basis");
                if edge["kind"] == "decision" {
                    let q = crate::tools::string(&edge["decision"], "path")?;
                    let question = w.read(q)?;
                    ensure!(
                        edge["decision"]["sha256"] == hash(question.as_bytes()),
                        "Decision changed"
                    );
                    items.push((
                        q.into(),
                        hash(question.as_bytes()),
                        1,
                        question.lines().count() as u64,
                    ));
                }
                items.push((
                    source.into(),
                    crate::tools::string(edge, "sha256")?.into(),
                    lo,
                    hi,
                ));
            }
        }
        items.sort();
        items.dedup();
        Ok(items)
    }
}

pub(crate) fn read_claims(
    w: &Workspace,
    session: &str,
    handles: &mut Handles,
    result: &mut Value,
) -> Result<()> {
    let d = &result["document"];
    let path = crate::tools::string(d, "path")?;
    let sha = crate::tools::string(d, "sha256")?;
    let first = result["range"]["start_line"]
        .as_u64()
        .context("Missing range")?;
    let end = result["range"]["end_line"]
        .as_u64()
        .context("Missing range")?;
    let mut report = report(w, path, sha, first as usize, end as usize);
    let proof = report["receipt"]["sha256"].as_str().map(str::to_owned);
    if let Some(rows) = report["claims"].as_array_mut() {
        for row in rows {
            if row["classification"] == "supported"
                && let Some(line) = row["line"].as_u64()
            {
                row["evidence_ref"] = json!(
                    Reference {
                        path: path.into(),
                        sha256: sha.into(),
                        proof: proof.clone(),
                        first: line,
                        last: line,
                        decision: None
                    }
                    .issue(handles, session)?
                );
            }
            row.as_object_mut()
                .context("Missing claim")?
                .retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "claim_id" | "revision" | "line" | "classification" | "evidence_ref"
                    )
                });
        }
    }
    if path.starts_with("07_Decisions/") || path.starts_with("01_Sources/Assets/CLARIFICATION-") {
        let refs = decisions(w, session, handles, path, first, end, None)?;
        if !refs.is_empty() {
            result["decisions"] = json!(refs);
        }
    }
    result["claim_store"] = report;
    Ok(())
}
pub(crate) fn decisions(
    w: &Workspace,
    session: &str,
    handles: &mut Handles,
    path: &str,
    first: u64,
    end: u64,
    publication: Option<&str>,
) -> Result<Vec<Value>> {
    let mut rows = vec![];
    let records = crate::records::Records::for_edit(w)?;
    for q in records.active.iter().filter(|q| {
        q.kind == "question"
            && q.metadata["workflow_status"] == "resolved"
            && (q.path == path || q.metadata["answer_path"] == path)
    }) {
        let Some(asset) = q.metadata["answer_path"]
            .as_str()
            .filter(|a| a.starts_with("01_Sources/Assets/CLARIFICATION-"))
        else {
            continue;
        };
        let Some(id) = q.id.as_deref() else { continue };
        let Ok(body) = crate::runtime::Session::verify_published_source(w, &records, q) else {
            continue;
        };
        let span = crate::clarification::conclusion_lines(&body, id)?;
        let (a, b) = (span.start as u64, span.end as u64 - 1);
        let last = w.read(&q.path)?.lines().count() as u64;
        if publication.is_none()
            && (if q.path == path {
                first != 1 || end < last
            } else {
                a < first || b > end
            })
        {
            continue;
        }
        let r = Reference {
            path: q.path.clone(),
            sha256: q.hash.clone(),
            first: 1,
            last,
            proof: None,
            decision: Some((asset.into(), hash(body.as_bytes()), a, b)),
        }
        .issue(handles, session)?;
        rows.push(json!({"decision_ref":r,"question":q.path,"asset":asset,"start_line":a,"end_line":b,"affected_paths":q.metadata["affected_paths"],"affected_ids":q.metadata["affected_ids"]}));
    }
    Ok(rows)
}
pub(crate) fn published_base(r: &Value) -> Result<String> {
    let r: Receipt = serde_json::from_value(r.clone())?;
    digest((&r, Some(&r.sha256)))
}
