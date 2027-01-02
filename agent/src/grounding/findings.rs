//! A malformed overall response can offer a located suggestion, never a verdict.
use super::*;
const RULES: &[&str] = &[
    "evidence",
    "scope",
    "authority",
    "traceability",
    "uncertainty",
    "contradiction",
    "applicability",
];
pub(super) fn current_schema(spec: ToolSpec) -> ToolSpec {
    let mut s = v17_schema(spec);
    let variants = s.parameters["properties"]["units"]["items"]["properties"]["reason"]["anyOf"]
        .as_array_mut()
        .unwrap();
    let anchored = variants[1..]
        .iter()
        .cloned()
        .map(|mut anchored| {
            anchored["properties"]["request_quote"] =
                json!({"type":"string","minLength":1,"maxLength":1400});
            anchored["required"]
                .as_array_mut()
                .unwrap()
                .push(json!("request_quote"));
            anchored
        })
        .collect::<Vec<_>>();
    variants.extend(anchored);
    s
}

pub(super) fn v17_schema(spec: ToolSpec) -> ToolSpec {
    let mut spec = v14_schema(spec);
    let obj = &mut spec.parameters["properties"]["units"]["items"]["properties"]["reason"]["anyOf"]
        [2]["properties"]["objection"];
    obj["required"][0] = json!("premise_ref");
    obj["properties"]
        .as_object_mut()
        .unwrap()
        .remove("calculation");
    obj["properties"]["premise_ref"] = json!({"type":"string","pattern":"^P[0-9a-f]{24}$"});
    spec
}
pub(super) fn v14_schema(spec: ToolSpec) -> ToolSpec {
    let mut spec = v12_schema(spec);
    let variants = spec.parameters["properties"]["units"]["items"]["properties"]["reason"]["anyOf"]
        .as_array_mut()
        .unwrap();
    let mut scoped = variants[1].clone();
    let quote = json!({"type":"string","minLength":1,"maxLength":1400});
    let index = json!({"type":"integer","minimum":1});
    scoped["required"]
        .as_array_mut()
        .unwrap()
        .push(json!("objection"));
    scoped["properties"]["objection"] = json!({"type":"object","additionalProperties":false,"required":["calculation","subject","premise","source_id","line","quote"],"properties":{
        "calculation":quote,"subject":{"type":"string","enum":["role","period","source_scope","missing_condition"]},
        "premise":quote,"source_id":index,"line":index,"quote":quote}});
    variants.push(scoped);
    spec
}

