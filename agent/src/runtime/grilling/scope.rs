//! Current targets and historical completion blockers. Only a live, verified
//! publication may supply targets to selection and adoption.
use super::*;

// None denotes unknown scope. A known scope remains partial until each
// declared ID has a binding. Explicit paths alone never discharge an ID.
#[derive(Debug, Default, PartialEq, Eq)]
struct Targets {
    paths: BTreeSet<String>,
    unbound: BTreeSet<String>,
}

impl Targets {
    fn declared(ids: Vec<String>, paths: Vec<String>) -> Self {
        Self {
            paths: paths.into_iter().collect(),
            unbound: ids.into_iter().collect(),
        }
    }

    fn question(d: &Document) -> Self {
        let values =
            |key: &str| serde_json::from_value(d.metadata[key].clone()).unwrap_or_default();
        let mut targets = Self::declared(values("affected_ids"), values("affected_paths"));
        if let Some(anchors) = d.metadata["draft_context"].as_object() {
            for (path, anchor) in anchors {
                if let Some(id) = anchor["id"].as_str() {
                    targets.bind(id, path);
                }
            }
        }
        targets
    }

    fn bind(&mut self, id: &str, path: &str) {
        if self.unbound.remove(id) {
            self.paths.insert(path.to_owned());
        }
    }

    fn resolve(&self, records: &records::Records) -> BTreeMap<String, String> {
        self.unbound
            .iter()
            .filter_map(|id| records.by_id(id).ok().map(|d| (id.clone(), d.path.clone())))
            .collect()
    }

    fn bind_all(&mut self, bindings: &BTreeMap<String, String>) {
        for (id, path) in bindings {
            self.bind(id, path);
        }
    }

    // Old path-only journals can fill gaps, but must not override a complete
    // signed-off declaration. They cannot tell which ID owned each path.
    fn supplement(
        &mut self,
        bindings: Option<&BTreeMap<String, String>>,
        saved: Option<&BTreeSet<String>>,
    ) {
        if let Some(bindings) = bindings {
            self.bind_all(bindings);
        }
        if !self.unbound.is_empty()
            && let Some(paths) = saved
        {
            self.paths.extend(paths.iter().cloned());
        }
    }
}

impl Phase {
    // Capture once at publication, including recovery. A later session
    // refresh must never turn today's ID lookup into a historical binding.
    pub(super) fn capture_scope(
        &mut self,
        records: &records::Records,
        question: &Document,
    ) -> Result<()> {
        let mut targets = Targets::question(question);
        let bindings = targets.resolve(records);
        targets.bind_all(&bindings);
        ensure!(
            targets.unbound.is_empty(),
            "Cannot bind every affected record at publication"
        );
        if !bindings.is_empty() {
            self.published_bindings
                .insert(question.hash.clone(), bindings);
        }
        self.published_scope
            .insert(question.hash.clone(), targets.paths);
        Ok(())
    }

    pub(super) fn current_scope(
        &self,
        records: &records::Records,
        d: &Document,
    ) -> Result<BTreeSet<String>> {
        let mut targets = Targets::question(d);
        ensure!(
            targets.unbound.is_empty() || d.metadata.get("draft_context").is_none(),
            "Incomplete draft snapshot"
        );
        let bindings = targets.resolve(records);
        ensure!(
            self.published_bindings
                .get(&d.hash)
                .is_none_or(|saved| *saved == bindings),
            "Published identity changed"
        );
        targets.bind_all(&bindings);
        ensure!(
            targets.unbound.is_empty()
                && self
                    .published_scope
                    .get(&d.hash)
                    .is_none_or(|saved| *saved == targets.paths),
            "Published scope changed"
        );
        // Preserve anchored identities here. The adoption check compares
        // each path with the live owner and can name a moved original.
        Ok(targets.paths)
    }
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

    // The verified Question and its original summary describe the same
    // declaration. Both retain every path AND every unbound ID.
    let saved = phase.published_scope.get(sha);
    let bindings = phase.published_bindings.get(sha);
    let Some(mut targets) = live
        .filter(|d| verified(d))
        .map(Targets::question)
        .or_else(|| archived().as_ref().map(Targets::question))
        .or_else(|| from_publications(phase, &records.workspace, path))
    else {
        if saved.is_none() && bindings.is_none() {
            return None;
        }
        let mut paths = saved.cloned().unwrap_or_default();
        paths.extend(bindings.into_iter().flat_map(|b| b.values().cloned()));
        return Some(paths);
    };
    targets.supplement(bindings, saved);
    // With legacy ID-only evidence we can still recognize work on the
    // same unique ID. This intersection is never saved as an original path.
    targets.paths.extend(targets.resolve(records).into_values());
    Some(targets.paths)
}

