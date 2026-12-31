//! Document review v2. Retain explicit source inspection, derive the disposition
//! from unit findings and use the same bounds for display and authorization.
use super::*;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Contract {
    #[default]
    Original,
    DocumentV2,
}
impl Contract {
    pub(super) fn original(&self) -> bool {
        *self == Self::Original
    }
}
pub(crate) const STANDARD: &str = include_str!("../../resources/prompts/document-standard.md");

// Exact completed v1 inputs, including the pre-transport tool contract.
// Only historical verification calls this. New reviews always bind v2.
#[derive(Deserialize)]
pub(super) struct Frozen {
    standard: String,
    reviewer: String,
    capacity: String,
    packages: String,
    testcase: String,
    pub(super) schema: ToolSpec,
    pub(super) adoption: String,
    pub(super) decision_citation: String,
    pub(super) capacity_review: String,
}

pub(super) fn v1() -> &'static Frozen {
    static V1: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("document-v1.json")).expect("frozen v1 review contract")
    });
    &V1
}

fn standard(text: &str, meta: &Value) -> String {
    let kind = match meta["type"].as_str() {
        Some("delivery_plan") => "plan",
        Some(kind) => kind,
        None => "",
    };
    text.lines()
        .filter(
            |line| match line.strip_prefix("- ").and_then(|s| s.split_once(':')) {
                Some((key @ ("capacity_source" | "forecast_version"), _)) => {
                    meta.get(key).is_some()
                }
                Some((target, _)) => target == kind,
                None => true,
            },
        )
        .collect::<Vec<_>>()
        .join("\n")
}

impl Packet {
    pub(super) fn frozen_standard(&self) -> bool {
        self.contract == Contract::DocumentV2
            && self.authoring_version.is_none()
            && self.authoring_sha256.is_some()
    }

    pub(super) fn verify_standard(&self) -> Result<()> {
        let text = match self.authoring_version {
            None if self.authoring_sha256.is_none() => return Ok(()),
            None => v1().standard.as_str(),
            Some(2) => STANDARD,
            _ => anyhow::bail!("Unknown Document Authoring Standard"),
        };
        let (meta, _) = parse_note(&self.candidate)?;
        ensure!(
            self.authoring_sha256 == Some(hash(standard(text, &meta).as_bytes())),
            "Document Authoring Standard changed. Resubmit for current review."
        );
        Ok(())
    }

    pub(crate) fn bind_standard(&mut self) -> Result<()> {
        let (meta, _) = parse_note(&self.candidate)?;
        self.contract = Contract::DocumentV2;
        self.authoring_version = Some(2);
        self.authoring_sha256 = Some(hash(standard(STANDARD, &meta).as_bytes()));
        Ok(())
    }
}

pub(super) fn policy(packet: &Packet) -> String {
    let m = parse_note(&packet.candidate)
        .map(|v| v.0)
        .unwrap_or_default();
    if packet.authoring_version.is_some() {
        return format!(
            "{}\n{}\n",
            standard(STANDARD, &m),
            include_str!("../../resources/prompts/reviewer/document.md")
        );
    }
    let frozen = packet.frozen_standard().then(v1);
    let mut p = match frozen {
        Some(f) => format!("{}\n{}\n", standard(&f.standard, &m), f.reviewer),
        None => include_str!("../../resources/prompts/reviewer/document-v2-original.md").to_owned(),
    };
    if m["type"] == "testcase" {
        p.push_str(frozen.map_or("\nVerify each covers_ac against the owning PBI criterion and mapped requirement. For provisional cases use only reviewed_ac_lines for derived observations and cite the exact declaration. Check before and after states and audit history separately. Equal totals can hide changes.", |f| f.testcase.as_str()));
    }
    if m.get("forecast_version").is_some() {
        p.push_str(frozen.map_or(CURRENT.packages, |f| f.packages.as_str()));
    }
    if m.get("capacity_source").is_some() {
        p.push_str(frozen.map_or(CURRENT.capacity, |f| f.capacity.as_str()));
    }
    p
}