pub(super) fn v12_schema(spec: ToolSpec) -> ToolSpec {
    let mut spec = document::unit_schema(spec);
    let reason = &mut spec.parameters["properties"]["units"]["items"]["properties"]["reason"];
    let text = json!({"type":"string","minLength":1,"maxLength":1400});
    *reason = json!({"anyOf":[reason.clone(),{"type":"object","additionalProperties":false,
        "required":["rule","rationale","correction"],"properties":{"rule":{"type":"string","enum":RULES},"rationale":text,"correction":text}}]});
    spec
}
fn issue(row: &Value) -> bool {
    matches!(
        row["status"].as_str(),
        Some("revision_required" | "decision_required")
    )
}
fn located(row: &Value) -> Result<()> {
    let v = &row["reason"];
    ensure!(
        v["rule"].as_str().is_some_and(|s| RULES.contains(&s))
            && ["rationale", "correction"].iter().all(|k| v[k]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 1400)),
        "Unit {} needs a shared rule, specific rationale and actionable correction",
        row["unit_id"]
    );
    Ok(())
}
// A finding can contest the use of an input, not arithmetic. Require
// exact passages on both sides. Semantic disagreement stays with the reviewer.
fn check_objection(packet: &Packet, row: &Value) -> Result<()> {
    if !matches!(
        packet.authoring_version,
        Some(13 | 14 | 15 | 16 | 17 | STANDARD_VERSION)
    ) {
        return Ok(());
    }
    let id = row["unit_id"].as_u64().context("Missing scope unit")? as usize;
    let m = parse_note(&packet.candidate)?.0;
    let reason = &row["reason"];
    let current = matches!(
        packet.authoring_version,
        Some(15 | 16 | 17 | STANDARD_VERSION)
    );
    let binding = calculations::bindings(packet, &m)?;
    let anchor = binding.get(&id);
    let proof = if current {
        anchor.map(|b| &m["calculation_proofs"][&b.calculation])
    } else {
        calculations::generated(&m, id.saturating_add(1))
    };
    let Some(proof) = proof else {
        ensure!(
            reason.get("objection").is_none(),
            "Unit {id} is not a calculation premise"
        );
        return Ok(());
    };
    let obj = &reason["objection"];
    let def = &proof["definition"];
    ensure!(
        if current {
            anchor.is_some_and(|a| obj["premise_ref"] == a.premise_ref)
        } else {
            obj["calculation"] == def["name"]
        },
        "Unit {id} requires an objection tied to calculation {} and a pinned premise",
        def["name"]
    );
    let claim = packet
        .units
        .iter()
        .find(|u| u.id == id)
        .context("Unknown premise unit")?;
    let passage = |key| -> Result<&str> {
        let text = tools::string(obj, key)?;
        ensure!(
            text.chars().any(char::is_alphanumeric),
            "Expected a substantive {key} excerpt"
        );
        Ok(text)
    };
    ensure!(
        claim.text.contains(passage("premise")?),
        "Objection must quote the authored premise in unit {id}"
    );
    let i = obj["source_id"]
        .as_u64()
        .and_then(|n| n.checked_sub(1))
        .context("Invalid objection source")? as usize;
    let src = packet.sources.get(i).context("Unknown objection source")?;
    let line = obj["line"].as_u64().context("Invalid objection line")? as usize;
    let quote = passage("quote")?;
    ensure!(
        calculations::input_line(proof, &src.path, line, current)
            && packet
                .eligible_ranges(i, &m)
                .iter()
                .any(|[lo, hi]| *lo <= line && line <= *hi)
            && src
                .content
                .lines()
                .nth(line.saturating_sub(1))
                .is_some_and(|s| s.contains(quote)),
        "Unit {id} must identify a conflicting or missing condition in an eligible calculation input at {}:{line}",
        src.path
    );
    Ok(())
}

// A decision is material to a specific candidate unit. Verify the locator,
// never infer the semantic relationship from the presence of a source.
fn scope_anchor(p: &Packet, row: &Value) -> Result<Option<Value>> {
    if p.authoring_version != Some(STANDARD_VERSION) {
        return Ok(None);
    }
    let id = row["unit_id"].as_u64().context("Missing unit")? as usize;
    let decision = row["status"] == "decision_required";
    if let Some(q) = row["reason"].get("request_quote") {
        let quote = q.as_str().unwrap_or_default();
        ensure!(
            decision
                && !quote.trim().is_empty()
                && p.task_request.as_ref().is_some_and(|t| t.contains(quote)),
            "Unit {id} must quote the current task exactly for decision_required"
        );
        return Ok(Some(json!({"request_quote":quote})));
    }
    if !decision {
        return Ok(None);
    }
    let meta = parse_note(&p.candidate)?.0;
    for e in row["evidence"].as_array().into_iter().flatten() {
        if let Some(anchor) = eligibility::decision_anchor(p, &meta, id, e) {
            return Ok(Some(anchor));
        }
    }
    anyhow::bail!(
        "Unit {id}: locate the required choice in an eligible original or inherited obligation or quote the task request. Use revision_required for a correctable claim."
    )
}

pub(super) fn normalize_reasons(packet: &Packet, value: &mut Value) -> Result<()> {
    let mut reasons = vec![];
    for u in value["units"].as_array_mut().context("Expected units")? {
        if issue(u) {
            located(u)?;
            check_objection(packet, u)?;
            let anchor = scope_anchor(packet, u)?;
            let mut reason = u["reason"].take();
            if let Some(anchor) = anchor {
                reason["scope_anchor"] = anchor;
            }
            u["reason"] = reason["rationale"].clone();
            reasons.push(reason);
        } else {
            ensure!(
                u["reason"].is_string(),
                "Only blocking units take structured reasons"
            );
        }
    }
    packet.contract.normalize(value)?;
    for (f, r) in value["findings"]
        .as_array_mut()
        .context("Missing findings")?
        .iter_mut()
        .zip(reasons)
    {
        if let Some(anchor) = r.get("scope_anchor") {
            f["scope_anchor"] = anchor.clone();
        }
        if let Some(obj) = r.get("objection") {
            f["objection"] = obj.clone();
        }
        f["rule"] = r["rule"].clone();
        f["correction"] = r["correction"].clone();
    }
    Ok(())
}

