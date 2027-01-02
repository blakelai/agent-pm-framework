//! Selected lines bound navigation. Only qualified lines within that selection
//! can independently support a unit. Meaning is always assessed separately.
use super::*;

pub(super) fn qualifies(p: &Packet, id: usize, e: &Support) -> bool {
    p.original_quote(e) || (crate::claims::eligible(p, id, e) && p.independent_quote(e, false))
}

fn point(p: &Packet, index: usize, line: usize) -> Option<Support> {
    let s = p.sources.get(index)?;
    let quote = s.content.lines().nth(line.checked_sub(1)?)?;
    if quote.trim().is_empty() {
        return None;
    }
    Some(Support {
        path: s.path.clone(),
        sha256: Some(s.sha256.clone()),
        start_line: Some(line),
        end_line: Some(line),
        quote: quote.into(),
    })
}

fn selected(ranges: &[[usize; 2]], line: usize) -> bool {
    ranges.iter().any(|[a, b]| (*a..=*b).contains(&line))
}

pub(super) fn decision_anchor(p: &Packet, m: &Value, id: usize, e: &Value) -> Option<Value> {
    let i = e["source_id"].as_u64()?.checked_sub(1)? as usize;
    let source = p.sources.get(i)?;
    let a = e["start_line"].as_u64()? as usize;
    let b = e["end_line"].as_u64()? as usize;
    let (lo, hi) = (a.min(b), a.max(b));
    let selected = p.eligible_ranges(i, m);
    if !selected
        .iter()
        .any(|[start, end]| *start <= lo && hi <= *end)
    {
        return None;
    }
    let mut support = point(p, i, lo)?;
    support.end_line = Some(hi);
    support.quote = source
        .content
        .lines()
        .skip(lo - 1)
        .take(hi - lo + 1)
        .collect::<Vec<_>>()
        .join("\n");
    qualifies(p, id, &support)
        .then(|| json!({"path":source.path,"sha256":source.sha256,"start_line":lo,"end_line":hi}))
}

pub(super) fn inherited(p: &Packet, index: usize, ranges: &[[usize; 2]]) -> Value {
    let path = &p.sources[index].path;
    json!(
        p.inherited
            .iter()
            .filter(|c| &c.path == path && !c.structural && selected(ranges, c.line))
            .map(|c| json!({"line":c.line,"excluded_units":c.excluded_units}))
            .collect::<Vec<_>>()
    )
}

pub(super) fn required_input(
    p: &Packet,
    m: &Value,
    id: usize,
    def: &Value,
) -> Option<(usize, Support)> {
    let index = p.sources.iter().position(|s| s.path == def["source"])?;
    let line = usize::try_from(def["line"].as_u64()?).ok()?;
    if !selected(&p.eligible_ranges(index, m), line) {
        return None;
    }
    let e = point(p, index, line)?;
    (e.path == crate::schedule::PEOPLE || qualifies(p, id, &e)).then_some((index, e))
}

#[derive(Debug)]
pub(super) struct Fault {
    unit: usize,
    evidence: Vec<Support>,
    required: Option<(usize, Support)>,
    premise: bool,
    isolated: bool,
    secondary: Option<String>,
    others: Vec<Fault>,
}

impl std::error::Error for Fault {}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Supported candidate unit {} lacks qualified support.",
            self.unit
        )?;
        if let Some((i, e)) = &self.required {
            write!(
                f,
                " Reassess applicability using source {} line {}. Cite that line separately only if it supports the assertion. Otherwise request revision.",
                i + 1,
                e.start_line.unwrap()
            )?;
        } else {
            write!(
                f,
                " Context cannot establish the assertion. Select the original evidence or revise the claim."
            )?;
        }
        if let Some(other) = &self.secondary {
            write!(f, " Also: {other}")?;
        }
        Ok(())
    }
}

impl Fault {
    pub(super) fn new(a: &Assessment, premise: bool, required: Option<(usize, Support)>) -> Self {
        Self {
            unit: a.unit_id,
            evidence: a.evidence.clone(),
            premise,
            required,
            isolated: false,
            secondary: None,
            others: vec![],
        }
    }
    pub(super) fn context(p: &Packet, a: &Assessment) -> Self {
        // Only a unique eligible row *inside* a submitted interval can
        // justify re-evaluation. Never choose among plausible alternatives.
        let mut rows = p.inherited.iter().filter(|c| {
            !c.structural
                && !c.excluded_units.contains(&a.unit_id)
                && a.evidence.iter().any(|e| c.covers(e))
        });
        let required = rows.next().and_then(|c| {
            if rows.next().is_some() {
                return None;
            }
            let i = p.sources.iter().position(|s| s.path == c.path)?;
            let e = point(p, i, c.line)?;
            qualifies(p, a.unit_id, &e).then_some((i, e))
        });
        Self::new(a, false, required)
    }

