//! Compile obligations from the candidate and the native role inventory.
//! An assessment can satisfy an obligation, never remove it or select a role.
use super::*;

#[derive(Debug, Serialize)]
pub(super) struct Binding {
    unit_id: usize,
    line: usize,
    groups: Vec<Group>,
}

#[derive(Debug, Default, Serialize)]
struct Group {
    roles: BTreeSet<String>,
    quantities: Vec<f64>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Output {
    Total,
    PeriodSeries,
    Comparison {
        demand: [f64; 2],
        differences: [f64; 2],
    },
}

fn groups(text: &str, values: &Value) -> Vec<Group> {
    let Some(roles) = values["total_person_days"].as_object() else {
        return vec![];
    };
    let numbers = amounts(text).collect::<Vec<_>>();
    if numbers.is_empty() {
        return vec![];
    }
    // Only exact registered names are labels. Longest match at a position
    // keeps a role whose name contains another role indivisible.
    let mut labels = roles
        .keys()
        .filter(|s| !s.is_empty())
        .flat_map(|role| text.match_indices(role).map(move |(at, _)| (at, role)))
        .collect::<Vec<_>>();
    labels.sort_by_key(|(at, r)| (*at, std::cmp::Reverse(r.len())));
    let mut end = 0;
    labels.retain(|(at, r)| {
        if *at < end {
            return false;
        }
        end = at + r.len();
        true
    });
    let mut fields = vec![];
    let mut group = Group::default();
    let mut labels = labels.into_iter().peekable();
    for (at, n) in numbers {
        while let Some((_, role)) = labels.next_if(|(pos, _)| *pos < at) {
            if !group.quantities.is_empty() {
                fields.push(std::mem::take(&mut group));
            }
            group.roles.insert(role.clone());
        }
        group.quantities.push(n);
    }
    fields.push(group);
    // In a comparison the role may label the capacity between the demand
    // operands and their differences. No neighbouring unit supplies a label.
    if fields.len() == 2 && fields[0].roles.is_empty() {
        let tail = fields.pop().unwrap();
        fields[0].roles = tail.roles;
        fields[0].quantities.extend(tail.quantities);
    }
    if fields.len() == 1 && fields[0].roles.is_empty() {
        fields[0].roles.extend(labels.map(|(_, role)| role.clone()));
    }
    // Each role has one series per unit. A name repeated in a preamble
    // belongs to its own subsequent field. Never infer a name from a value.
    let mut assigned = BTreeSet::new();
    for field in fields.iter_mut().rev() {
        field.roles.retain(|role| assigned.insert(role.clone()));
    }
    fields
}

pub(super) fn bind(packet: &Packet, values: &Value) -> BTreeMap<usize, Binding> {
    let Ok((_, body)) = parse_note(&packet.candidate) else {
        return BTreeMap::new();
    };
    let offset = packet.candidate.lines().count() - body.lines().count();
    unit_lines(&body)
        .enumerate()
        .filter_map(|(index, (line, text))| {
            let groups = groups(text, values);
            let unit_id = index + 1;
            (!groups.is_empty()).then_some((
                unit_id,
                Binding {
                    unit_id,
                    line: offset + line,
                    groups,
                },
            ))
        })
        .collect()
}

impl Group {
    fn check(&self, values: &Value, demand: &[[f64; 2]]) -> Result<Vec<Value>> {
        ensure!(!self.roles.is_empty(), "missing or ambiguous People role");
        let mut out = vec![];
        for role in &self.roles {
            let t = values["total_person_days"][role]
                .as_f64()
                .context("unknown role")?;
            let series = values["by_period"]
                .as_array()
                .context("missing periods")?
                .iter()
                .filter(|row| row["role"] == *role)
                .filter_map(|row| row["person_days"].as_f64())
                .chain([t])
                .collect::<Vec<_>>();
            let output = match self.quantities.as_slice() {
                [n] if equal(*n, t) => Output::Total,
                ns if ns.len() == series.len()
                    && ns.iter().zip(&series).all(|(a, b)| equal(*a, *b)) =>
                {
                    Output::PeriodSeries
                }
                [lo, hi, n, above, below]
                    if equal(*n, t)
                        && demand.iter().any(|[a, b]| equal(*lo, *a) && equal(*hi, *b))
                        && equal((*hi - t).abs(), *above)
                        && equal((t - *lo).abs(), *below) =>
                {
                    Output::Comparison {
                        demand: [*lo, *hi],
                        differences: [*above, *below],
                    }
                }
                _ => anyhow::bail!(
                    "figures do not match {role} period series and total {t} or a substantiated demand comparison"
                ),
            };
            out.push(json!({"role":role,"total_person_days":t,"printed_quantities":self.quantities,"output":output}));
        }
        Ok(out)
    }
}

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
    pub(crate) fn calculation(
        &self,
        allocation: Option<&Allocation>,
        a: &Assessment,
    ) -> Result<Option<Value>> {
        if self.authoring_version != Some(STANDARD_VERSION) {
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
        self.check_allocation(allocation, unit, a)
            .map_err(|e| anyhow::anyhow!("Allocation unit {}: {e}", unit.id))
    }
    fn check_allocation(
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

#[cfg(test)]
mod tests {
    use super::*;
    fn verify(text: &str) -> Result<Vec<Value>> {
        let values = json!({"total_person_days":{"A":9.,"AA":3.,"QA":3.},"by_period":[{"role":"A","person_days":4.},{"role":"A","person_days":5.}]});
        let mut outputs = vec![];
        for g in groups(text, &values) {
            outputs.extend(g.check(&values, &[[7., 12.]])?);
        }
        Ok(outputs)
    }
    #[test]
    fn totals_bind_to_explicit_roles_not_punctuation_or_another_equal_value() {
        for t in [
            "A，合計 3",
            "A | 3",
            "A and QA — 3",
            "total 3",
            "A 3 then A 9",
        ] {
            assert!(verify(t).is_err(), "{t}");
        }
        assert_eq!(verify("A，合計 9").unwrap()[0]["role"], "A");
        assert_eq!(verify("AA: 3").unwrap().len(), 1);
        let both = verify("QA and AA: 3").unwrap();
        assert_eq!(both.len(), 2);
        assert_eq!(both[0]["role"], "AA");
        assert_eq!(both[1]["role"], "QA");
    }
    #[test]
    fn every_output_must_balance_in_the_same_unit() {
        assert_eq!(
            verify("A 4,5 = 9").unwrap()[0]["output"]["kind"],
            "period_series"
        );
        assert_eq!(
            verify("7～12 compared to 9 for A, differences 3 and 2").unwrap()[0]["output"]["kind"],
            "comparison"
        );
        for t in [
            "A 5,4 = 9",
            "A 7～12 vs 9, 13 and 2",
            "A 7～13 vs 9, 4 and 2",
            "A 9 then QA 9",
        ] {
            assert!(verify(t).is_err(), "{t}");
        }
    }

    #[test]
    fn assessment_omissions_cannot_remove_candidate_obligations() {
        let candidate = "---
type: plan
---

A, total 9";
        let packet: Packet = serde_json::from_value(json!({
            "authoring_version":STANDARD_VERSION, "document_language":"en",
            "path":"plan.md","candidate_sha256":hash(candidate.as_bytes()),
            "candidate":candidate,"sources":[],"units":review_units(candidate).unwrap()
        }))
        .unwrap();
        let values = json!({"total_person_days":{"A":9.},"by_period":[]});
        let calc = Allocation {
            units: bind(&packet, &values),
            data: json!({"values":values}),
            people: vec![4],
            formula: 6,
        };
        let mut a = Assessment {
            unit_id: 1,
            classification: Classification::Supported,
            rationale: String::new(),
            applies_decisions: vec![],
            evidence: vec![],
        };
        for (path, line) in [(PEOPLE, 4), (PLANNING, 6)] {
            assert!(
                packet
                    .calculation(Some(&calc), &a)
                    .unwrap_err()
                    .to_string()
                    .contains("incomplete allocation proof")
            );
            a.evidence.push(Support {
                path: path.into(),
                start_line: Some(line),
                end_line: Some(line),
                sha256: None,
                quote: String::new(),
            });
        }
        let proof = packet.calculation(Some(&calc), &a).unwrap().unwrap();
        assert_eq!(proof["checked_outputs"][0]["role"], "A");
        assert_eq!(proof["line"], 5);
        a.evidence.remove(0);
        assert!(packet.calculation(Some(&calc), &a).is_err());
    }
}
