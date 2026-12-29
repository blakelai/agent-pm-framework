//! One canonical interpretation for historical validation and selection.
//! References are unique sets. An absent optional issue hash is equivalent
//! to null. Unknown identity fields require review under this schema.
use super::*;
use serde::Deserialize;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct FrozenCase {
    version: i64,
    sha256: String,
    criteria: BTreeMap<String, FrozenCriterion>,
    #[serde(deserialize_with = "tokens")]
    pub(super) requirements: BTreeSet<String>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct FrozenCriterion {
    version: i64,
    sha256: String,
    basis_sha256: String,
    issue_sha256: Option<String>,
    #[serde(deserialize_with = "tokens")]
    requirements: BTreeSet<String>,
}

fn tokens<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeSet<String>, D::Error> {
    unique_tokens(&Value::deserialize(d)?).map_err(serde::de::Error::custom)
}

pub(super) fn unique_tokens(value: &Value) -> Result<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for req in value.as_array().context("Missing requirement scope")? {
        let token = req.as_str().context("Invalid token")?;
        let (id, rest) = token.split_once('@').context("Missing REQ version")?;
        records::identifier(id)?;
        ensure!(
            rest.split_once(':').is_some_and(|(v, h)| v
                .parse::<u64>()
                .is_ok_and(|n| n > 0 && n.to_string() == v)
                && resolver::valid_digest(h)),
            "Invalid REQ fingerprint"
        );
        ensure!(set.insert(token.into()), "Duplicate requirement version");
    }
    Ok(set)
}

impl FrozenCase {
    // An immutable revision changes both the version and its bytes.
    // A single conflicting key cannot establish a different revision.
    // Owner pins, mapped tokens and derived hashes are integrity checks,
    // never independent evidence that this event belongs to another TC.
    pub(super) fn compare(&self, actual: &Self) -> Relevance {
        if self == actual {
            Relevance::Exact
        } else if self.version != actual.version && self.sha256 != actual.sha256 {
            Relevance::Disjoint
        } else {
            Relevance::Uncertain
        }
    }
    pub(super) fn parse(value: &Value) -> Result<Self> {
        let case: Self = serde_json::from_value(value.clone()).context("Invalid frozen case")?;
        ensure!(
            case.version > 0 && resolver::valid_digest(&case.sha256),
            "Invalid TC identity"
        );
        let mut mapped = BTreeSet::new();
        for (key, ac) in &case.criteria {
            ensure!(
                key.split_once('#')
                    .is_some_and(|(id, label)| records::identifier(id).is_ok()
                        && label.strip_prefix("AC-").is_some_and(
                            |n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                        ))
                    && ac.version > 0
                    && resolver::valid_digest(&ac.sha256)
                    && resolver::valid_digest(&ac.basis_sha256),
                "Invalid captured AC {key}"
            );
            ensure!(
                match &ac.issue_sha256 {
                    Some(h) => resolver::valid_digest(h) && ac.requirements.is_empty(),
                    None => ac.requirements.len() == 1,
                },
                "Invalid captured origin {key}"
            );
            mapped.extend(ac.requirements.iter().cloned());
        }
        ensure!(
            if case.criteria.is_empty() {
                !case.requirements.is_empty()
            } else {
                mapped == case.requirements
            },
            "Captured requirements disagree with AC mappings"
        );
        Ok(case)
    }
}