fn from_publications(phase: &Phase, w: &Workspace, path: &str) -> Option<Targets> {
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
fn section(text: &str, path: &str) -> Option<Targets> {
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
        return Some(Targets::default());
    }
    if kind != "records" || paths.is_empty() && ids.is_empty() {
        return None;
    }
    let mut targets = Targets::declared(ids, paths);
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
        targets.bind(id, target);
    }
    Some(targets)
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
    fn every_combination_of_ids_and_paths_survives_publication_and_recovery() {
        // Enumerate every overlap for three targets, including the same
        // target named both ways, distinct siblings and partial mappings.
        let names = ["BRD-A", "BRD-B", "PRD-C"];
        let path = |id: &str| format!("04_Requirements/{id}.md");
        let subset = |mask: usize| {
            names
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, id)| id.to_string())
                .collect::<Vec<_>>()
        };
        let paths = |mask| {
            subset(mask)
                .iter()
                .map(|id| path(id))
                .collect::<BTreeSet<_>>()
        };
        let bindings = |mask| {
            subset(mask)
                .into_iter()
                .map(|id| {
                    let file = path(&id);
                    (id, file)
                })
                .collect::<BTreeMap<_, _>>()
        };
        for ids in 0..8 {
            for explicit in 0..8 {
                let all = ids | explicit;
                let kind = if all == 0 { "project" } else { "records" };
                let meta = json!({"type":"question","affected_paths":paths(explicit),"affected_ids":subset(ids),"blocking_scope":kind});
                let mut q = records::parse_document(
                    "07_Decisions/Q-A.md",
                    &note(meta, "Question").unwrap(),
                )
                .unwrap();
                let line = format!(
                    r#""{kind}" / {} / {}"#,
                    q.metadata["affected_ids"], q.metadata["affected_paths"]
                );
                let summary = decision("Q-A", &line);
                let partial = section(&summary, &q.path).unwrap();
                assert_eq!(partial, Targets::question(&q));
                assert_eq!(partial.paths, paths(explicit));
                assert_eq!(partial.unbound.is_empty(), ids == 0);
                for known in 0..8 {
                    let mut recovered = Targets::question(&q);
                    recovered.supplement(Some(&bindings(known)), None);
                    assert_eq!(recovered.paths, paths(explicit | (ids & known)));
                    assert_eq!(
                        recovered.unbound,
                        subset(ids & !known).into_iter().collect()
                    );
                    recovered.supplement(
                        Some(&bindings(ids)),
                        Some(&BTreeSet::from([path("UNRELATED")])),
                    );
                    assert_eq!(recovered.paths, paths(all));
                    assert!(recovered.unbound.is_empty());
                }
                let mut legacy = Targets::question(&q);
                legacy.supplement(None, Some(&paths(all)));
                assert_eq!(legacy.paths, paths(all));
                assert_eq!(legacy.unbound, partial.unbound);
                let mut contexts = String::new();
                for (id, file) in bindings(all) {
                    q.metadata["draft_context"][&file] = json!({"id":id});
                    contexts += &format!(
                        "Draft context (scope only) {file} · {id} v1 ({})\n",
                        "a".repeat(64)
                    );
                }
                let pinned = summary.replace("\n\n\n<!--", &format!("\n\n{contexts}\n<!--"));
                let anchored = section(&pinned, &q.path).unwrap();
                assert_eq!(anchored, Targets::question(&q));
                assert_eq!(anchored.paths, paths(all));
                assert!(anchored.unbound.is_empty());
            }
        }
    }

    #[test]
    fn summary_distinguishes_unavailable_ambiguous_and_empty_scope() {
        let q = "07_Decisions/Q-A.md";
        let a = decision("Q-A", r#""records" / [] / ["04_Requirements/BRD-A.md"]"#);
        let b = decision("Q-B", r#""project" / [] / []"#);
        let text = format!("{a}{b}");
        assert_eq!(
            section(&text, q),
            Some(Targets::declared(
                vec![],
                vec!["04_Requirements/BRD-A.md".into()]
            ))
        );
        assert_eq!(
            section(&text, "07_Decisions/Q-B.md"),
            Some(Targets::default())
        );
        for invalid in [
            b,
            format!("{a}{a}"),
            a.replace(q, "07_Decisions/Q-B.md"),
            a.replace("Scope: ", "Scope: malformed "),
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
