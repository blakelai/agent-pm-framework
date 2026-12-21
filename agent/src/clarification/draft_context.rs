//! Scope snapshots are separate from evidence. Body links always keep their
//! ordinary publication pins, including links to an explicitly scoped draft.
use super::*;
use serde::Deserialize;

#[derive(Serialize, Deserialize)]
struct Anchor {
    id: String,
    kind: String,
    version: i64,
    sha256: String,
}

impl Anchor {
    fn read(d: &Document) -> Result<Self> {
        ensure!(
            d.metadata["doc_status"] == "draft"
                && d.metadata["baseline_id"].is_null()
                && (d.kind == "brd"
                    || (d.kind == "delivery_plan" && d.metadata["advisory_only"] == true)),
            "Expected a BRD or advisory delivery plan draft"
        );
        Ok(Self {
            id: records::string(&d.metadata, "id")?,
            kind: d.kind.clone(),
            version: records::positive_version(&d.metadata)?,
            sha256: d.hash.clone(),
        })
    }
}

pub(super) fn capture(records: &Records, meta: &Value, paths: Vec<String>) -> Result<Value> {
    let roots = active_roots(records, meta)?;
    ensure!(
        !roots.is_empty()
            && roots.len() == paths.len()
            && paths.into_iter().collect::<BTreeSet<_>>() == roots,
        "Draft context must match the complete affected scope"
    );
    let mut anchors = BTreeMap::new();
    for path in roots {
        anchors.insert(
            path.clone(),
            Anchor::read(&records::read(&records.workspace, &path)?)?,
        );
    }
    Ok(serde_json::to_value(anchors)?)
}

fn anchors(q: &Document) -> Result<BTreeMap<String, Anchor>> {
    match q.metadata.get("draft_context") {
        Some(value) => Ok(serde_json::from_value(value.clone())?),
        None => Ok(BTreeMap::new()),
    }
}

// Preview, recovery and formal evidence use still require every original byte.
pub(crate) fn pin_originals(
    w: &Workspace,
    q: &Document,
    pins: &mut BTreeMap<String, String>,
) -> Result<()> {
    for (path, a) in anchors(q)? {
        ensure!(
            workspace::hash(w.read(&path)?.as_bytes()) == a.sha256,
            "Draft context changed: {path}"
        );
        pins.insert(path, a.sha256);
    }
    Ok(())
}

// Reconstruct the confirmed scope from the exact Question, never today's files.
pub(crate) fn section(q: &Document) -> Result<String> {
    let mut text = String::new();
    for (path, a) in anchors(q)? {
        text += &format!(
            "Draft context (scope only) {path} · {} v{} ({})\n",
            a.id, a.version, a.sha256
        );
    }
    Ok(text)
}

pub(crate) fn eligible(
    records: &Records,
    q: &Document,
    d: &Document,
    support: &BTreeMap<String, String>,
    packet: &crate::grounding::Packet,
) -> bool {
    let Some(value) = q.metadata.get("draft_context") else {
        return true;
    };
    let Ok(old) = serde_json::from_value::<Anchor>(value[&d.path].clone()) else {
        return false;
    };
    // Scope alone is never independent support. Any overlap still has to
    // satisfy the ordinary body-link pin and be present in the review.
    // Only reviewed text linked at publication can count. Archive pins
    // are integrity checks, and the applied decision cannot support itself.
    packet.sources.iter().any(|source| {
        support.get(&source.path) == Some(&source.sha256)
            && value.get(&source.path).is_none()
            && !source.requires_decision_span()
            // The record index recognizes Questions outside 07_Decisions
            // without interpreting imported source bytes as project records.
            && !records.active.iter().any(|d| d.path == source.path && d.kind == "question")
            && !source.content.trim().is_empty()
    }) && support.iter().all(|pin| packet.pins().any(|p| p == pin))
        && Anchor::read(d)
            .is_ok_and(|now| now.id == old.id && now.kind == old.kind && now.version > old.version)
}