impl Observation {
    pub(crate) fn located_suggestions(&self) -> Vec<Value> {
        let parse = || -> Option<Vec<Value>> {
            let calls = self.saved_calls().ok()?;
            let [call] = calls.as_slice() else {
                return None;
            };
            if call.name != spec().name {
                return None;
            }
            let packet = &self.packet;
            let m = parse_note(&packet.candidate).ok()?.0;
            let data = packet.contract.arguments(&call.arguments).ok()?;
            let rows = data["units"].as_array()?;
            if rows.len() > 256 {
                return None;
            }
            Some(rows.iter().filter(|row|issue(row)&&located(row).is_ok()&&check_objection(packet,row).is_ok()&&scope_anchor(packet,row).is_ok()).filter_map(|row|{
                let id=row["unit_id"].as_u64()? as usize;
                (packet.units.iter().any(|u|u.id==id) && calculations::generated(&m,id).is_none()
                 && rows.iter().filter(|u|u["unit_id"]==id).count()==1).then(||json!({"unit_id":id,"rule":row["reason"]["rule"],"rationale":row["reason"]["rationale"],"correction":row["reason"]["correction"]}))
            }).take(8).collect())
        };
        parse().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_choice_can_be_located_in_the_request_but_not_in_a_suggested_extension() {
        let candidate = "---\ntype: prd\n---\nRetain the service response.";
        let mut p:Packet=serde_json::from_value(json!({"authoring_version":STANDARD_VERSION,"document_language":"en","path":"prd.md",
            "task_request":"Specify retry limits for network timeouts.",
            "candidate":candidate,"candidate_sha256":hash(candidate.as_bytes()),"units":review_units(candidate).unwrap(),"sources":[]})).unwrap();
        let mut row = json!({"unit_id":1,"status":"decision_required","reason":{"request_quote":"retry limits for network timeouts"},"evidence":[]});
        assert_eq!(
            scope_anchor(&p, &row).unwrap().unwrap()["request_quote"],
            row["reason"]["request_quote"]
        );
        row["reason"]["request_quote"] = json!("batch processing");
        assert!(scope_anchor(&p, &row).is_err());
        row["reason"]
            .as_object_mut()
            .unwrap()
            .remove("request_quote");
        assert!(scope_anchor(&p, &row).is_err());
        p.authoring_version = Some(17);
        assert!(scope_anchor(&p, &row).unwrap().is_none());
    }
    #[test]
    fn blocking_a_scope_requires_two_real_locations() {
        let candidate = "---\ntype: plan\nevidence_ranges: [{path: original, sha256: h, start_line: 2, end_line: 2}]\ncalculation_proofs: {dev: {unit_id: 2, rendered: computed, definition: {name: dev, source: original, line: 2}}}\n---\ndev for all sites\ncomputed";
        let p:Packet=serde_json::from_value(json!({"authoring_version":STANDARD_VERSION,"document_language":"en","path":"plan.md",
            "candidate":candidate,"candidate_sha256":hash(candidate.as_bytes()),"units":review_units(candidate).unwrap(),
            "sources":[{"path":"original","sha256":"h","content":"Internal\nPilot site only"}]})).unwrap();
        let key = calculations::bindings(&p, &parse_note(candidate).unwrap().0).unwrap()[&1]
            .premise_ref
            .clone();
        let mut row = json!({"unit_id":1,"status":"revision_required","reason":{"rule":"applicability","rationale":"Recompute the arithmetic.","correction":"Recalculate capacity."}});
        assert!(check_objection(&p, &row).is_err());
        row["reason"] = json!({"rule":"scope","rationale":"Only the pilot is budgeted.","correction":"Limit demand to the pilot.",
            "objection":{"premise_ref":key,"subject":"source_scope","premise":"all sites","source_id":1,"line":2,"quote":"Pilot site only"}});
        check_objection(&p, &row).unwrap();
        for (field, bad) in [
            ("line", json!(1)),
            ("source_id", json!(2)),
            ("premise", json!("computed")),
            ("quote", json!("Not in source")),
            ("premise_ref", json!("other")),
        ] {
            let mut forged = row.clone();
            forged["reason"]["objection"][field] = bad;
            assert!(check_objection(&p, &forged).is_err(), "{field}");
        }
    }
}
