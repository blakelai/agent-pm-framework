//! A calculation is a scoped consequence of exact input rows. A schedule
//! report, setting label or user approval of unrelated scope cannot supply it.
use super::*;
use crate::schedule::{PEOPLE, PLANNING};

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
        if self.authoring_version != Some(STANDARD_VERSION)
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
        let (_, project) = source("00_Governance/Project.md")?;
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
        if formulas.next().is_some()
            || !eligible(j, formula)
            || people.iter().any(|n| !eligible(i, *n))
        {
            return None;
        }
        let data = json!({"calculation":"allocation_capacity","unit":"person_days","formula":FORMULA,"values":values,
            "people":{"path":PEOPLE,"sha256":p.sha256,"lines":people},
            "planning":{"path":PLANNING,"sha256":f.sha256,"line":formula},
            "project_sha256":project.sha256,"authority":"scenario_only_without_independent_confirmation"});
        Some(Allocation {
            data,
            people,
            formula,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
