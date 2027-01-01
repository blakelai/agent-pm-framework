//! A calculation is a scoped consequence of exact input rows. A schedule
//! report, setting label or user approval of unrelated scope cannot supply it.
use super::*;
use crate::schedule::{PEOPLE, PLANNING};

const PROJECT: &str = "00_Governance/Project.md";

/// A snapshot limits a subsequent application. It does not prove that the
/// question or conclusion confirms these settings.
pub(crate) fn snapshot(w: &Workspace) -> Option<String> {
    let digest = |path: &str| w.read(path).ok().map(|v| hash(v.as_bytes()));
    Some(input_digest(
        &digest(PROJECT)?,
        &digest(PEOPLE)?,
        &digest(PLANNING)?,
    ))
}
fn input_digest(project: &str, people: &str, planning: &str) -> String {
    hash(format!("allocation_capacity/v1\n{project}\n{people}\n{planning}").as_bytes())
}
const RULE: &str = "- Capacity equals `(FTE * Workdays - Absence) * Focus * (1 - Reserve)`. Absence is allocated person-days. Count each allowance once.";
const FORMULA: &str = "(FTE * Workdays - Absence) * Focus * (1 - Reserve)";

pub(crate) struct Allocation {
    pub data: Value,
    people: Vec<usize>,
    formula: usize,
}
impl Allocation {
    pub fn cited(&self, evidence: &[Support]) -> bool {
        let covers = |path: &str, line: usize| {
            evidence.iter().any(|e| {
                e.path == path
                    && e.start_line.is_some_and(|a| a <= line)
                    && e.end_line.is_some_and(|b| line <= b)
            })
        };
        covers(PLANNING, self.formula) && self.people.iter().all(|n| covers(PEOPLE, *n))
    }
}
impl Packet {
    pub(crate) fn allocation(&self, m: &Value) -> Option<Allocation> {
        if !matches!(self.authoring_version, Some(6 | STANDARD_VERSION))
            || !matches!(m["type"].as_str(), Some("plan" | "delivery_plan"))
            || m.get("capacity_source").is_some()
            || m.get("forecast_version").is_some()
        {
            return None;
        }
        let source = |path: &str| {
            self.sources
                .iter()
                .enumerate()
                .find(|(_, s)| s.path == path)
        };
        let (_, project) = source(PROJECT)?;
        let (i, p) = source(PEOPLE)?;
        let (j, f) = source(PLANNING)?;
        let project_id = parse_note(&project.content).ok()?.0;
        let (people, values) =
            crate::planning::nominal(&p.content, project_id["id"].as_str()?).ok()?;
        let eligible = |index, line| {
            self.eligible_ranges(index, m)
                .iter()
                .any(|[a, b]| *a <= line && line <= *b)
        };
        let mut formulas = f
            .content
            .lines()
            .enumerate()
            .filter_map(|(n, l)| l.contains(FORMULA).then_some(n + 1));
        let formula = formulas.next()?;
        if self.authoring_version == Some(STANDARD_VERSION)
            && f.content.lines().nth(formula - 1)?.trim() != RULE
        {
            return None;
        }
        if formulas.next().is_some()
            || !eligible(j, formula)
            || people.iter().any(|n| !eligible(i, *n))
        {
            return None;
        }
        let mut data = json!({"calculation":"allocation_capacity","unit":"person_days","formula":FORMULA,"values":values,
            "people":{"path":PEOPLE,"sha256":p.sha256,"lines":people},
            "planning":{"path":PLANNING,"sha256":f.sha256,"line":formula},
            "project_sha256":project.sha256,"authority":"scenario_only_without_independent_confirmation"});
        if self.authoring_version == Some(STANDARD_VERSION) {
            data["input_sha256"] = json!(input_digest(&project.sha256, &p.sha256, &f.sha256));
        }
        Some(Allocation {
            data,
            people,
            formula,
        })
    }
}

