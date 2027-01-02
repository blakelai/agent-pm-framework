//! Retain a reviewed assertion only in its original frame. Revalidate every
//! selected support through the normal decoder and the current receipt.
use super::*;
impl Packet {
    pub(crate) fn retain_verified(&mut self, w: &Workspace, old: &Observation) -> Result<()> {
        let prior = &old.packet;
        if prior.authoring_version != Some(STANDARD_VERSION)
            || prior.task_request != self.task_request
            || prior.impact_only != self.impact_only
            || prior.path != self.path
            || prior.authoring_sha256 != self.authoring_sha256
            || prior.partial_line.is_some()
            || !prior.plan_holds.is_empty()
            || !prior.resolved_answers.is_empty()
        {
            return Ok(());
        }
        let Ok(review) = old.replay(prior) else {
            return Ok(());
        };
        if !matches!(review.decision, Decision::Supported)
            || !crate::claims::verified_review(w, prior, review)?
        {
            return Ok(());
        }
        if prior.candidate_sha256 == self.candidate_sha256 {
            self.retained.clone_from(&prior.retained);
            return Ok(());
        }
        let frame = |p: &Self| -> Result<Value> {
            let (mut m, _) = parse_note(&p.candidate)?;
            m.as_object_mut()
                .context("Missing metadata")?
                .remove("version");
            let mut fields = serde_json::to_value(p)?;
            for key in ["candidate", "candidate_sha256", "units", "retained"] {
                fields.as_object_mut().unwrap().remove(key);
            }
            Ok(json!([m, fields]))
        };
        if frame(self)? != frame(prior)? {
            return Ok(());
        }
        let m = parse_note(&self.candidate)?.0;
        if m.get("forecast_version").is_some() || m.get("capacity_source").is_some() {
            return Ok(());
        }
        for a in &review.assessments {
            if a.classification != Classification::Supported
                || !a.applies_decisions.is_empty()
                || calculations::generated(&m, a.unit_id + 1).is_some()
            {
                continue;
            }
            let i = a.unit_id - 1;
            if unchanged(&prior.units, &self.units, i) {
                self.retained.push(a.clone())
            }
        }
        // An independent reviewer always sees the entire candidate and at
        // least one editable unit. Context-only changes still need review.
        if self.units.iter().all(|u| {
            calculations::generated(&m, u.id).is_some()
                || self.retained.iter().any(|a| a.unit_id == u.id)
        }) {
            self.retained.clear()
        }
        Ok(())
    }
}

fn unchanged(old: &[Unit], new: &[Unit], i: usize) -> bool {
    let Some(unit) = old.get(i) else { return false };
    let plain = |s: &str| !s.trim_start().starts_with(['#', '|', '`', '~', '>']);
    if !plain(&unit.text)
        || new.get(i) != Some(unit)
        || old.get(i + 1) != new.get(i + 1)
        || (i > 0 && old.get(i - 1) != new.get(i - 1))
    {
        return false;
    }
    let headings = |units: &[Unit]| {
        units
            .iter()
            .take(i)
            .filter(|u| !plain(&u.text))
            .cloned()
            .collect::<Vec<_>>()
    };
    let unique = |units: &[Unit]| units.iter().filter(|u| u.text == unit.text).count() == 1;
    unique(old) && unique(new) && headings(old) == headings(new)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_to_context_are_not_independent() {
        let units = |body: &str| review_units(&format!("---\ntype: brd\n---\n{body}")).unwrap();
        let old = units("# Topic\na\nb\nc\nd");
        assert!(unchanged(&old, &units("# Topic\na\nb\nc\ne"), 2));
        for revised in [
            "# Topic\na\nb\ne\nd",
            "# Different\na\nb\nc\nd",
            "# Topic\na\nb\nc\nb",
        ] {
            assert!(!unchanged(&old, &units(revised), 2));
        }
    }
}
