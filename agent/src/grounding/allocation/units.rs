//! Compile obligations from the candidate and the native role inventory.
//! An assessment can satisfy an obligation, never remove it or select a role.
use super::*;

#[derive(Debug, Serialize)]
pub(super) struct Binding {
    unit_id: usize,
    pub(super) line: usize,
    pub(super) groups: Vec<Group>,
}

#[derive(Debug, Default, Serialize)]
pub(super) struct Group {
    pub(super) roles: BTreeSet<String>,
    pub(super) quantities: Vec<f64>,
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
    pub(super) fn check(&self, values: &Value, demand: &[[f64; 2]]) -> Result<Vec<Value>> {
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

#[derive(Serialize)]
struct Balance {
    demand_person_days: [f64; 2],
    capacity_person_days: f64,
    balance_at_low: f64,
    balance_at_high: f64,
}

impl Balance {
    fn from_values(capacity: f64, lo: f64, hi: f64) -> Self {
        let net = |demand: f64| ((capacity - demand) * 1e9_f64).round() / 1e9;
        Self {
            demand_person_days: [lo, hi],
            capacity_person_days: capacity,
            balance_at_low: net(lo),
            balance_at_high: net(hi),
        }
    }
}

// These are comparisons to check. Neither the operands nor their applicability
// are established until the unit cites the demand and the full input set.
pub(super) fn comparisons(units: &BTreeMap<usize, Binding>, values: &Value) -> Value {
    let mut out = vec![];
    for binding in units.values() {
        for g in &binding.groups {
            if let [lo, hi, _, _, _] = g.quantities.as_slice()
                && lo <= hi
                && g.check(values, &[]).is_err()
            {
                for role in &g.roles {
                    if let Some(total) = values["total_person_days"][role].as_f64() {
                        out.push(json!({"unit_id":binding.unit_id,"role":role,"expected":Balance::from_values(total,*lo,*hi)}));
                    }
                }
            }
        }
    }
    json!(out)
}

fn measure() -> &'static regex::Regex {
    static UNIT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)人日|\bPD\b|\bperson-days?\b").unwrap()
    });
    &UNIT
}
pub(super) fn has_measure(text: &str) -> bool {
    measure().is_match(text)
}
fn dimension(text: &str) -> Result<()> {
    let mut found = false;
    for u in measure().find_iter(text) {
        ensure!(
            text[..u.start()]
                .trim_end()
                .ends_with(|c: char| c.is_ascii_digit()),
            "use unscaled person-days immediately after the printed quantity"
        );
        found = true;
    }
    ensure!(
        found,
        "include an explicit person-day unit (人日 or PD) on the calculation"
    );
    Ok(())
}

impl Binding {
    pub(super) fn checked(
        &self,
        text: &str,
        values: &Value,
        ranges: &[[f64; 2]],
    ) -> Result<Vec<Value>> {
        dimension(text)?;
        let mut checked = vec![];
        for group in &self.groups {
            for mut record in group.check(values, ranges)? {
                let role = &record["role"];
                let periods = values["by_period"]
                    .as_array()
                    .context("missing periods")?
                    .iter()
                    .filter(|r| &r["role"] == role)
                    .map(|r| r["sprint"].clone())
                    .collect::<Vec<_>>();
                record["unit"] = json!("person_days");
                record["periods"] = json!(periods);
                if record["output"]["kind"] == "comparison" {
                    let [lo, hi, capacity, _, _] = group.quantities.as_slice() else {
                        anyhow::bail!("missing operands")
                    };
                    record["output"] = json!({"kind":"comparison","balance":Balance::from_values(*capacity,*lo,*hi)});
                }
                checked.push(record);
            }
        }
        Ok(checked)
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
    fn balance_is_capacity_minus_demand_and_units_are_unscaled() {
        let balance = Balance::from_values(80.58, 56., 89.);
        assert_eq!(
            (balance.balance_at_low, balance.balance_at_high),
            (24.58, -8.42)
        );
        let deficit = Balance::from_values(53.72, 56., 89.);
        assert_eq!(
            (deficit.balance_at_low, deficit.balance_at_high),
            (-2.28, -35.28)
        );
        for ok in ["9 PD", "4.25 人日", "40 person-days"] {
            assert!(dimension(ok).is_ok());
        }
        for bad in ["9 kPD", "4.25 萬人日", "9 hours", "9"] {
            assert!(dimension(bad).is_err());
        }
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

A, total 9 PD";
        let packet: Packet = serde_json::from_value(json!({
            "authoring_version":STANDARD_VERSION, "document_language":"en",
            "path":"plan.md","candidate_sha256":hash(candidate.as_bytes()),
            "candidate":candidate,"sources":[],"units":review_units(candidate).unwrap()
        }))
        .unwrap();
        let values = json!({"total_person_days":{"A":9.},"by_period":[{"role":"A","sprint":1,"person_days":9.}]});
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
        assert!(packet.calculation(None, &a).is_err());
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
