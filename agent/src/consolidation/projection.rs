use super::*;
use candidates::{Relations, eligible};

/// Derived solely from published receipts and the current catalog. Invalid or
/// competing receipts never remove the originals from current search results.
#[derive(Debug, Default)]
pub(crate) struct Projection {
    pub states: BTreeMap<String, &'static str>,
    pub representative: BTreeMap<String, String>,
}

impl Projection {
    pub fn build(s: &Snapshot) -> Self {
        let mut result = Self::default();
        let mut replaced = BTreeSet::new();
        let mut owners: BTreeMap<&str, Vec<&Document>> = BTreeMap::new();
        let mut relations = None;
        for d in s.iter().filter(|d| d.path.starts_with(ROOT)) {
            result.states.insert(d.path.clone(), "stale");
            let m = &d.metadata;
            if d.kind != "topic_summary"
                || m["consolidation_schema"] != 1
                || d.path != format!("{ROOT}{}.md", d.hash)
                || !retrieval::has_summary_review(m)
            {
                continue;
            }
            if let Some(prior) = m["replaces"].as_array() {
                replaced.extend(prior.iter().filter_map(Value::as_str));
            }
            let Some(pins) = m["sources"].as_array() else {
                continue;
            };
            let Some(canonical) = m["canonical"].as_str() else {
                continue;
            };
            let paths = pinned_paths(d);
            if paths.len() < 2
                || paths.len() != pins.len()
                || !paths.contains(canonical)
                || !pins.iter().all(|p| {
                    p["resource"]
                        .as_str()
                        .and_then(|path| s.get(path))
                        .is_some_and(|src| eligible(src) && p["sha256"] == src.hash)
                })
            {
                continue;
            }
            match m["consolidation_kind"].as_str() {
                Some("identical") if pins.iter().all(|p| p["sha256"] == pins[0]["sha256"]) => (),
                Some("supersession")
                    if paths.iter().filter(|p| **p != canonical).all(|old| {
                        relations
                            .get_or_insert_with(|| Relations::load(s))
                            .current_successor(s, old, canonical)
                    }) => {}
                Some("overlap") => (),
                _ => continue,
            }
            result.states.insert(d.path.clone(), "current");
            if m["consolidation_kind"] != "overlap" {
                for path in paths {
                    owners.entry(path).or_default().push(d);
                }
            }
        }
        for path in replaced {
            if let Some(state) = result.states.get_mut(path) {
                *state = "replaced";
            }
        }
        let mut ambiguous = BTreeSet::new();
        for docs in owners.values() {
            let active: Vec<_> = docs
                .iter()
                .filter(|d| result.states[&d.path] == "current")
                .collect();
            if active.len() > 1 {
                ambiguous.extend(active.iter().map(|d| d.path.clone()));
            }
        }
        for path in ambiguous {
            result.states.insert(path, "ambiguous");
        }
        for (path, docs) in owners {
            if let Some(d) = docs.iter().find(|d| result.states[&d.path] == "current") {
                result.representative.insert(path.into(), d.path.clone());
            }
        }
        result
    }
}
