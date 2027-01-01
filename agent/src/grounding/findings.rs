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
pub(super) fn normalize_reasons(packet: &Packet, value: &mut Value) -> Result<()> {
    let mut reasons = vec![];
    for u in value["units"].as_array_mut().context("Expected units")? {
        if issue(u) {
            located(u)?;
            let reason = u["reason"].take();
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
            Some(rows.iter().filter(|row|issue(row)&&located(row).is_ok()).filter_map(|row|{
                let id=row["unit_id"].as_u64()? as usize;
                (packet.units.iter().any(|u|u.id==id) && calculations::generated(&m,id).is_none()
                 && rows.iter().filter(|u|u["unit_id"]==id).count()==1).then(||json!({"unit_id":id,"rule":row["reason"]["rule"],"rationale":row["reason"]["rationale"],"correction":row["reason"]["correction"]}))
            }).take(8).collect())
        };
        parse().unwrap_or_default()
    }
}
