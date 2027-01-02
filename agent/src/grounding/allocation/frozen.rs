//! Completed v6/v7 packet replay only. Never use to authorize current applications.
use super::*;
pub(super) fn outputs(values: &Value, text: &str, demand: &[[f64; 2]]) -> Result<Vec<Value>> {
    let totals = values["total_person_days"]
        .as_object()
        .context("Missing capacity totals")?;
    let mut verified = Vec::new();
    for clause in text.split(['；', ';', '。']) {
        let ns = quantities(clause);
        if ns.is_empty() {
            continue;
        }
        // A source attribution can itself contain a role name. Only bind
        // names from the field containing the figures and its local label.
        let mut field = clause;
        while let Some((prefix, rest)) = field.split_once([',', '，'])
            && quantities(prefix).is_empty()
        {
            field = rest;
        }
        let named = totals.keys().any(|role| field.contains(role));
        let mut found = false;
        for (role, total) in totals {
            if named && !field.contains(role) {
                continue;
            }
            let t = total.as_f64().context("Invalid capacity total")?;
            let mut series = values["by_period"]
                .as_array()
                .context("Missing periods")?
                .iter()
                .filter(|row| row["role"] == *role)
                .filter_map(|row| row["person_days"].as_f64())
                .collect::<Vec<_>>();
            series.push(t);
            let valid = match ns.as_slice() {
                [n] => equal(*n, t),
                [lo, hi, n, above, below]
                    if demand.iter().any(|[a, b]| equal(*a, *lo) && equal(*b, *hi))
                        && equal(*n, t)
                        && equal((*hi - t).abs(), *above)
                        && equal((t - *lo).abs(), *below) =>
                {
                    true
                }
                _ => ns.len() == series.len() && ns.iter().zip(&series).all(|(a, b)| equal(*a, *b)),
            };
            if named {
                ensure!(
                    valid,
                    "Capacity quantities for {role} must match the native period values and total {t}"
                );
            }
            if valid {
                found = true;
                verified.push(json!({"role":role,"total_person_days":t,"printed_quantities":ns}));
            }
        }
        ensure!(
            found,
            "Separate other quantities from nominal capacity and use the native values"
        );
    }
    Ok(verified)
}
impl Packet {
    pub(super) fn legacy_calculation(
        &self,
        allocation: Option<&Allocation>,
        a: &Assessment,
    ) -> Result<Option<Value>> {
        let text = &self
            .units
            .iter()
            .find(|u| u.id == a.unit_id)
            .context("Missing capacity unit")?
            .text;
        let has = |path: &str| a.evidence.iter().any(|e| e.path == path);
        let Some(calc) = allocation.filter(|calc| calc.cited(&a.evidence)) else {
            if self.authoring_version == Some(7)
                && has(PEOPLE)
                && has(PLANNING)
                && !quantities(text).is_empty()
            {
                let (m, _) = parse_note(&self.candidate)?;
                ensure!(
                    !matches!(m["type"].as_str(), Some("plan" | "delivery_plan"))
                        || m.get("capacity_source").is_some()
                        || m.get("forecast_version").is_some(),
                    "Use the canonical Planning formula and every applicable People row for numeric allocation claims"
                );
            }
            return Ok(None);
        };
        if self.authoring_version == Some(6) {
            return Ok(Some(calc.data.clone()));
        }
        let checked = outputs(
            &calc.data["values"],
            text,
            &demand_ranges(self, &a.evidence),
        )?;
        if checked.is_empty() {
            return Ok(None);
        }
        for id in &a.applies_decisions {
            let path = self
                .resolved_answers
                .iter()
                .find(|(_, v)| v.question_id == *id)
                .context("Missing calculation confirmation")?
                .0;
            let q = self
                .sources
                .iter()
                .find(|s| s.path == *path)
                .context("Missing calculation Question")?;
            let (m, _) = parse_note(&q.content)?;
            ensure!(
                m["allocation_input_sha256"] == calc.data["input_sha256"],
                "Allocation inputs changed or were never pinned. Use an unconfirmed scenario or confirm current premises"
            );
        }
        let mut data = calc.data.clone();
        data["checked_outputs"] = json!(checked);
        Ok(Some(data))
    }
}
