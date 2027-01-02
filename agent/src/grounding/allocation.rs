//! A calculation is a scoped consequence of exact input rows. A schedule
//! report, setting label or user approval of unrelated scope cannot supply it.
mod basis;
mod frozen;
pub(crate) mod grant;
mod units;
mod v8;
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

pub(super) fn formula_line(text: &str, legacy_v6: bool) -> Option<usize> {
    let mut rules = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.contains(FORMULA));
    let (index, line) = rules.next()?;
    (rules.next().is_none() && (legacy_v6 || line.trim() == RULE)).then_some(index + 1)
}

pub(crate) struct Allocation {
    pub data: Value,
    units: BTreeMap<usize, units::Binding>,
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
        if !matches!(
            self.authoring_version,
            Some(6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) || !matches!(m["type"].as_str(), Some("plan" | "delivery_plan"))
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
        let formula = formula_line(&f.content, self.authoring_version == Some(6))?;
        if !eligible(j, formula) || people.iter().any(|n| !eligible(i, *n)) {
            return None;
        }
        let mut data = json!({"calculation":"allocation_capacity","unit":"person_days","formula":FORMULA,"values":values,
            "people":{"path":PEOPLE,"sha256":p.sha256,"lines":people},
            "planning":{"path":PLANNING,"sha256":f.sha256,"line":formula},
            "project_sha256":project.sha256,"authority":"scenario_only_without_independent_confirmation"});
        if matches!(
            self.authoring_version,
            Some(7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) {
            data["input_sha256"] = json!(input_digest(&project.sha256, &p.sha256, &f.sha256));
        }
        let units = if matches!(self.authoring_version, Some(8..=11)) {
            let units = units::bind(self, &data["values"]);
            data["units"] = json!(units.values().collect::<Vec<_>>());
            units
        } else {
            BTreeMap::new()
        };
        if matches!(
            self.authoring_version,
            Some(9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) {
            data["formula_version"] = json!("allocation_capacity/v1");
            data["balance_convention"] = json!(
                "capacity minus demand in person_days. Positive is surplus, negative is shortfall."
            );
            if !matches!(
                self.authoring_version,
                Some(12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
            ) {
                data["comparisons"] = units::comparisons(&units, &data["values"]);
            }
        }
        Some(Allocation {
            units,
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
    amounts(text).map(|(_, n)| n).collect()
}
fn amounts(text: &str) -> impl Iterator<Item = (usize, f64)> + '_ {
    static N: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
        r"[0-9]{4}-[0-9]{2}-[0-9]{2}|[0-9]{1,2}/[0-9]{1,2}|[0-9]{1,2}\s*月|[-−]?[0-9]+(?:\.[0-9]+)?"
    ).unwrap()
    });
    N.find_iter(text).filter_map(|m| {
        m.as_str()
            .replace('−', "-")
            .parse::<f64>()
            .ok()
            .map(|n| (m.start(), n))
    })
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
        assert!(frozen::outputs(&values, "依 People 測試配置，開發 3 月 20.40、4 月 19.38、5 月 21.42、6 月至 6/28 為 19.38 合計 80.58", &[]).is_ok());
        for bad in [
            "開發 180.58",
            "開發 180.58、80.58",
            "開發 20.40、19.38、21.42、18.38 合計 80.58",
        ] {
            assert!(frozen::outputs(&values, bad, &[]).is_err());
        }
        assert!(
            frozen::outputs(
                &values,
                "56～89 與 80.58 比較，開發上界多 8.42、下界少 24.58",
                &[[56., 89.]]
            )
            .is_ok()
        );
        assert!(
            frozen::outputs(
                &values,
                "56～89 與 80.58 比較，開發上界多 8.42、下界少 24.58",
                &[]
            )
            .is_err()
        );
        let calc = Allocation {
            units: BTreeMap::new(),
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