pub(super) fn schema(mut spec: ToolSpec) -> ToolSpec {
    spec.description =
        "Assess all units and identify each unsupported claim by unit and required action.".into();
    let p = &mut spec.parameters;
    p["required"] = json!(["checked_sources", "assessments", "findings"]);
    p["properties"]
        .as_object_mut()
        .unwrap()
        .retain(|k, _| matches!(k.as_str(), "checked_sources" | "assessments" | "findings"));
    let a = &mut p["properties"]["assessments"];
    a["description"] = json!("Assess every unit once against eligible source ranges.");
    a["items"]["properties"]["classification"]["enum"] =
        json!(["supported", "unknown", "structural", "unsupported"]);
    p["properties"]["findings"]["items"] = json!({"type":"object","additionalProperties":false,"required":["unit_id","action","reason"],"properties":{
        "unit_id":{"type":"integer","minimum":1,"maximum":256},
        "action":{"type":"string","enum":["revision_required","decision_required"]},
        "reason":{"type":"string","minLength":1,"maxLength":3000}
    }});
    spec
}

// The internal checked review retains the same durable vocabulary. No
// user-facing question, answer or authorization is produced by this adapter.
pub(super) fn disposition(value: &mut Value) -> Result<()> {
    let mut decision = false;
    let findings = value["findings"]
        .as_array_mut()
        .context("Missing findings")?;
    for f in findings.iter_mut() {
        let action = f
            .as_object_mut()
            .unwrap()
            .remove("action")
            .context("Missing action")?;
        if action == "decision_required" {
            f["decision_impact"] = json!("decision");
            decision = true;
        } else {
            ensure!(action == "revision_required", "Invalid repair action");
            f["decision_impact"] = json!("wording");
        }
    }
    let empty = findings.is_empty();
    for r in value["assessments"]
        .as_array_mut()
        .context("Missing assessments")?
    {
        if r["classification"] == "unsupported" {
            r["classification"] = json!("needs_clarification");
        }
    }
    value["decision"] = json!(if decision {
        "needs_clarification"
    } else if empty {
        "supported"
    } else {
        "revise_draft"
    });
    value["body"] = json!("");
    value["question"] = json!("");
    Ok(())
}

impl Packet {
    pub(super) fn eligible_ranges(&self, index: usize, meta: &Value) -> Vec<[usize; 2]> {
        let s = &self.sources[index];
        let mut ranges = BTreeSet::new();
        for pin in meta["evidence_ranges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["path"] == s.path && r["sha256"] == s.sha256)
        {
            let (Some(lo), Some(hi)) = (pin["start_line"].as_u64(), pin["end_line"].as_u64())
            else {
                continue;
            };
            let (lo, hi) = (lo as usize, hi as usize);
            if lo == 0 || lo > hi || hi > s.content.lines().count() {
                continue;
            }
            if s.requires_decision_span() {
                for body in self
                    .decision_bodies()
                    .into_iter()
                    .filter(|d| d.source_id == index + 1)
                {
                    let range = [lo.max(body.start_line), hi.min(body.end_line)];
                    if range[0] <= range[1] {
                        ranges.insert(range);
                    }
                }
            } else {
                ranges.insert([lo, hi]);
            }
        }
        ranges.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_clauses_follow_candidate_inputs() {
        for meta in [
            json!({"type":"brd"}),
            json!({"type":"testcase"}),
            json!({"type":"delivery_plan","capacity_source":"asset"}),
            json!({"type":"plan","forecast_version":1}),
        ] {
            let selected = standard(STANDARD, &meta);
            for key in ["capacity_source", "forecast_version"] {
                assert_eq!(
                    selected.contains(&format!("- {key}:")),
                    meta.get(key).is_some()
                );
            }
            assert_eq!(
                selected.contains("reviewed_ac_lines"),
                meta["type"] == "testcase"
            );
            assert_eq!(
                selected.contains("- plan:"),
                matches!(meta["type"].as_str(), Some("delivery_plan" | "plan"))
            );
            assert!(
                selected
                    .lines()
                    .all(|l| STANDARD.lines().any(|line| l == line))
            );
        }
    }

    #[test]
    fn completed_standard_v1_is_immutable() {
        assert_eq!(
            hash(include_bytes!("document-v1.json")),
            "d67810ffc3829a395021537ff9a4aa31fd435fefb2b2c55b1ff4c0831faac6ee"
        );
        assert!(v1().standard.starts_with("Document Authoring Standard v1"));
        assert_eq!(v1().schema.name, "submit_grounding_review");
    }
}
