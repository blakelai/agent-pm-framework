//! Immutable review projections. The Markdown selects the revision and the
//! completed native write authenticates its public projection.
pub(crate) mod lineage;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    basis_packet_sha256: Option<String>,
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
        crate::grounding::reusable_policy(
            p.standard_version,
            &p.policy_sha256,
            &parse_note(&current)?.0
        ),
        "Historical review policy"
    );
    let (meta, body) = parse_note(&current)?;
    crate::grounding::calculations::audit(w, &meta, &body)?;
    lineage::verify_recorded_edges(w, path, &current, &p)?;
    for (source, pin) in &p.pins {
        ensure!(
            !seen.contains(source)
                && !reserved(source)
                && hash(&std::fs::read(w.path(source)?)?) == *pin,
            "Stale or cyclic source: {source}"
        );
        if let Some(origin) = crate::source_navigation::passages(w, source, pin)? {
            for edge in p
                .claims
                .iter()
                .flat_map(|c| roots(&c.support))
                .filter(|e| e["path"] == *source)
            {
                ensure!(
                    crate::source_navigation::covers(
                        &origin.lines,
                        edge["start_line"]
                            .as_u64()
                            .context("Missing extraction start")? as usize,
                        edge["end_line"]
                            .as_u64()
                            .context("Missing extraction end")? as usize
                    ),
                    "Unsupported extraction range at {source}"
                );
            }
            ensure!(
                p.pins.get(&origin.asset) == Some(&origin.digest),
                "Missing extraction provenance"
            );
        }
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
/// Read only the current receipt and its program-owned rows. Do not
/// include pending author inputs, scoped private decisions or step text.
pub(crate) fn scenario_summary(w: &Workspace, d: &crate::workspace::Document) -> Value {
    let Ok((_, p)) = resolve(w, &d.path, &d.hash, &mut BTreeSet::new()) else {
        return json!({"path":d.path,"state":"review_required"});
    };
    let results=p.claims.iter().flat_map(|c|&c.support).filter(|e|e["kind"]=="generated").map(|e|{
        let proof=&e["proof"];
        json!({"name":proof["definition"]["name"],"rendered":proof["rendered"],"unit":proof["unit"],"scope_unit":e["scope_unit"]})
    }).collect::<Vec<_>>();
    json!({"path":d.path,"version":p.version,"sha256":p.markdown_sha256,"state":"scenario_only","results":results})
}

pub(crate) fn handoff(w: &Workspace, path: &str, sha: &str) -> Value {
    match resolve(w, path, sha, &mut BTreeSet::new()) {
        Ok((_, p)) => {
            json!({"state":"current","unknown_count":p.claims.iter().filter(|c|c.classification==Classification::Unknown).count()})
        }
        Err(_) => json!({"state":"review_required"}),
    }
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

pub(crate) fn verified_review(w: &Workspace, p: &Packet, r: &Review) -> Result<bool> {
    let Ok((_, page)) = resolve(w, &p.path, &p.candidate_sha256, &mut BTreeSet::new()) else {
        return Ok(false);
    };
    Ok(page.packet_sha256 == p.fingerprint()? && page.review_sha256 == digest(r)?)
}
// A later user instruction cannot change the evidence of an identical saved
// claim. Only a no-op lookup excludes this private context. Review, approval,
// retention and commit always bind the full packet, including the instruction.
fn basis_packet(p: &Packet) -> Result<String> {
    let mut basis = p.clone();
    basis.task_request = None;
    basis.fingerprint()
}
pub(crate) fn verified(w: &Workspace, p: &Packet) -> Result<Option<Receipt>> {
    let Ok((r, page)) = resolve(w, &p.path, &p.candidate_sha256, &mut BTreeSet::new()) else {
        return Ok(None);
    };
    // Native submissions without a task already recorded the basis as their
    // full packet digest. Compare like with like in either direction.
    let recorded = page.basis_packet_sha256.unwrap_or(page.packet_sha256);
    Ok((recorded == basis_packet(p)?).then_some(r))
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
fn support(packet: &Packet, unit: usize, e: &Support) -> Value {
    let mut claims = Vec::new();
    let mut origins = Vec::new();
    if eligible(packet, unit, e) {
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
    } else if e.path.starts_with("01_Sources/Extracted/") {
        "extraction"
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
pub(crate) fn validate_identity(p: &Packet) -> Result<()> {
    let (m, _) = parse_note(&p.candidate)?;
    ensure!(
        m["id"].as_str().is_some_and(|id| !id.trim().is_empty()),
        "Missing claim document ID"
    );
    crate::records::positive_version(&m)
        .with_context(|| format!("{}: {} has no managed draft version", p.path, m["type"]))?;
    ensure!(
        hash(p.candidate.as_bytes()) == p.candidate_sha256,
        "Candidate changed before review"
    );
    Ok(())
}

pub(crate) fn prepare(w: &Workspace, p: &Packet, review: &Review) -> Result<Publication> {
    let (m, body) = parse_note(&p.candidate)?;
    let id = m["id"].as_str().context("Claim document ID")?;
    let allocation = p.allocation(&m);
    let prior = prior(w, &p.path)?;
    let old = prior
        .as_ref()
        .and_then(|r| load(w, r, &p.path).ok())
        .filter(|o| o.document_id == id);
    let offset = p.candidate.lines().count() - body.lines().count();
    let lines = crate::grounding::unit_lines(&body)
        .map(|(n, _)| offset + n)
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
        let mut support = a
            .evidence
            .iter()
            .map(|e| support(p, u.id, e))
            .collect::<Vec<_>>();
        if let Some(proof) = crate::grounding::calculations::generated(&m, u.id) {
            support.push(json!({"kind":"generated","proof":proof,"scope_unit":u.id-1}));
        }
        if let Some(derivation) = p.calculation(allocation.as_ref(), a)? {
            // Retain exactly the independently reviewed applications, never
            // grant all settings authority because one premise was confirmed.
            let scope = support
                .iter()
                .filter_map(|edge| {
                    let id = edge["decision"]["id"].as_str()?;
                    let applied = match derivation.get("input_grants") {
                        Some(grants) => grants.get(id).is_some(),
                        None => a.applies_decisions.iter().any(|s| s == id),
                    };
                    applied.then_some(&edge["decision"])
                })
                .collect::<Vec<_>>();
            support
                .push(json!({"kind":"calculation","derivation":derivation,"applied_scope":scope}));
        }
        for edge in &mut support {
            if edge["kind"] == "extraction"
                && let Some((path, sha)) = crate::source_navigation::extraction_origin(
                    w,
                    edge["path"].as_str().context("Missing extraction path")?,
                    edge["sha256"]
                        .as_str()
                        .context("Missing extraction digest")?,
                )?
            {
                edge["original"] = json!({"path":path,"sha256":sha});
            }
        }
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
        basis_packet_sha256: p
            .task_request
            .as_ref()
            .map(|_| basis_packet(p))
            .transpose()?,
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
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub excluded_units: BTreeSet<usize>,
    pub support: Vec<Value>,
}
impl Inherited {
    pub(crate) fn covers(&self, e: &Support) -> bool {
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

pub(crate) fn reviewed_original(w: &Workspace, d: &crate::workspace::Document) -> bool {
    resolve(w, &d.path, &d.hash, &mut BTreeSet::new()).is_ok_and(|(_, page)| {
        page.claims.iter().any(|c| {
            matches!(c.classification, Classification::Supported) && c.support.iter().any(original)
        })
    })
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
            || edge["kind"] == "extraction"
            || edge["kind"] == "upstream")
}

/// The same selector is used for raw lines and typed handles. Evidence
/// eligibility never depends on a particular chat session's save cache.
fn acceptance(
    w: &Workspace,
    r: &crate::records::Records,
    m: &Value,
    target: &str,
    owner: &str,
    page: &Page,
) -> Result<BTreeSet<usize>> {
    let mut lines = BTreeSet::new();
    for (id, ac) in crate::traceability::metadata_criteria(r, m)? {
        let p = r.by_id(&id)?;
        if p.path != owner {
            continue;
        }
        let (line, reqs) = lineage::criterion(r, p, &ac)?;
        if !reqs.is_empty()
            && page.claims.iter().any(|c| {
                c.line == Some(line)
                    && matches!(c.classification, Classification::Supported)
                    && c.support.iter().any(|e| {
                        original(e)
                            && (e["kind"] != "upstream"
                                || reqs
                                    .iter()
                                    .any(|d| e["path"] == d.path && e["sha256"] == d.hash))
                    })
            })
            && reqs.iter().all(|req| {
                resolve(
                    w,
                    &req.path,
                    &req.hash,
                    &mut BTreeSet::from([target.to_owned(), p.path.clone()]),
                )
                .is_ok()
            })
        {
            lines.insert(line);
        }
    }
    Ok(lines)
}

/// A native estimate is an operand, not an additional product parent.
/// Only its own applicability unit can inherit the reviewed row.
fn estimate_units(m: &Value, path: &str) -> BTreeMap<usize, BTreeSet<usize>> {
    let mut units = BTreeMap::<usize, BTreeSet<usize>>::new();
    if !path.starts_with("05_Backlog/")
        || !matches!(m["type"].as_str(), Some("plan" | "delivery_plan"))
    {
        return units;
    }
    for proof in m["calculation_proofs"]
        .as_object()
        .into_iter()
        .flat_map(|o| o.values())
    {
        let def = &proof["definition"];
        if def["source"] == path
            && (def["operation"]["op"] == "pert" || def["operation"].get("estimate").is_some())
            && let (Some(line), Some(output)) = (def["line"].as_u64(), proof["unit_id"].as_u64())
            && output > 1
        {
            units
                .entry(line as usize)
                .or_default()
                .insert((output - 1) as usize);
        }
    }
    units
}

pub(crate) fn reviewed_estimate(w: &Workspace, path: &str, sha: &str, line: usize) -> Result<()> {
    let (_, page) = resolve(w, path, sha, &mut BTreeSet::new())?;
    ensure!(
        page.claims.iter().any(|c| c.line == Some(line)
            && c.classification == Classification::Supported
            && c.support.iter().any(original)),
        "Use a current supported PBI estimate row with original provenance at {path}:{line}"
    );
    Ok(())
}

// An advisory consumer can cite reviewed work as evidence without
// scheduling it. Formal design and AC consumers retain typed parent rules.
fn discussion_source(m: &Value, target: &str, source: &str) -> bool {
    crate::draft_lifecycle::discussion(m, target) && source.starts_with("05_Backlog/")
}
pub(crate) fn bind(w: &Workspace, p: &mut Packet) -> Result<()> {
    let m = parse_note(&p.candidate)?.0;
    p.bind_planning_revision(w, &m);
    if !p
        .sources
        .iter()
        .any(|s| s.path.starts_with("04_Requirements/") || s.path.starts_with("05_Backlog/"))
    {
        return Ok(());
    }
    let mut r = crate::records::Records::for_edit(w)?;
    let lineage = parents(&r, &m, &p.path)?;
    let units = lineage::unit_requirements(&mut r, p, &m)?;
    for (index, s) in p.sources.iter().enumerate() {
        let estimates = estimate_units(&m, &s.path);
        if !lineage.contains(&s.path)
            && estimates.is_empty()
            && !discussion_source(&m, &p.path, &s.path)
        {
            continue;
        }
        let excluded_units = units
            .iter()
            .filter_map(|(u, paths)| (!paths.contains(&s.path)).then_some(*u))
            .collect::<BTreeSet<_>>();
        let ranges = p.eligible_ranges(index, &m);
        if ranges.is_empty() {
            continue;
        }
        let Ok((proof, page)) =
            resolve(w, &s.path, &s.sha256, &mut BTreeSet::from([p.path.clone()]))
        else {
            continue;
        };
        let ac = if m["type"] == "testcase" {
            Some(acceptance(w, &r, &m, &p.path, &s.path, &page)?)
        } else {
            None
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
            if ac
                .as_ref()
                .is_some_and(|lines| structural || !lines.contains(&line))
            {
                continue;
            }
            // A decision never leaves its verified scope through a secondary citation.
            if roots(&c.support).any(|e| e["kind"] == "decision" && !p.covers_decision(e)) {
                continue;
            }
            if ac.is_some() {
                p.reviewed_ac_lines
                    .entry(s.path.clone())
                    .or_default()
                    .insert(line);
            }
            let excluded_units = if !estimates.is_empty() {
                let Some(allowed) = estimates.get(&line) else {
                    continue;
                };
                p.units
                    .iter()
                    .map(|u| u.id)
                    .filter(|id| !allowed.contains(id))
                    .collect()
            } else {
                excluded_units.clone()
            };
            p.inherited.push(Inherited {
                excluded_units,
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

pub(crate) fn eligible(p: &Packet, unit: usize, e: &Support) -> bool {
    if !matches!(
        p.authoring_version,
        Some(
            4 | 5
                | 6
                | 7
                | 8
                | 9
                | 10
                | 11
                | 12
                | 13
                | 14
                | 15
                | 16
                | 17
                | crate::grounding::STANDARD_VERSION
        )
    ) {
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
            .find(|c| c.path == e.path && c.line == i + 1 && !c.excluded_units.contains(&unit))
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
            let records = crate::records::Records::for_edit(w)?;
            ensure!(
                Some(receipt.sha256) == self.proof
                    && (m["type"] != "testcase"
                        || acceptance(w, &records, m, path, &self.path, &page)?
                            .contains(&(self.first as usize)))
                    && (parents(&records, m, path)?.contains(&self.path)
                        || discussion_source(m, path, &self.path))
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
                    items.extend(decision_pair(w, path, m, edge)?);
                    continue;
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

/// A raw range can select the same supported parent assertion as a handle.
/// Carry only its verified published spans, never other lines from the
/// original, and only for a target explicitly in the decision's scope.
pub(crate) fn selected_decisions(
    w: &Workspace,
    handles: &Handles,
    target: &str,
    m: &Value,
    ranges: &BTreeMap<(String, u64, u64), Value>,
) -> Result<BTreeSet<(String, String, u64, u64)>> {
    let mut selected = BTreeSet::new();
    let inventory = std::cell::OnceCell::new();
    for ((path, lo, hi), range) in ranges {
        if !path.starts_with("04_Requirements/") && !path.starts_with("05_Backlog/") {
            continue;
        }
        let Some(records) = inventory.get_or_init(|| crate::records::Records::for_edit(w).ok())
        else {
            continue;
        };
        if !parents(records, m, target)?.contains(path) && !discussion_source(m, target, path) {
            continue;
        }
        let sha = crate::tools::string(range, "sha256")?;
        let Ok((receipt, page)) = resolve(w, path, sha, &mut BTreeSet::from([target.into()]))
        else {
            continue;
        };
        let lines = if m["type"] == "testcase" {
            Some(acceptance(w, records, m, target, path, &page)?)
        } else {
            None
        };
        for claim in page.claims {
            let Some(n) = claim.line else { continue };
            if !matches!(claim.classification, Classification::Supported)
                || !(*lo..=*hi).contains(&(n as u64))
                || lines.as_ref().is_some_and(|set| !set.contains(&n))
                || !handles.values().any(|h| {
                    h.path == *path
                        && h.first == n as u64
                        && h.sha256 == sha
                        && h.proof.as_ref() == Some(&receipt.sha256)
                })
            {
                continue;
            }
            for edge in roots(&claim.support).filter(|e| e["kind"] == "decision") {
                let q = crate::records::read(w, crate::tools::string(&edge["decision"], "path")?)?;
                if !crate::clarification::declared_impact(records, &q)?.contains_key(target) {
                    continue;
                }
                selected.extend(decision_pair(w, target, m, edge)?);
            }
        }
    }
    Ok(selected)
}

fn decision_pair(
    w: &Workspace,
    target: &str,
    m: &Value,
    edge: &Value,
) -> Result<Vec<(String, String, u64, u64)>> {
    let q = &edge["decision"];
    let path = crate::tools::string(q, "path")?;
    let pin = Reference {
        path: path.into(),
        sha256: crate::tools::string(q, "sha256")?.into(),
        first: 1,
        last: w.read(path)?.lines().count() as u64,
        proof: None,
        decision: Some((
            crate::tools::string(edge, "path")?.into(),
            crate::tools::string(edge, "sha256")?.into(),
            edge["start_line"].as_u64().context("Decision start")?,
            edge["end_line"].as_u64().context("Decision end")?,
        )),
    };
    pin.expand(w, target, m, true)
}

/// Diagnostic only. A receipt for the exact target can locate affected units
/// even when its dependencies have changed. Never issue handles from it.
pub(crate) fn locate_stale(w: &Workspace, result: &Value, stale: &mut [Value]) {
    let Some(path) = result["document"]["path"].as_str() else {
        return;
    };
    let Ok(Some(receipt)) = prior(w, path) else {
        return;
    };
    let Ok(page) = load(w, &receipt, path) else {
        return;
    };
    if page.markdown_sha256 != result["document"]["sha256"] {
        return;
    }
    for range in stale {
        let units = page
            .claims
            .iter()
            .filter(|c| c.support.iter().any(|e| e["path"] == range["path"]))
            .map(|c| c.unit)
            .take(64)
            .collect::<Vec<_>>();
        range["prior_source_units"] = json!(units);
    }
}

// Navigation only. Never mint a handle for bytes the caller has not read.
pub(crate) fn original_ranges(row: &Value) -> Vec<Value> {
    let Some(edges) = row["support"].as_array() else {
        return vec![];
    };
    let mut ranges = Vec::new();
    for e in roots(edges)
        .filter(|e| matches!(e["kind"].as_str(), Some("source" | "extraction")) && original(e))
    {
        let range = json!({"path":e["path"],"sha256":e["sha256"],"start_line":e["start_line"],"end_line":e["end_line"]});
        if !ranges.contains(&range) {
            ranges.push(range);
        }
        if ranges.len() == 6 {
            break;
        }
    }
    ranges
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
                let ranges = original_ranges(row);
                if !ranges.is_empty() {
                    row["original_ranges"] = json!(ranges);
                }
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
                        "claim_id"
                            | "revision"
                            | "line"
                            | "classification"
                            | "evidence_ref"
                            | "original_ranges"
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

/// A current, wholly selected set of reviewed assertions does not import
/// unrelated open choices from the rest of its document. This projection
/// never grants support to a candidate unit or bypasses a typed edge.
pub(crate) fn scoped_sources(w: &Workspace, target: &str, m: &Value) -> BTreeSet<String> {
    let mut by_path = BTreeMap::<&str, Vec<&Value>>::new();
    for row in m["evidence_ranges"].as_array().into_iter().flatten() {
        if let Some(path) = row["path"]
            .as_str()
            .filter(|p| p.ends_with(".md") && !primary(p))
        {
            by_path.entry(path).or_default().push(row);
        }
    }
    by_path
        .into_iter()
        .filter_map(|(path, rows)| {
            let sha = rows[0]["sha256"].as_str()?;
            let (_, page) = resolve(w, path, sha, &mut BTreeSet::from([target.to_owned()])).ok()?;
            let mut found = false;
            let all = rows.into_iter().all(|row| {
                let (Some(lo), Some(hi)) = (row["start_line"].as_u64(), row["end_line"].as_u64())
                else {
                    return false;
                };
                if row["sha256"] != sha || lo == 0 || hi < lo {
                    return false;
                }
                let mut selected = false;
                for c in &page.claims {
                    if c.line
                        .is_some_and(|line| (lo..=hi).contains(&(line as u64)))
                    {
                        selected = true;
                        match c.classification {
                            Classification::Structural => (),
                            Classification::Supported if c.support.iter().any(original) => {
                                found = true
                            }
                            _ => return false,
                        }
                    }
                }
                selected
            });
            (found && all).then(|| path.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod estimate_tests {
    use super::*;
    #[test]
    fn estimated_rows_belong_only_to_the_matching_scope_units() {
        let path = "05_Backlog/PBI-MIX.md";
        let proof = |unit, line, source| json!({"definition":{"source":source,"line":line,"operation":{"op":"pert"}},"unit_id":unit});
        let mut m = json!({"type":"delivery_plan","calculation_proofs":{
            "dev":proof(3,33,path),"qa":proof(5,34,path),"other":proof(7,33,"05_Backlog/PBI-OTHER.md")
        }});
        assert_eq!(
            estimate_units(&m, path),
            BTreeMap::from([(33, BTreeSet::from([2])), (34, BTreeSet::from([4]))])
        );
        m["type"] = json!("testcase");
        assert!(estimate_units(&m, path).is_empty());
    }
}
