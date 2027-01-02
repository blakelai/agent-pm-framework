//! Frozen interpretation of completed v8 packets.
use super::*;
// Independent source assertions and demand breakdowns are not capacity.
// A matching interval, its endpoints and their aggregate must be supported
// by the selected original. A report, decision or setting cannot supply them.
fn independent(
    packet: &Packet,
    a: &Assessment,
    text: &str,
    ns: &[f64],
    ranges: &[[f64; 2]],
) -> bool {
    if a.evidence.iter().any(|e| {
        packet.original_quote(e)
            && e.path.starts_with("01_Sources/")
            && !e.path.starts_with("01_Sources/Assets/CLARIFICATION-")
            && e.quote.lines().any(|line| line.trim() == text.trim())
    }) {
        return true;
    }
    if ns.len() < 2 || ranges.is_empty() {
        return false;
    }
    let mut values = amounts(text)
        .filter(|(i, _)| !text[..*i].ends_with(|c: char| c.is_ascii_alphabetic()))
        .map(|(_, n)| n);
    let (Some(lo), Some(hi)) = (values.next(), values.next()) else {
        return false;
    };
    ranges.iter().any(|[a, b]| equal(lo, *a) && equal(hi, *b))
        && values.all(|n| ranges.iter().flatten().any(|v| equal(n, *v)))
}

impl Packet {
    pub(crate) fn historical_units(
        &self,
        allocation: Option<&Allocation>,
        a: &Assessment,
    ) -> Result<Option<Value>> {
        if self.authoring_version != Some(8) {
            return self.legacy_calculation(allocation, a);
        }
        if a.classification != Classification::Supported {
            return Ok(None);
        }
        let unit = self
            .units
            .iter()
            .find(|u| u.id == a.unit_id)
            .context("Missing allocation unit")?;
        self.check_v8(allocation, unit, a)
            .map_err(|e| anyhow::anyhow!("Allocation unit {}: {e}", unit.id))
    }
    fn check_v8(
        &self,
        allocation: Option<&Allocation>,
        unit: &Unit,
        a: &Assessment,
    ) -> Result<Option<Value>> {
        let Some(calc) = allocation else {
            if self
                .sources
                .iter()
                .any(|s| matches!(s.path.as_str(), PEOPLE | PLANNING))
            {
                let (m, _) = parse_note(&self.candidate)?;
                if matches!(m["type"].as_str(), Some("plan" | "delivery_plan"))
                    && m.get("capacity_source").is_none()
                    && m.get("forecast_version").is_none()
                {
                    let ns = quantities(&unit.text);
                    if !ns.is_empty()
                        && !independent(self, a, &unit.text, &ns, &demand_ranges(self, &a.evidence))
                        && (ns.iter().any(|n| n.fract() != 0.)
                            || !a.applies_decisions.is_empty()
                            || a.evidence
                                .iter()
                                .any(|e| matches!(e.path.as_str(), PEOPLE | PLANNING)))
                    {
                        anyhow::bail!(
                            "pin all current People rows, the canonical Planning formula and project"
                        );
                    }
                }
            }
            return Ok(None);
        };
        let Some(binding) = calc.units.get(&unit.id) else {
            return Ok(None);
        };
        let values = &calc.data["values"];
        let ns = binding
            .groups
            .iter()
            .flat_map(|g| g.quantities.iter().copied())
            .collect::<Vec<_>>();
        let demand = demand_ranges(self, &a.evidence);
        let known_total = values["total_person_days"]
            .as_object()
            .context("invalid allocation")?
            .values()
            .filter_map(Value::as_f64)
            .any(|t| ns.iter().any(|n| equal(*n, t)));
        if !known_total && independent(self, a, &unit.text, &ns, &demand) {
            return Ok(None);
        }
        if !known_total
            && binding.groups.iter().all(|g| g.roles.is_empty())
            && ns.iter().all(|n| n.fract() == 0.)
            && a.applies_decisions.is_empty()
            && !calc.cited(&a.evidence)
        {
            return Ok(None);
        }
        for id in &a.applies_decisions {
            let path = self
                .resolved_answers
                .iter()
                .find(|(_, v)| v.question_id == *id)
                .context("missing decision")?
                .0;
            let q = self
                .sources
                .iter()
                .find(|s| s.path == *path)
                .context("missing calculation Question")?;
            let (m, _) = parse_note(&q.content)?;
            ensure!(
                m["allocation_input_sha256"] == calc.data["input_sha256"],
                "decision {id} does not confirm this input revision. Use a scenario or confirm current premises"
            );
        }
        ensure!(
            calc.cited(&a.evidence),
            "incomplete allocation proof. Require {PEOPLE} rows {:?} and {PLANNING} line {}",
            calc.people,
            calc.formula
        );
        let mut checked = vec![];
        for group in &binding.groups {
            checked.extend(group.check(values, &demand)?);
        }
        let mut data = calc.data.clone();
        data.as_object_mut().unwrap().remove("units");
        data["unit_id"] = json!(unit.id);
        data["line"] = json!(binding.line);
        data["checked_outputs"] = json!(checked);
        Ok(Some(data))
    }
}
