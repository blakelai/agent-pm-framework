//! Current targets and historical completion blockers. Only a live, verified
//! publication may supply targets to selection and adoption.
use super::*;

// Capture requires a complete snapshot. Only Questions predating that
// snapshot (or scoping a planned write) need lookup by current record ID.
pub(super) fn current(records: &records::Records, question: &Document) -> BTreeSet<String> {
    if let Some(context) = question.metadata.get("draft_context") {
        return context
            .as_object()
            .into_iter()
            .flat_map(|a| a.keys().cloned())
            .collect();
    }
    let strings = |field: &str| {
        question.metadata[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    };
    let paths = strings("affected_paths").filter_map(|p| records.scope_path(p).ok());
    let ids =
        strings("affected_ids").filter_map(|id| records.by_id(id).ok().map(|d| d.path.clone()));
    paths.chain(ids).collect()
}

// A stale receipt grants no authority. None means no attributable path
// evidence survived. A verified empty scope has no direct draft obligations.
pub(super) fn historical(
    session: &Session,
    records: &records::Records,
    path: &str,
    live: Option<&Document>,
) -> Option<BTreeSet<String>> {
    let phase = &session.phase;
    let sha = phase.closed.get(path)?;
    let verified = |d: &Document| {
        d.hash == *sha
            && d.kind == "question"
            && d.metadata["session_id"] == session.id
            && d.metadata["workflow_status"] == "resolved"
    };
    // Review packets retain the full Question even when a later revision
    // dropped its citation. Recompute the digest from the actual bytes.
    let archived = || {
        session
            .draft_reviews
            .iter()
            .rev()
            .flat_map(|review| &review.packet.sources)
            .filter(|source| source.path == path && source.sha256 == *sha)
            .filter_map(|source| records::parse_document(path, &source.content).ok())
            .find(verified)
    };

    // A legacy ID can resolve to a different path today. Only explicit
    // paths and captured anchors in the original bytes establish history.
    let original = |d: &Document| {
        if d.metadata.get("draft_context").is_some() {
            return Some(current(records, d));
        }
        let paths: BTreeSet<String> =
            serde_json::from_value(d.metadata["affected_paths"].clone()).ok()?;
        (!paths.is_empty() || d.metadata["blocking_scope"] == "project").then_some(paths)
    };
    live.filter(|d| verified(d))
        .and_then(original)
        .or_else(|| archived().as_ref().and_then(original))
        .or_else(|| from_publications(phase, &records.workspace, path))
        .or_else(|| phase.published_scope.get(sha).cloned())
}

fn from_publications(phase: &Phase, w: &Workspace, path: &str) -> Option<BTreeSet<String>> {
    let latest = phase.last.iter().map(|(_, file, digest)| (file, digest));
    let prior = phase
        .prior_publications
        .iter()
        .map(|(file, (digest, _))| (file, digest));
    let mut matches = latest.chain(prior).filter_map(|(file, digest)| {
        let token = file
            .strip_prefix("01_Sources/Assets/CLARIFICATION-")?
            .strip_suffix(".md")?;
        if token.len() != 64 || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let text = w.read(file).ok()?;
        if hash(text.as_bytes()) != *digest {
            return None;
        }
        section(&text, path)
    });
    let paths = matches.next()?;
    matches.all(|other| other == paths).then_some(paths)
}

// Parse the exact legacy published_section format. A decision may itself
// contain Markdown, so neither a title nor a path mention identifies scope.
fn section(text: &str, path: &str) -> Option<BTreeSet<String>> {
    let id = path.strip_prefix("07_Decisions/")?.strip_suffix(".md")?;
    records::identifier(id).ok()?;
    clarification::conclusion_section(text, id).ok()?;
    let header = format!("\n### {id}\n\n[[{path}]] — ");
    if text.matches(&header).count() != 1 {
        return None;
    }
    let (_, tail) = text.split_once(&header)?;
    let (metadata, _) = tail.split_once(&format!("<!-- decision:{id} -->\n"))?;
    if metadata.contains("\n### ") || metadata.contains("<!-- decision:") {
        return None;
    }
    if metadata.matches("\n\nScope: ").count() != 1 {
        return None;
    }
    let (_, scope) = metadata.split_once("\n\nScope: ")?;
    let (line, context) = scope.split_once("\n\n")?;
    let (kind, lists) = line.split_once(" / ")?;
    let kind: &str = serde_json::from_str(kind).ok()?;
    // Read JSON arrays, including paths that contain the separator.
    let mut values = serde_json::Deserializer::from_str(lists).into_iter::<Vec<String>>();
    let ids = values.next()?.ok()?;
    let paths: Vec<String> =
        serde_json::from_str(lists[values.byte_offset()..].strip_prefix(" / ")?).ok()?;
    if kind == "project" && paths.is_empty() && ids.is_empty() {
        return Some(BTreeSet::new());
    }
    if kind != "records" || paths.is_empty() && ids.is_empty() {
        return None;
    }
    let mut paths: BTreeSet<_> = paths.into_iter().collect();
    // ID-only legacy entries do not attest to a historical file location.
    for line in context
        .lines()
        .map_while(|l| l.strip_prefix("Draft context (scope only) "))
    {
        let (target, identity) = line.rsplit_once(" · ")?;
        let (id, version) = identity.split_once(" v")?;
        let (version, digest) = version.strip_suffix(')')?.split_once(" (")?;
        if version.parse::<u64>().ok()? == 0
            || digest.len() != 64
            || !digest.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        if ids.iter().any(|i| i == id) {
            paths.insert(target.into());
        }
    }
    (!paths.is_empty()).then_some(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decision(id: &str, scope: &str) -> String {
        format!(
            "\n### {id}\n\n[[07_Decisions/{id}.md]] — Title\n\nScope: {scope}\n\n\n<!-- decision:{id} -->\nConfirmed\n<!-- end:{id} -->\n"
        )
    }

    #[test]
    fn summary_distinguishes_unavailable_ambiguous_and_empty_scope() {
        let q = "07_Decisions/Q-A.md";
        let a = decision("Q-A", r#""records" / [] / ["04_Requirements/BRD-A.md"]"#);
        let b = decision("Q-B", r#""project" / [] / []"#);
        let text = format!("{a}{b}");
        assert_eq!(
            section(&text, q),
            Some(BTreeSet::from(["04_Requirements/BRD-A.md".into()]))
        );
        assert_eq!(section(&text, "07_Decisions/Q-B.md"), Some(BTreeSet::new()));
        for invalid in [
            b,
            format!("{a}{a}"),
            a.replace(q, "07_Decisions/Q-B.md"),
            a.replace("Scope: ", "Scope: malformed "),
            decision("Q-A", r#""records" / ["BRD-A"] / []"#),
        ] {
            assert_eq!(section(&invalid, q), None);
        }
        let context = format!(
            "Draft context (scope only) 04_Requirements/BRD-A.md · BRD-A v1 ({})",
            "a".repeat(64)
        );
        let pinned = decision("Q-A", r#""records" / ["BRD-A"] / []"#)
            .replace("\n\n\n<!--", &format!("\n\n{context}\n<!--"));
        assert_eq!(section(&pinned, q), section(&a, q));
    }

    #[test]
    fn only_digest_matching_receipts_supply_summary_scope() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::at(dir.path().to_owned());
        let file = format!("01_Sources/Assets/CLARIFICATION-{}.md", "1".repeat(64));
        let target = w.path(&file).unwrap();
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let q = "07_Decisions/Q-A.md";
        let text = decision("Q-A", r#""records" / [] / ["04_Requirements/BRD-A.md"]"#);
        let mut phase = Phase::default();
        phase.record_publication(&"1".repeat(64), file.clone(), hash(text.as_bytes()), 1);
        assert_eq!(from_publications(&phase, &w, q), None);
        std::fs::write(&target, format!("{text}\n")).unwrap();
        assert_eq!(from_publications(&phase, &w, q), None);
        std::fs::write(&target, &text).unwrap();
        assert_eq!(from_publications(&phase, &w, q), section(&text, q));
        phase.record_publication("next", "other".into(), "missing".into(), 2);
        assert_eq!(from_publications(&phase, &w, q), section(&text, q));
    }
}