    pub(super) fn include(&mut self, fault: Self) {
        if self.others.len() < 7 {
            self.others.push(fault);
        }
    }
    pub(super) fn repairable(&self) -> bool {
        self.isolated
    }

    // No corrected assessment can leave this probe. The caller returns the
    // original error even when a narrower row passes every independent check.
    pub(super) fn diagnose(&mut self, p: &Packet, mut value: Value) {
        if !self.others.is_empty() {
            return;
        }
        let Some((_, row)) = &self.required else {
            return;
        };
        let mut matches = self.evidence.iter().enumerate().filter(|(_, e)| {
            e.path == row.path
                && e.start_line <= row.start_line
                && row.end_line <= e.end_line
                && (e.start_line, e.end_line) != (row.start_line, row.end_line)
        });
        let Some((index, _)) = matches.next() else {
            return;
        };
        if matches.next().is_some() {
            return;
        }
        let Some(a) = value["assessments"]
            .as_array_mut()
            .and_then(|rows| rows.iter_mut().find(|a| a["unit_id"] == self.unit))
        else {
            return;
        };
        a["evidence"][index] = json!(row);
        match check_decoded(p, value, Interpretation::Current, vec![], vec![]) {
            Ok(review) => self.isolated = matches!(review.decision, Decision::Supported),
            Err(other) => {
                let detail = other.to_string();
                self.secondary = Some(if detail.starts_with("Allocation unit ") {
                    detail
                } else {
                    "Another assessment failed validation. No automatic correction.".into()
                });
            }
        }
    }
}

