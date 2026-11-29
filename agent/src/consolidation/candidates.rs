//! Deterministic candidate buckets. No all-pairs document comparisons.
use super::*;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Identical,
    Supersession,
    Overlap,
    Retired,
}

#[derive(Debug)]
pub(super) struct Candidate<'a> {
    pub id: String,
    pub kind: Kind,
    pub docs: Vec<&'a Document>,
    pub reason: String,
    pub successor: Option<&'a str>,
    pub blocked: bool,
}
impl<'a> Candidate<'a> {
    fn new(kind: Kind, mut docs: Vec<&'a Document>, reason: impl Into<String>) -> Self {
        docs.sort_by_key(|d| &d.path);
        docs.dedup_by_key(|d| &d.path);
        let paths: Vec<_> = docs.iter().map(|d| &d.path).collect();
        let id = hash(&serde_json::to_vec(&(kind, paths)).expect("serializable paths"));
        Self {
            id,
            kind,
            docs,
            reason: reason.into(),
            successor: None,
            blocked: false,
        }
    }
}

pub(super) fn eligible(d: &Document) -> bool {
    let folder = d.path.split('/').next().unwrap_or("");
    (matches!(
        folder,
        "01_Sources"
            | "02_Domain"
            | "03_Systems"
            | "04_Requirements"
            | "05_Backlog"
            | "06_Delivery"
            | "07_Decisions"
            | "08_Verification"
            | "09_Operations"
    ) || d.path.starts_with("90_Agent/Reports/"))
        && !d.path.starts_with(ROOT)
        && d.kind != "topic_summary"
        && d.kind != "agent_run"
}
pub(super) fn retired(d: &Document) -> bool {
    d.metadata["doc_status"] == "retired" || d.metadata["status"] == "deprecated"
}
pub(super) fn contexts(d: &Document) -> BTreeSet<&str> {
    d.metadata["context"]
        .as_str()
        .into_iter()
        .chain(
            d.metadata["contexts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .filter(|s| !s.is_empty())
        .collect()
}
fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(super) type Aliases<'a> = BTreeMap<&'a str, BTreeSet<&'a str>>;
pub(super) fn aliases<'a>(docs: impl Iterator<Item = &'a Document>) -> Aliases<'a> {
    let mut result = Aliases::new();
    for d in docs {
        for key in [
            Some(d.path.as_str()),
            d.path.strip_suffix(".md"),
            d.id.as_deref(),
            Path::new(&d.path).file_stem().and_then(|p| p.to_str()),
            Path::new(&d.path).file_name().and_then(|p| p.to_str()),
        ]
        .into_iter()
        .flatten()
        {
            result.entry(key).or_default().insert(&d.path);
        }
    }
    result
}
pub(super) fn target(raw: &str) -> &str {
    raw.trim()
        .trim_start_matches("[[")
        .trim_end_matches("]]")
        .split(['|', '#'])
        .next()
        .unwrap_or("")
        .trim()
}

#[derive(Default)]
pub(super) struct Relations<'a> {
    pub successors: BTreeMap<&'a str, BTreeSet<&'a str>>,
    pub uncertain: BTreeSet<&'a str>,
    pub warnings: Vec<String>,
}
impl<'a> Relations<'a> {
    pub fn load(s: &'a Snapshot) -> Self {
        let names = std::cell::OnceCell::new();
        let mut rel = Self::default();
        for d in s.iter().filter(|d| eligible(d)) {
            for (key, forward) in [("supersedes", false), ("superseded_by", true)] {
                let Some(value) = d.metadata.get(key).filter(|v| !v.is_null()) else {
                    continue;
                };
                let refs = value
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(value));
                for raw in refs {
                    let paths = raw.as_str().and_then(|r| {
                        names
                            .get_or_init(|| aliases(s.iter().filter(|d| eligible(d))))
                            .get(target(r))
                    });
                    if let Some(paths) = paths
                        && paths.len() == 1
                    {
                        let other = *paths.first().unwrap();
                        let (old, new) = if forward {
                            (d.path.as_str(), other)
                        } else {
                            (other, d.path.as_str())
                        };
                        rel.successors.entry(old).or_default().insert(new);
                    } else {
                        rel.uncertain.insert(&d.path);
                        rel.uncertain.extend(paths.into_iter().flatten().copied());
                        rel.warnings
                            .push(format!("{}: unresolved or ambiguous {key}: {raw}", d.path));
                    }
                }
            }
        }
        rel
    }
    pub fn current_successor(&self, s: &Snapshot, old: &str, new: &str) -> bool {
        self.successors
            .get(old)
            .is_some_and(|v| v.len() == 1 && v.contains(new))
            && !self.successors.contains_key(new)
            && !self.uncertain.contains(old)
            && !self.uncertain.contains(new)
            && s.get(new).is_some_and(|d| !retired(d))
    }
}

