//! Source attribution, input authority and arithmetic are distinct proofs.
//! A missing set of operands is an error for a derived unit, never a request
//! to fall back to decision authority.
use super::*;

// Navigation is not a quantity. Preserve any authored label (including a
// conflicting number); ignore only the destination and exact auto-labelled
// paths from the packet. Do not change interpretation of frozen reviews.
fn visible_claim(text: &str, is_path: impl Fn(&str) -> bool) -> String {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out = String::new();
    let mut start = None;
    for event in Parser::new(text) {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => start = Some(out.len()),
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some(at) = start.take()
                    && is_path(&out[at..])
                {
                    out.truncate(at);
                    out.push(' ');
                }
            }
            Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => {
                out.push_str(&t)
            }
            _ => (),
        }
    }
    out
}

enum Basis {
    Independent,
    Demand,
    Allocation,
    Comparison,
}

fn editable(m: &Value) -> bool {
    matches!(m["type"].as_str(), Some("plan" | "delivery_plan"))
        && m.get("capacity_source").is_none()
        && m.get("forecast_version").is_none()
}

fn demand(ns: &[f64], ranges: &[[f64; 2]]) -> bool {
    match ns {
        [endpoint] => ranges.iter().flatten().any(|v| equal(*v, *endpoint)),
        [lo, hi, rest @ ..] => {
            ranges.iter().any(|[a, b]| equal(*lo, *a) && equal(*hi, *b))
                && rest
                    .iter()
                    .all(|n| ranges.iter().flatten().any(|v| equal(*n, *v)))
        }
        _ => false,
    }
}

impl Packet {
    // Only an approved allocation section for the current target can
    // participate in a settings grant. Other decisions retain their own
    // impact and adoption, never the calculation's confirmation scope.
    fn input_grants(&self) -> BTreeMap<String, String> {
        self.resolved_answers
            .iter()
            .filter_map(|(path, answer)| {
                let source = self
                    .sources
                    .iter()
                    .find(|s| s.path == *path && s.sha256 == answer.question_sha256)?;
                let (meta, _) = parse_note(&source.content).ok()?;
                let revision = if self.authoring_version == Some(9) {
                    meta["allocation_input_sha256"].as_str()?.to_owned()
                } else {
                    grant::AllocationPremise::approved(self, &meta, answer)?
                };
                Some((answer.question_id.clone(), revision))
            })
            .collect()
    }

    pub(crate) fn bind_planning_revision(&mut self, w: &Workspace, m: &Value) {
        if editable(m) && !self.input_grants().is_empty() {
            self.planning_revision = snapshot(w);
        }
    }

    fn check_jurisdiction(&self, grants: &BTreeMap<String, String>) -> Result<()> {
        for (id, input) in grants {
            ensure!(
                self.planning_revision.as_ref() == Some(input),
                "decision {id} does not confirm this input revision. Use a scenario or confirm current premises"
            );
        }
        Ok(())
    }