impl Observation {
    pub(crate) fn support_diagnostics(&self, w: &Workspace) -> Option<Vec<Value>> {
        let p = &self.packet;
        if !matches!(p.authoring_version, Some(16 | 17 | STANDARD_VERSION)) {
            return None;
        }
        let err = parse_calls(p, &self.saved_calls().ok()?, self.wire_format).err()?;
        let fault = err.downcast_ref::<Fault>()?;
        let m = parse_note(&p.candidate).ok()?.0;
        Some(
            std::iter::once(fault)
                .chain(&fault.others)
                .filter_map(|f| diagnostic(w, p, &m, f))
                .collect(),
        )
    }
}
fn diagnostic(w: &Workspace, p: &Packet, m: &Value, fault: &Fault) -> Option<Value> {
    let mut spans = vec![];
    for e in fault.evidence.iter().take(12) {
        let i = p.sources.iter().position(|s| s.path == e.path)?;
        let s = &p.sources[i];
        let (lo, hi) = (e.start_line?, e.end_line?);
        let ranges = p.eligible_ranges(i, m);
        let inherited = inherited(p, i, &ranges);
        let lines = inherited
            .as_array()?
            .iter()
            .filter(|c| {
                !c["excluded_units"]
                    .as_array()
                    .is_some_and(|ids| ids.contains(&json!(fault.unit)))
            })
            .filter_map(|c| c["line"].as_u64())
            .take(32)
            .collect::<Vec<_>>();
        let mut origins = vec![];
        if !p.original_quote(e) {
            let report = crate::claims::report(w, &s.path, &s.sha256, lo, hi);
            for row in report["claims"].as_array().into_iter().flatten() {
                for origin in crate::claims::original_ranges(row) {
                    if origins.len() < 6 && !origins.contains(&origin) {
                        origins.push(origin);
                    }
                }
            }
        }
        spans.push(json!({"source_id":i+1,"path":s.path,"reviewed":[lo,hi],"selected":ranges,"inherited_lines":lines,"original_ranges":origins,"qualified":qualifies(p,fault.unit,e)}));
    }
    Some(
        json!({"code":"independent_support","field":"units","unit_id":fault.unit,
    "issue":if fault.required.is_some(){"reviewer_locator"}else if fault.premise{"missing_premise_evidence"}else{"context_only"},
    "exclusion":"The selected quotation cannot establish this unit independently. Check lineage, unit exclusions and the exact eligible lines.",
    "required_input":fault.required.as_ref().map(|(i,e)|json!({"source_id":i+1,"line":e.start_line})),
    "spans":spans,"reason":fault.to_string(),"repair":"Check applicability. Read and explicitly cite relevant originals if needed, or revise the unsupported claim."}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet() -> Packet {
        let candidate = "---\ntype: plan\nevidence_ranges: [{path: pbi, sha256: h, start_line: 1, end_line: 3}]\ncalculation_proofs: {dev: {unit_id: 2, rendered: computed, definition: {name: dev, source: pbi, line: 1}}}\n---\nScope\ncomputed";
        serde_json::from_value(json!({"contract":"document_v3","authoring_version":STANDARD_VERSION,"document_language":"en","path":"plan.md",
            "candidate":candidate,"candidate_sha256":hash(candidate.as_bytes()),"units":review_units(candidate).unwrap(),
            "inherited":[{"path":"pbi","proof":"proof","document_id":"PBI","version":1,"line":1,"claim_id":"estimate","revision":1,"structural":false,"support":[],"excluded_units":[2]}],
            "sources":[{"path":"pbi","sha256":"h","content":"Estimate\nHeader\nContext"}]})).unwrap()
    }

    #[test]
    fn exact_input_survives_context_in_either_order() {
        let p = packet();
        let wire = p.wire().unwrap();
        assert_eq!(
            wire["calculation_premises"]["1"]["required_input"],
            json!({"line":1,"source_id":1})
        );
        assert_eq!(
            wire["sources"][0]["inherited_lines"],
            json!([{"line":1,"excluded_units":[2]}])
        );
        let exact = point(&p, 0, 1).unwrap();
        let broad = Support {
            quote: p.sources[0].content.clone(),
            end_line: Some(3),
            ..exact.clone()
        };
        assert!(!qualifies(&p, 1, &broad));
        assert!(!qualifies(&p, 2, &exact));
        for (a, b, n) in [
            (&broad, &exact, 2),
            (&exact, &broad, 2),
            (&exact, &exact, 1),
        ] {
            let mut review:Review=serde_json::from_value(json!({"decision":"supported","checked_sources":["pbi"],"assessments":[{"unit_id":1,"classification":"supported","rationale":"Estimate","evidence":[a,b]}],"findings":[],"question":"","body":""})).unwrap();
            calculations::complete(&p, &mut review).unwrap();
            normalize_evidence(&p, &mut review, false).unwrap();
            coalesce(&p, &mut review, &parse_note(&p.candidate).unwrap().0);
            let spans = &review.assessments[0].evidence;
            assert_eq!(spans.len(), n);
            assert_eq!(spans.iter().filter(|e| qualifies(&p, 1, e)).count(), 1);
        }
    }

    #[test]
    fn no_recovery_for_unselected_or_excluded_input() {
        let mut p = packet();
        let mut m = parse_note(&p.candidate).unwrap().0;
        let d = m["calculation_proofs"]["dev"]["definition"].clone();
        assert!(required_input(&p, &m, 1, &d).is_some());
        p.inherited[0].excluded_units.insert(1);
        assert!(required_input(&p, &m, 1, &d).is_none());
        p.inherited[0].excluded_units.clear();
        m["evidence_ranges"][0]["start_line"] = json!(2);
        assert!(required_input(&p, &m, 1, &d).is_none());
    }
    #[test]
    fn only_a_single_clean_locator_defect_permits_reassessment() {
        let mut p = packet();
        let digest = hash(p.sources[0].content.as_bytes());
        p.sources[0].sha256 = digest.clone();
        p.candidate = p
            .candidate
            .replace("sha256: h", &format!("sha256: {digest}"));
        p.candidate_sha256 = hash(p.candidate.as_bytes());
        let response = |lo, hi| json!({"decision":"supported","checked_sources":[1],"assessments":[{"unit_id":1,"classification":"supported","rationale":"Estimate","evidence":[{"source_id":1,"start_line":lo,"end_line":hi}]}],"findings":[],"question":"","body":""});
        let check = |v| check_review(&p, v, Interpretation::Current);
        check(response(1, 1)).unwrap();
        let broad = check(response(1, 3)).unwrap_err();
        assert!(mechanical_repair(&broad), "{broad}");
        for mut v in [response(1, 3), response(1, 4), response(2, 3)] {
            if v == response(1, 3) {
                v["checked_sources"] = json!([]);
            }
            assert!(!mechanical_repair(&check(v).unwrap_err()));
        }
        let mut v = response(1, 3);
        v["assessments"][0]["rationale"] = json!(" ");
        assert!(!mechanical_repair(&check(v).unwrap_err()));
    }

    #[test]
    fn multiple_possible_lines_are_not_a_mechanical_choice() {
        let mut p = packet();
        let broad = Support {
            quote: p.sources[0].content.clone(),
            end_line: Some(3),
            ..point(&p, 0, 1).unwrap()
        };
        let a = Assessment {
            unit_id: 1,
            classification: Classification::Supported,
            evidence: vec![broad],
            rationale: "estimate".into(),
            applies_decisions: vec![],
        };
        assert!(Fault::context(&p, &a).required.is_some());
        p.inherited.push(crate::claims::Inherited {
            line: 3,
            ..p.inherited[0].clone()
        });
        assert!(Fault::context(&p, &a).required.is_none());
    }
}