pub(super) fn discover(s: &Snapshot) -> (Vec<Candidate<'_>>, Vec<String>) {
    let mut hashes: BTreeMap<&str, Vec<&Document>> = BTreeMap::new();
    let mut blocks: BTreeMap<(&str, &str, &str, String), Vec<&Document>> = BTreeMap::new();
    let mut result = BTreeMap::new();
    let rel = Relations::load(s);
    for d in s.iter().filter(|d| eligible(d)) {
        hashes.entry(&d.hash).or_default().push(d);
        if retired(d) && !rel.successors.contains_key(d.path.as_str()) {
            let mut item = Candidate::new(
                Kind::Retired,
                vec![d],
                "Recorded retired or deprecated status without a resolved successor",
            );
            item.blocked = true;
            result.insert(item.id.clone(), item);
        }
        // Ignore headings and short boilerplate. A shared title also catches
        // candidate revisions whose wording has changed throughout.
        let scopes = contexts(d);
        if scopes.is_empty() {
            continue;
        }
        let mut keys = BTreeSet::new();
        keys.insert(("title", normalized(&d.title)));
        for line in d.body.lines().map(str::trim).filter(|l| {
            !l.starts_with(['#', '|', '`'])
                && l.chars().filter(|c| c.is_alphanumeric()).take(12).count() == 12
        }) {
            let text = normalized(line);
            keys.insert(("prose line", hash(text.as_bytes())));
            if text.chars().any(|c| c.is_numeric()) {
                let mut pattern = String::new();
                let mut in_number = false;
                for ch in text.chars() {
                    if ch.is_numeric() {
                        if !in_number {
                            pattern.push('#');
                        }
                        in_number = true;
                    } else {
                        pattern.push(ch);
                        in_number = false;
                    }
                }
                keys.insert(("wording around numeric values", hash(pattern.as_bytes())));
            }
        }
        for ctx in scopes {
            for (feature, key) in &keys {
                blocks
                    .entry((ctx, &d.kind, *feature, key.clone()))
                    .or_default()
                    .push(d);
            }
        }
    }
    for docs in hashes.into_values().filter(|v| v.len() > 1) {
        let item = Candidate::new(
            Kind::Identical,
            docs,
            "Identical SHA-256 of the complete Markdown bytes",
        );
        result.insert(item.id.clone(), item);
    }
    for ((ctx, _, feature, _), docs) in blocks.into_iter().filter(|(_, v)| v.len() > 1) {
        if docs.iter().all(|d| d.hash == docs[0].hash) {
            continue;
        }
        let item = Candidate::new(
            Kind::Overlap,
            docs,
            format!("Shared normalized {feature} within context {ctx}; differences require review"),
        );
        result.entry(item.id.clone()).or_insert(item);
    }
    let mut by_successor: BTreeMap<&str, Vec<&Document>> = BTreeMap::new();
    for (old, successors) in &rel.successors {
        if let Some(&next) = successors
            .first()
            .filter(|next| rel.current_successor(s, old, next))
        {
            by_successor
                .entry(next)
                .or_default()
                .push(s.get(old).unwrap());
        } else {
            let mut docs = vec![s.get(old).unwrap()];
            docs.extend(successors.iter().filter_map(|p| s.get(p)));
            let mut item = Candidate::new(
                Kind::Supersession,
                docs,
                format!("Conflicting, chained or inactive successor for {old}"),
            );
            item.blocked = true;
            result.insert(item.id.clone(), item);
        }
    }
    for (next, mut docs) in by_successor {
        docs.push(s.get(next).unwrap());
        let mut item = Candidate::new(
            Kind::Supersession,
            docs,
            format!("Explicit replacement by {next}"),
        );
        item.successor = Some(next);
        result.insert(item.id.clone(), item);
    }
    let mut items: Vec<_> = result.into_values().collect();
    items.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));
    (items, rel.warnings)
}