    fn basis(&self, unit: &Unit, a: &Assessment, ranges: &[[f64; 2]], applies: bool) -> Basis {
        let visible;
        let claim = if matches!(
            self.authoring_version,
            Some(15 | 16 | 17 | STANDARD_VERSION)
        ) && unit.text.contains('[')
        {
            visible = visible_claim(&unit.text, |label| {
                self.sources.iter().any(|s| s.path == label)
            });
            visible.as_str()
        } else {
            &unit.text
        };
        let ns = amounts(claim)
            .filter(|(i, n)| {
                n.fract() != 0. || !claim[..*i].ends_with(|c: char| c.is_ascii_alphabetic())
            })
            .map(|(_, n)| n)
            .collect::<Vec<_>>();
        if ns.is_empty() {
            return Basis::Independent;
        }
        let is_input = |path: &str| matches!(path, PEOPLE | PLANNING);
        let settings = a.evidence.iter().any(|e| is_input(&e.path));

        // A published decision is a grant within its own scope. It cannot be
        // the numeric source for a nominal calculation. Demand instead has
        // direct original intervals, even when accompanied by People context.
        if !applies && demand(&ns, ranges) {
            return Basis::Demand;
        }
        if matches!(ns.as_slice(),[lo,hi,_,_,_] if lo<=hi && ranges.iter().any(|[a,b]|equal(*lo,*a)&&equal(*hi,*b)))
        {
            return Basis::Comparison;
        }
        // A numerical business decision can stand on its own verified
        // conclusion. It cannot supply a person-day calculation.
        if matches!(
            self.authoring_version,
            Some(10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) && !applies
            && !units::has_measure(&unit.text)
            && a.evidence.iter().any(|e| {
                self.claim_decision(e)
                    .is_some_and(|d| a.applies_decisions.iter().any(|id| d["id"] == *id))
                    && ns
                        .iter()
                        .all(|v| amounts(&e.quote).any(|(_, n)| equal(*v, n)))
            })
        {
            return Basis::Independent;
        }
        if applies || settings {
            return Basis::Allocation;
        }

        // A source-only scenario can be independently reviewed without using
        // configured capacity. Require positive source lineage, never absence
        // of settings alone. A decision, a report or a setting cannot supply it.
        let sources = a
            .evidence
            .iter()
            .filter(|e| {
                !e.path.starts_with("00_Governance/")
                    && self.claim_decision(e).is_none()
                    && (self.original_quote(e) || crate::claims::eligible(self, unit.id, e))
            })
            .collect::<Vec<_>>();
        let attributed = ns.iter().all(|v| {
            sources
                .iter()
                .any(|e| amounts(&e.quote).any(|(_, n)| equal(*v, n)))
        });
        let source_scenario = sources.iter().any(|s| amounts(&s.quote).next().is_some())
            && !self.sources.iter().any(|s| is_input(&s.path));
        if attributed || source_scenario {
            Basis::Independent
        } else {
            Basis::Allocation
        }
    }

    fn resolve_allocation(
        &self,
        allocation: Option<&Allocation>,
        unit: &Unit,
        a: &Assessment,
        ranges: &[[f64; 2]],
        grants: &BTreeMap<String, String>,
    ) -> Result<Value> {
        let calc = allocation.with_context(|| {
            format!("read and cite {PEOPLE} project rows, {PLANNING} canonical formula and {PROJECT} before using allocation outputs")
        })?;
        if !grants.is_empty() {
            ensure!(
                calc.data["input_sha256"].as_str() == self.planning_revision.as_deref(),
                "allocation inputs differ from the current project revision"
            );
        }
        ensure!(
            calc.cited(&a.evidence),
            "incomplete allocation proof. Require {PEOPLE} rows {:?} and {PLANNING} line {}",
            calc.people,
            calc.formula
        );
        let binding = calc
            .units
            .get(&unit.id)
            .context("missing allocation quantities")?;
        let mut data = calc.data.clone();
        let checked = binding.checked(&unit.text, &data["values"], ranges)?;
        data.as_object_mut()
            .unwrap()
            .retain(|k, _| k != "units" && k != "comparisons");
        data["input_grants"] = json!(grants);
        data["unit_id"] = json!(unit.id);
        data["line"] = json!(binding.line);
        data["checked_outputs"] = json!(checked);
        Ok(data)
    }

    pub(crate) fn calculation(
        &self,
        allocation: Option<&Allocation>,
        a: &Assessment,
    ) -> Result<Option<Value>> {
        if !matches!(
            self.authoring_version,
            Some(9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) {
            return self.historical_units(allocation, a);
        }
        if a.classification != Classification::Supported
            || !editable(&parse_note(&self.candidate)?.0)
        {
            return Ok(None);
        }
        let unit = self
            .units
            .iter()
            .find(|u| u.id == a.unit_id)
            .context("Missing allocation unit")?;
        let mut grants = self.input_grants();
        grants.retain(|id, _| a.applies_decisions.contains(id));
        if matches!(
            self.authoring_version,
            Some(12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) {
            self.check_jurisdiction(&grants)?;
            if matches!(self.authoring_version, Some(17 | STANDARD_VERSION)) {
                // A literal invocation of the native PERT expression with
                // a result is not a source row. Do not recover numbers from it.
                static PERT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                    regex::Regex::new(r"(?i)\(O\+4[*×]?M\+P\)/6.*[0-9](?:人日|PD\b|person-days?)")
                        .unwrap()
                });
                let compact = unit.text.split_whitespace().collect::<String>();
                ensure!(
                    !PERT.is_match(&compact),
                    "Allocation unit {}: put derived PERT results in named {{{{calc:name}}}} slots. Select the original estimate operand_ref and cite its scope separately.",
                    unit.id
                );
            }
            let meta = parse_note(&self.candidate)?.0;
            if let Some(proof) = calculations::generated(&meta, a.unit_id + 1) {
                if !grants.is_empty() {
                    ensure!(
                        proof["inputs"]["settings"].as_str() == self.planning_revision.as_deref()
                            && self.planning_revision.is_some(),
                        "Allocation confirmation does not match this calculation"
                    );
                }
                // The premise is not a second derivation. The generated
                // row alone owns the result. Grants are checked above even
                // though no authored quantity inherits that proof.
                if matches!(
                    self.authoring_version,
                    Some(13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
                ) {
                    return Ok(None);
                }
                let mut result = proof.clone();
                result["input_grants"] = json!(grants);
                return Ok(Some(result));
            }
            if matches!(self.authoring_version, Some(17 | STANDARD_VERSION)) {
                // Decision grants still bind the actual revision. Prose cannot
                // create a calculation edge, even with a supported verdict.
                if !grants.is_empty() {
                    for path in [PEOPLE, PLANNING] {
                        ensure!(
                            self.sources.iter().any(|s| s.path == path),
                            "Cite {PEOPLE} and {PLANNING} for the allocation grant"
                        );
                    }
                }
                return Ok(None);
            }
            // Settings prose can describe assumptions, dates, fractions and row
            // numbers. It cannot mint a day result. Never infer operand order.
            if a.evidence
                .iter()
                .any(|e| matches!(e.path.as_str(), PEOPLE | PLANNING))
            {
                static RESULT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                    regex::Regex::new(r"(?i)[0-9]\s*(?:人日|PD\b|person.days?)").unwrap()
                });
                ensure!(
                    !RESULT.is_match(&unit.text),
                    "Allocation unit {}: use a named calculation slot for derived person-days. Cite independent demand separately",
                    a.unit_id
                );
                return Ok(None);
            }
        }
        let ranges = demand_ranges(self, &a.evidence);
        let basis = self.basis(unit, a, &ranges, !grants.is_empty());
        // Bind the grant even if the author omitted every calculation input.
        // A qualitative choice grounded in the settings is also revision-bound.
        if matches!(
            self.authoring_version,
            Some(10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
        ) || matches!(basis, Basis::Allocation | Basis::Comparison)
            || a.evidence
                .iter()
                .any(|e| matches!(e.path.as_str(), PEOPLE | PLANNING))
        {
            self.check_jurisdiction(&grants)
                .map_err(|e| anyhow::anyhow!("Allocation unit {}: {e}", unit.id))?;
        }
        match basis {
            Basis::Independent | Basis::Demand => Ok(None),
            Basis::Allocation | Basis::Comparison
                if matches!(
                    self.authoring_version,
                    Some(12 | 13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
                ) =>
            {
                anyhow::bail!(
                    "Allocation unit {}: use a named calculation with current {PEOPLE}, {PLANNING}, Project and Iterations inputs or cite the independently sourced demand",
                    unit.id
                )
            }
            Basis::Allocation | Basis::Comparison => self
                .resolve_allocation(allocation, unit, a, &ranges, &grants)
                .map(Some)
                .map_err(|e| anyhow::anyhow!("Allocation unit {}: {e}", unit.id)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_link_digits_are_not_quantities_but_authored_labels_are() {
        let s = visible_claim(
            r"情境 [01\_Sources\/A42\.md](../01_Sources/A42.md) [8.43 人日](../X18.md)",
            |p| p == "01_Sources/A42.md",
        );
        assert_eq!(quantities(&s), vec![8.43]);
    }
    #[test]
    fn independently_evidenced_endpoints_need_no_capacity() {
        let ranges = [[12., 18.], [8., 10.], [20., 28.]];
        for ns in [
            &[12.][..],
            &[18.],
            &[12., 18.],
            &[20., 28., 12., 8., 18., 10.],
        ] {
            assert!(demand(ns, &ranges));
        }
        for ns in [&[13.][..], &[12., 28.], &[20., 28., 25., 5., 3.]] {
            assert!(!demand(ns, &ranges));
        }
        assert!(!demand(&[12.], &[]));
    }

    #[test]
    fn omitted_author_inputs_cannot_turn_a_calculation_into_a_decision() {
        let candidate = "---\ntype: plan\n---\nA: 53.72 PD";
        let mut packet:Packet=serde_json::from_value(json!({
          "authoring_version":STANDARD_VERSION,"document_language":"en","path":"plan.md",
          "candidate":candidate,"candidate_sha256":hash(candidate.as_bytes()),"units":review_units(candidate).unwrap(),
          "planning_revision":"current",
          "sources":[{"path":"question","sha256":"q","content":"---\nallocation_request: {kind: allocation_capacity, revision: prior}\naffected_paths: [plan.md]\n---\n"},{"path":"decision","sha256":"a","content":"<!-- allocation_capacity/v1:Q:prior -->\n### Q\n<!-- decision:Q -->\nuse current assumptions\n<!-- end:Q -->\n"}],
          "resolved_answers":{"question":{"question_sha256":"q","question_id":"Q","answer_sha256":"a","answer_path":"decision","locator":"l"}}
        })).unwrap();
        let a = Assessment {
            unit_id: 1,
            classification: Classification::Supported,
            applies_decisions: vec!["Q".into()],
            rationale: String::new(),
            evidence: vec![Support {
                path: "decision".into(),
                start_line: Some(1),
                end_line: Some(1),
                quote: "use current assumptions".into(),
                sha256: Some("a".into()),
            }],
        };
        assert!(
            packet
                .calculation(None, &a)
                .unwrap_err()
                .to_string()
                .contains("input revision")
        );
        let mut generic = packet.clone();
        // Frozen receipts enforce the former prose-number rule. Current
        // semantic assessments do not issue arithmetic proof for prose.
        generic.authoring_version = Some(16);
        generic.sources[0].content = "---\nallocation_input_sha256: prior\n---\n".into();
        assert!(generic.input_grants().is_empty());
        // A generic business decision only supports its own operational
        // quantities. It cannot stand in for the People and Planning inputs.
        generic.sources[1].content =
            "### Q\n<!-- decision:Q -->\nHandle 2 courses manually.\n<!-- end:Q -->\n".into();
        let mut business = a.clone();
        let edge = &mut business.evidence[0];
        edge.start_line = Some(3);
        edge.end_line = Some(3);
        edge.quote = "Handle 2 courses manually.".into();
        generic.units[0].text = edge.quote.clone();
        assert!(generic.calculation(None, &business).unwrap().is_none());
        for text in [
            "Handle 3 courses manually.",
            "Handle 2 courses manually. Allow 2 PD.",
        ] {
            generic.units[0].text = text.into();
            assert!(generic.calculation(None, &business).is_err());
        }
        let mut pending = packet.clone();
        pending.path = "another-plan.md".into();
        assert!(pending.input_grants().is_empty());
        pending.path = packet.path.clone();
        pending.sources[1].content.clear();
        assert!(pending.input_grants().is_empty());
        packet.planning_revision = Some("prior".into());
        let error = packet.calculation(None, &a).unwrap_err().to_string();
        assert!(error.contains(PEOPLE) && error.contains(PLANNING));
    }
}
