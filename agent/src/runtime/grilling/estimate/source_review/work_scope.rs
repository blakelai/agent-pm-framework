//! One signed split estimate, projected onto upstream dependencies only.
//! Coverage brings cases into scope. Only recorded provenance can be renewed.
use super::*;
use std::collections::BTreeSet;

pub(super) enum Purpose<'a> {
    Review(&'a Document),
    Continue(&'a str),
    Recover(&'a str),
}
#[derive(PartialEq)]
pub(super) enum Outcome {
    Current,
    Reviewable,
    Blocked,
    JournalCheck,
}
pub(super) struct Work<'a> {
    pub key: &'a String,
    pub pending: &'a String,
    pub pins: BTreeMap<String, String>,
    pub outcome: Outcome,
}

impl Session {
    fn review_key(&self, records: &records::Records, d: &Document) -> Result<&String> {
        let path = d.path.as_str();
        let mut matches = self.phase.sizing.iter().filter(|(_, b)| {
            !b.full
                && b.scope.sibling.is_some()
                && b.scope.packages().any(|p| {
                    p == path && d.kind == "pbi"
                        || d.kind == "testcase"
                            && path.starts_with("08_Verification/Cases/")
                            && d.metadata["sources"]
                                .as_array()
                                .is_some_and(|a| a.iter().any(|r| r["resource"] == *p))
                            && crate::traceability::case_criteria(records, d).is_ok_and(|items| {
                                items.iter().any(|(item, _)| {
                                    records.by_id(item).is_ok_and(|v| v.path == *p)
                                })
                            })
                })
        });
        let (key, _) = matches
            .next()
            .context("No matching split estimate for this draft on source_review.frontier")?;
        ensure!(matches.next().is_none(), "Ambiguous split estimate");

        Ok(key)
    }

    pub(super) fn evaluate_work<'a>(
        &'a self,
        records: &records::Records,
        purpose: Purpose<'_>,
    ) -> Result<Work<'a>> {
        let key = match purpose {
            Purpose::Review(d) => self.review_key(records, d)?,
            Purpose::Continue(k) | Purpose::Recover(k) => k,
        };
        let (key, b) = self
            .phase
            .sizing
            .get_key_value(key)
            .context("Missing split estimate")?;
        let w = &records.workspace;
        let (open, pin) = b
            .scope
            .sibling
            .as_ref()
            .context("Missing pending sibling")?;
        let q = records::read(w, open)?;
        ensure!(
            q.hash == *pin
                && q.metadata["workflow_status"] == "open"
                && q.metadata["session_id"] == self.id
                && !clarification::withdrawn(&q),
            "Pending question changed"
        );
        let mut roots = b.scope.pins.keys().cloned().collect::<BTreeSet<_>>();
        roots.extend([key.to_owned(), open.clone(), b.publication.0.clone()]);
        roots.extend(
            self.phase
                .source_acceptances
                .iter()
                .filter(|a| a.question == *key)
                .map(|a| a.path.clone()),
        );
        let packages = b
            .scope
            .packages()
            .map(|p| {
                records
                    .active
                    .iter()
                    .find(|d| &d.path == p && d.kind == "pbi")
                    .and_then(|d| d.id.as_deref())
                    .context("Missing package identity")
            })
            .collect::<Result<BTreeSet<_>>>()?;
        for d in records.active.iter().filter(|d| d.kind == "testcase") {
            let mapped = d.metadata["covers_ac"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|s| s.split_once('#').map_or(s, |(id, _)| id))
                .any(|id| packages.contains(id));
            if mapped
                || d.metadata["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|row| b.scope.packages().any(|p| row["resource"] == *p))
            {
                roots.insert(d.path.clone());
            }
        }
        let mut paths = clarification::dependency_closure(records, roots)?;
        let mut legacy = Vec::new();
        for q in records.active.iter().filter(|d| d.kind == "question") {
            if q.metadata.get("clarification_schema").is_none() {
                // Unscoped legacy records have no proof of independence.
                legacy.push(q.path.clone());
                continue;
            }
            let affected = clarification::affected_for_work(records, q, &paths)
                .with_context(|| format!("Cannot verify Question scope: {}", q.path))?;
            if q.path != *open {
                ensure!(
                    !affected.keys().any(|p| p == "*" || paths.contains(p)),
                    "Another pending decision affects this handoff: {}",
                    q.path
                );
            }
        }
        paths.extend(legacy);

        let outcome = if matches!(purpose, Purpose::Recover(_)) {
            // Recovery accepts either side of the exact replacement. The
            // frontier can legitimately change as soon as the file lands.
            Outcome::JournalCheck
        } else {
            let inventory = crate::freshness::Inventory::scan(records);
            let roots = paths.iter().cloned().collect::<Vec<_>>();
            let review = inventory.project(records, None, Some(&roots));
            match purpose {
                Purpose::Review(d) if review.frontier.contains(&d.path.as_str()) => {
                    Outcome::Reviewable
                }
                Purpose::Continue(_) if review.is_current() => Outcome::Current,
                _ => Outcome::Blocked,
            }
        };
        let pins = paths
            .into_iter()
            .map(|p| {
                let digest = crate::sources::citation_digest(w, &p)?;
                Ok((p, digest))
            })
            .collect::<Result<_>>()?;
        Ok(Work {
            key,
            pending: open,
            pins,
            outcome,
        })
    }
}