/// An assertion earns calculation evidence only for the quantities actually
/// present in it. Dates are context. Comparisons carry their own operands,
/// independently reviewed against the cited demand, and must balance.
fn quantities(text: &str) -> Vec<f64> {
    static N: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
        r"[0-9]{4}-[0-9]{2}-[0-9]{2}|[0-9]{1,2}/[0-9]{1,2}|[0-9]{1,2}\s*月|[-−]?[0-9]+(?:\.[0-9]+)?"
    ).unwrap()
    });
    N.find_iter(text)
        .filter_map(|m| m.as_str().replace('−', "-").parse().ok())
        .collect()
}
fn equal(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}
/// Demand totals need their own evidence. Check explicit intervals or
/// their aggregate from the quoted rows. The Reviewer still owns selection,
/// applicability, exclusions and the interpretation of a shortfall.
fn demand_ranges(packet: &Packet, evidence: &[Support]) -> Vec<[f64; 2]> {
    static RANGE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"([0-9]+(?:\.[0-9]+)?)\s*[–～~-]\s*([0-9]+(?:\.[0-9]+)?)").unwrap()
    });
    let mut ranges = Vec::new();
    for e in evidence.iter().filter(|e| {
        packet.original_quote(e)
            && e.path.starts_with("01_Sources/")
            && !e.path.starts_with("01_Sources/Assets/CLARIFICATION-")
    }) {
        for line in e.quote.lines() {
            let mut sum = [0., 0.];
            let mut count = 0;
            for pair in RANGE.captures_iter(line) {
                if let (Ok(lo), Ok(hi)) = (pair[1].parse::<f64>(), pair[2].parse::<f64>())
                    && lo <= hi
                {
                    ranges.push([lo, hi]);
                    sum[0] += lo;
                    sum[1] += hi;
                    count += 1;
                }
            }
            if count > 1 {
                ranges.push(sum);
            }
        }
    }
    ranges
}

fn outputs(values: &Value, text: &str, demand: &[[f64; 2]]) -> Result<Vec<Value>> {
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
    pub(crate) fn calculation(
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
            if self.authoring_version == Some(STANDARD_VERSION)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_revisions_do_not_transfer() {
        let stamp = input_digest("project", "people", "planning");
        assert_eq!(stamp, input_digest("project", "people", "planning"));
        for tuple in [
            ("new", "people", "planning"),
            ("project", "new", "planning"),
            ("project", "people", "new"),
        ] {
            assert_ne!(stamp, input_digest(tuple.0, tuple.1, tuple.2));
        }
        assert!(
            include_str!("../../../06_Delivery/Planning.md")
                .lines()
                .any(|line| line == RULE)
        );
    }

    #[test]
    fn scoped_rows_and_formula_are_required_together() {
        let mut data = String::from(
            "---\ntype: Reference\n---\n\n| Person | Role | Sprint | Project | FTE | Workdays | Absence | Focus | Reserve |\n|---|---|---|---|---|---|---|---|---|\n",
        );
        for (i, days) in [20, 19, 21, 19].into_iter().enumerate() {
            for person in ["A", "B"] {
                data.push_str(&format!(
                    "| {person} | 開發 | {} | P | 0.75 | {days} | 0 | 0.8 | 0.15 |\n",
                    i + 1
                ));
            }
        }
        let (lines, values) = crate::planning::nominal(&data, "P").unwrap();
        assert_eq!(lines, (7..=14).collect::<Vec<_>>());
        assert_eq!(values["total_person_days"]["開發"], 80.58);
        assert!(values["total_person_days"].get("QA").is_none());
        assert!(outputs(&values, "依 People 測試配置，開發 3 月 20.40、4 月 19.38、5 月 21.42、6 月至 6/28 為 19.38 合計 80.58", &[]).is_ok());
        for bad in [
            "開發 180.58",
            "開發 180.58、80.58",
            "開發 20.40、19.38、21.42、18.38 合計 80.58",
        ] {
            assert!(outputs(&values, bad, &[]).is_err());
        }
        assert!(
            outputs(
                &values,
                "56～89 與 80.58 比較，開發上界多 8.42、下界少 24.58",
                &[[56., 89.]]
            )
            .is_ok()
        );
        assert!(
            outputs(
                &values,
                "56～89 與 80.58 比較，開發上界多 8.42、下界少 24.58",
                &[]
            )
            .is_err()
        );
        let calc = Allocation {
            data: values,
            people: lines,
            formula: 23,
        };
        let pin = |path: &str, a, b| Support {
            path: path.into(),
            quote: String::new(),
            sha256: None,
            start_line: Some(a),
            end_line: Some(b),
        };
        assert!(calc.cited(&[pin(PEOPLE, 7, 14), pin(PLANNING, 22, 23)]));
        assert!(!calc.cited(&[pin(PEOPLE, 7, 13), pin(PLANNING, 22, 23)]));
        assert!(!calc.cited(&[pin(PEOPLE, 7, 14), pin(PLANNING, 22, 22)]));
        assert!(!calc.cited(&[pin("06_Delivery/Plan-Report.md", 1, 200)]));
        assert!(crate::planning::nominal(&data.replace("0.75", "1.5"), "P").is_err());
    }
}
