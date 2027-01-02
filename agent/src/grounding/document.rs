//! Document review. Retain explicit source inspection, derive the disposition
//! from unit findings and use the same bounds for display and authorization.
use super::*;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Contract {
    #[default]
    Original,
    DocumentV2,
    DocumentV3,
}
impl Contract {
    pub(crate) fn document(self) -> bool {
        !self.original()
    }
    pub(super) fn rows(self) -> &'static str {
        if self == Self::DocumentV3 {
            "units"
        } else {
            "assessments"
        }
    }

    pub(super) fn original(&self) -> bool {
        *self == Self::Original
    }
}
pub(crate) const STANDARD: &str = include_str!("../../resources/prompts/document-standard.md");

// Completed reviews only. Freeze effective inputs, including the tool contract
// before transport conversion. Never select a snapshot for a new submission.
#[derive(Clone, Deserialize)]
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

fn v1() -> &'static Frozen {
    static V1: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("document-v1.json")).expect("frozen v1 review contract")
    });
    &V1
}

fn v2() -> &'static Frozen {
    // v2 kept the v1 reviewer and schema verbatim. It moved all subtype
    // clauses into the selected standard and shortened the capacity instruction.
    static V2: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v2.md").into(),
        capacity_review: "Use required_range verbatim for the final unit.".into(),
        capacity: String::new(),
        packages: String::new(),
        testcase: String::new(),
        ..v1().clone()
    });
    &V2
}

pub(crate) const STANDARD_VERSION: u8 = 18;
fn v17() -> &'static Frozen {
    static V17: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v17.md").into(),
        reviewer: include_str!("../../resources/prompts/reviewer/document-v17.md").into(),
        schema: findings::v17_schema(spec()),
        ..v16().clone()
    });
    &V17
}
fn v16() -> &'static Frozen {
    static V16: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v16.md").into(),
        reviewer: include_str!("../../resources/prompts/reviewer/document-v16.md").into(),
        schema: findings::v17_schema(spec()),
        ..v15().clone()
    });
    &V16
}
fn v15() -> &'static Frozen {
    static V15: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v15.md").into(),
        reviewer: include_str!("../../resources/prompts/reviewer/document-v15.md").into(),
        schema: findings::v17_schema(spec()),
        ..v14().clone()
    });
    &V15
}
fn v14() -> &'static Frozen {
    static V14: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v14.md").into(),
        reviewer: include_str!("../../resources/prompts/reviewer/document-v14.md").into(),
        ..v13().clone()
    });
    &V14
}
fn v13() -> &'static Frozen {
    static V13: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v13.md").into(),
        reviewer: include_str!("../../resources/prompts/reviewer/document-v13.md").into(),
        schema: findings::v14_schema(spec()),
        ..v12().clone()
    });
    &V13
}
fn v12() -> &'static Frozen {
    static V12: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v12.md").into(),
        reviewer: include_str!("../../resources/prompts/reviewer/document-v12.md").into(),
        schema: findings::v12_schema(spec()),
        ..v11().clone()
    });
    &V12
}
fn v11() -> &'static Frozen {
    static V11: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v11.md").into(),
        reviewer: include_str!("../../resources/prompts/reviewer/document-v11.md").into(),
        schema: unit_schema(spec()),
        adoption: tool_text!(review.applies_decisions).into(),
        decision_citation: CURRENT.decision_citation.into(),
        ..v10().clone()
    });
    &V11
}
fn v10() -> &'static Frozen {
    static V10: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v10.md").into(),
        ..v9().clone()
    });
    &V10
}
fn v9() -> &'static Frozen {
    static V9: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v9.md").into(),
        ..v8().clone()
    });
    &V9
}
fn v8() -> &'static Frozen {
    static V8: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v8.md").into(),
        ..v7().clone()
    });
    &V8
}
fn v7() -> &'static Frozen {
    static V7: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v7.md").into(),
        ..v6().clone()
    });
    &V7
}
fn v6() -> &'static Frozen {
    static V6: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v6.md").into(),
        ..v5().clone()
    });
    &V6
}
fn v5() -> &'static Frozen {
    static V5: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v5.md").into(),
        ..v4().clone()
    });
    &V5
}
fn v4() -> &'static Frozen {
    // v4 used the same effective schema, reviewer and subtype instructions as v3.
    static V4: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v4.md").into(),
        ..v3().clone()
    });
    &V4
}

/// v6 adds new provenance routes. Existing reviewed design parents cannot
/// have used either route. Require the exact frozen selected design rules.
/// This never certifies an old packet as reviewed under the current version.
pub(crate) fn reusable_policy(version: u8, digest: &str, meta: &Value) -> bool {
    if version == STANDARD_VERSION {
        return current_standard(meta) == digest;
    }
    // v11 changes how a verdict is submitted. Verified v10 support
    // remains valid under its original rule set, including for plans.
    if version == 17 {
        return hash(standard(&v17().standard, meta).as_bytes()) == digest;
    }
    if version == 16 {
        return hash(standard(&v16().standard, meta).as_bytes()) == digest;
    }
    if version == 15 {
        return hash(standard(&v15().standard, meta).as_bytes()) == digest;
    }
    if version == 14 {
        return hash(standard(&v14().standard, meta).as_bytes()) == digest;
    }
    if version == 13 {
        return hash(standard(&v13().standard, meta).as_bytes()) == digest;
    }
    if version == 12 {
        return meta.get("calculations").is_none()
            && hash(standard(&v12().standard, meta).as_bytes()) == digest;
    }
    if version == 11 {
        return hash(standard(&v11().standard, meta).as_bytes()) == digest;
    }
    if version == 10 {
        return hash(standard(&v10().standard, meta).as_bytes()) == digest;
    }
    if matches!(meta["type"].as_str(), Some("plan" | "delivery_plan")) {
        return false;
    }
    let frozen = match version {
        4 => v4(),
        5 => v5(),
        6 => v6(),
        7 => v7(),
        8 => v8(),
        9 => v9(),
        _ => return false,
    };
    let previous = standard(&frozen.standard, meta);
    hash(previous.as_bytes()) == digest
        && (version >= 6
            || previous
                .lines()
                .skip(1)
                .eq(standard(&v5().standard, meta).lines().skip(1)))
}
pub(crate) fn current_standard(meta: &Value) -> String {
    hash(standard(STANDARD, meta).as_bytes())
}
fn v3() -> &'static Frozen {
    static V3: std::sync::LazyLock<Frozen> = std::sync::LazyLock::new(|| Frozen {
        standard: include_str!("../../resources/prompts/reviewer/document-standard-v3.md").into(),
        ..v2().clone()
    });
    &V3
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
    pub(super) fn frozen_standard(&self) -> Option<&'static Frozen> {
        match (
            self.contract,
            self.authoring_version,
            self.authoring_sha256.is_some(),
        ) {
            (Contract::DocumentV3, Some(17), _) => Some(v17()),

            (Contract::DocumentV3, Some(16), _) => Some(v16()),

            (Contract::DocumentV3, Some(15), _) => Some(v15()),
            (Contract::DocumentV3, Some(14), _) => Some(v14()),
            (Contract::DocumentV3, Some(13), _) => Some(v13()),
            (Contract::DocumentV3, Some(12), _) => Some(v12()),
            (Contract::DocumentV3, Some(11), _) => Some(v11()),
            (Contract::DocumentV2, None, true) => Some(v1()),
            (Contract::DocumentV2, Some(2), _) => Some(v2()),
            (Contract::DocumentV2, Some(3), _) => Some(v3()),
            (Contract::DocumentV2, Some(4), _) => Some(v4()),
            (Contract::DocumentV2, Some(5), _) => Some(v5()),
            (Contract::DocumentV2, Some(6), _) => Some(v6()),
            (Contract::DocumentV2, Some(7), _) => Some(v7()),
            (Contract::DocumentV2, Some(8), _) => Some(v8()),
            (Contract::DocumentV2, Some(9), _) => Some(v9()),
            (Contract::DocumentV2, Some(10), _) => Some(v10()),
            _ => None,
        }
    }

    pub(super) fn verify_standard(&self) -> Result<()> {
        let text = match (self.frozen_standard(), self.authoring_version) {
            (Some(snapshot), _) => snapshot.standard.as_str(),
            (None, None) if self.contract != Contract::DocumentV3 => return Ok(()),
            (None, Some(STANDARD_VERSION)) if self.contract == Contract::DocumentV3 => STANDARD,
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
        self.contract = Contract::DocumentV3;
        self.authoring_version = Some(STANDARD_VERSION);
        self.authoring_sha256 = Some(hash(standard(STANDARD, &meta).as_bytes()));
        Ok(())
    }
}

pub(super) fn policy(packet: &Packet) -> String {
    let m = parse_note(&packet.candidate)
        .map(|v| v.0)
        .unwrap_or_default();
    if packet.authoring_version == Some(STANDARD_VERSION) {
        return format!(
            "{}\n{}\n",
            standard(STANDARD, &m),
            include_str!("../../resources/prompts/reviewer/document.md")
        );
    }
    let frozen = packet.frozen_standard();
    if let Some(12..=17) = packet.authoring_version {
        let frozen = frozen.expect("versioned document review");
        return format!("{}\n{}\n", standard(&frozen.standard, &m), frozen.reviewer);
    }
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

// Derive the provider contract from the common locator schema. No field
// can supply an independent verdict or override another unit.
pub(super) fn unit_schema(mut spec: ToolSpec) -> ToolSpec {
    spec.description =
        "Review every unit once. Explain the support or the specific next action in reason.".into();
    let p = &mut spec.parameters;
    let mut units = p["properties"]["assessments"].take();
    units["description"] =
        json!("One status per packet unit. Only supported units may apply decisions.");
    let row = &mut units["items"];
    row["required"] = json!(["unit_id", "status", "reason", "evidence"]);
    let fields = row["properties"].as_object_mut().unwrap();
    fields.remove("classification");
    let reason = fields.remove("rationale").unwrap();
    fields.insert("reason".into(), reason);
    fields.insert("status".into(),json!({"type":"string","enum":["supported","structural","unknown","revision_required","decision_required"]}));
    p["properties"] = json!({"checked_sources":p["properties"]["checked_sources"],"units":units});
    p["required"] = json!(["checked_sources", "units"]);
    spec
}

impl Contract {
    // Only a schema-checked wire response enters here. Project once into
    // the durable vocabulary used by proof checking and receipt replay.
    pub(super) fn normalize(self, value: &mut Value) -> Result<()> {
        match self {
            Self::Original => return Ok(()),
            Self::DocumentV2 => return disposition(value),
            Self::DocumentV3 => {}
        }
        let mut units = value
            .as_object_mut()
            .unwrap()
            .remove("units")
            .context("Missing units")?;
        // Validate reasons, evidence and applications in the shared checker,
        // after decoding all coordinates. Early failure hides independent defects.
        let mut findings = Vec::new();
        for row in units.as_array_mut().context("Expected unit list")? {
            let fields = row.as_object_mut().unwrap();
            let status = fields.remove("status").context("Missing status")?;
            let reason = fields.remove("reason").context("Missing reason")?;
            let issue = matches!(
                status.as_str(),
                Some("revision_required" | "decision_required")
            );
            if issue {
                findings.push(json!({"unit_id":row["unit_id"],"action":status,"reason":reason}));
            }
            row["classification"] = if issue { json!("unsupported") } else { status };
            row["rationale"] = reason;
        }
        value["assessments"] = units;
        value["findings"] = json!(findings);
        disposition(value)
    }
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
    pub(crate) fn eligible_ranges(&self, index: usize, meta: &Value) -> Vec<[usize; 2]> {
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
            if let Some(spans) = self.extraction_ranges.get(&s.path) {
                ranges.extend(crate::source_navigation::intersect(spans, lo, hi));
            } else if s.requires_decision_span() {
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
    fn generated_packages_and_editable_holds_have_distinct_instructions() {
        let editable = standard(
            STANDARD,
            &json!({"type":"delivery_plan","advisory_only":true}),
        );
        let generated = standard(STANDARD, &json!({"type":"plan","forecast_version":1}));
        assert!(editable.contains("In editable drafts") && editable.contains("visible link"));
        assert!(!editable.contains(package_forecast::REQUEST));
        assert!(generated.contains(package_forecast::REQUEST));
        assert!(generated.contains("application renders the verified pending ledger"));
        assert!(generated.contains("No authored hold lines"));
        assert_eq!(
            hash(v3().standard.as_bytes()),
            "12a10aaa6e02a98162dc5b76ff9063d1ff86bf1ebe8207665414d92f5fc5ce31"
        );
        assert_eq!(
            hash(v2().standard.as_bytes()),
            "23b6724105d36ae4ad03c47cf59c31b4918a03d4cb59dd51a03a8bdf0dde06e4"
        );
    }

    #[test]
    fn v4_parent_rules_are_selective() {
        assert_eq!(
            hash(v4().standard.as_bytes()),
            "b2c6fd2dde3937ba6c15bee7836b68ad901f057cc0a146492d672fc982c1adc1"
        );
        for kind in ["testcase", "pbi", "requirement"] {
            let meta = json!({"type":kind});
            let prior = hash(standard(&v4().standard, &meta).as_bytes());
            assert_eq!(reusable_policy(4, &prior, &meta), kind != "testcase");
            assert!(!reusable_policy(4, "changed", &meta));
        }
    }

    #[test]
    fn v17_preserves_the_prior_scope_contract() {
        assert_eq!(
            hash(v17().standard.as_bytes()),
            "fd45cc820fae934c27cede19aa575d7f8072256d081f4c5ff200a4e00e914edd"
        );
        assert_eq!(
            hash(v17().reviewer.as_bytes()),
            "b9705cbd8091b6aea6601889135a7956101da3f1703825456c6e0bcce704d385"
        );
        assert!(
            !v17()
                .schema
                .parameters
                .to_string()
                .contains("request_quote")
        );
        assert!(
            findings::current_schema(spec())
                .parameters
                .to_string()
                .contains("request_quote")
        );
    }
    #[test]
    fn v15_keeps_the_original_premise_contract() {
        assert!(v15().schema.parameters.to_string().contains("premise_ref"));
        assert_eq!(
            hash(v15().standard.as_bytes()),
            "61d62eb32a9fe44acab89323ea493c6e7c701787f4eabb5fdb2a02b4c0ac9bd3"
        );
        assert_eq!(
            hash(v15().reviewer.as_bytes()),
            "1fa690e346de7ed8d06e456c6ab1052f87d0ce2bf2cbeae976b0f339406b9b0e"
        );
    }
    #[test]
    fn v14_keeps_its_calculation_name_contract() {
        assert_eq!(
            hash(v14().standard.as_bytes()),
            "8cf56d16b9381a5e1eebe22db5e4eb205b0cac8b824d8080d0d81478e76c323e"
        );
        assert!(!v14().schema.parameters.to_string().contains("premise_ref"));
        assert!(
            findings::current_schema(spec())
                .parameters
                .to_string()
                .contains("premise_ref")
        );
    }
    #[test]
    fn frozen_v13_preserves_scoped_objections() {
        assert_eq!(
            hash(v13().standard.as_bytes()),
            "950d9169cd5e1f8473b12b2cd907a8ffd7acf58ac68e4fdf098c90b2bd011a04"
        );
        assert!(v13().schema.parameters.to_string().contains("objection"));
        let m = json!({"type":"delivery_plan"});
        let digest = hash(standard(&v13().standard, &m).as_bytes());
        assert!(reusable_policy(13, &digest, &m));
        assert_ne!(digest, current_standard(&m));
    }
    #[test]
    fn frozen_v12_keeps_receipts_but_does_not_reuse_calculation_authority() {
        assert_eq!(
            hash(v12().standard.as_bytes()),
            "39325fdf90fb272f058a0c7c66c663ea774d287974361719e503743cb03aef94"
        );
        assert_eq!(
            hash(v12().reviewer.as_bytes()),
            "31ab0bd9e8b730725956a228ad24cc9144fcb206dab0a410c36eb59987960175"
        );
        let mut meta = json!({"type":"plan"});
        let digest = hash(standard(&v12().standard, &meta).as_bytes());
        assert!(reusable_policy(12, &digest, &meta));
        meta["calculations"] = json!([{"name":"dev"}]);
        assert!(!reusable_policy(12, &digest, &meta));
        assert!(!v12().schema.parameters.to_string().contains("objection"));
    }

    #[test]
    fn frozen_v10_retains_the_reviewed_contract() {
        assert_eq!(
            hash(v10().standard.as_bytes()),
            "d9cfdfdfe6ec35a5494f8296359bc16fb9f8b54500e01970e7a487dae1151d7b"
        );
        for kind in ["brd", "plan", "delivery_plan", "pbi"] {
            let m = json!({"type":kind});
            let digest = hash(standard(&v10().standard, &m).as_bytes());
            assert!(reusable_policy(10, &digest, &m));
            assert!(!reusable_policy(10, &current_standard(&m), &m));
        }
    }

    #[test]
    fn frozen_v9_keeps_design_receipts_but_requires_plan_reassessment() {
        assert_eq!(
            hash(v9().standard.as_bytes()),
            "667b8e080e75baf6996bb432ddec1fb6283de9089bb68a47b8a9822b48e9da82"
        );
        for kind in ["brd", "testcase", "delivery_plan", "plan"] {
            let meta = json!({"type":kind});
            let prior = hash(standard(&v9().standard, &meta).as_bytes());
            assert_ne!(prior, current_standard(&meta));
            assert_eq!(
                reusable_policy(9, &prior, &meta),
                matches!(kind, "brd" | "testcase")
            );
        }
    }

    #[test]
    fn frozen_v8_keeps_design_receipts_but_requires_plan_reassessment() {
        assert_eq!(
            hash(v8().standard.as_bytes()),
            "b6df9be4f9d00c0d7d038c4d4372d26875b9872f91f004011d8f72c3dbab8b56"
        );
        for kind in ["brd", "testcase", "delivery_plan", "plan"] {
            let meta = json!({"type":kind});
            let prior = hash(standard(&v8().standard, &meta).as_bytes());
            assert_ne!(prior, current_standard(&meta));
            assert_eq!(
                reusable_policy(8, &prior, &meta),
                matches!(kind, "brd" | "testcase")
            );
        }
    }

    #[test]
    fn frozen_v7_keeps_design_receipts_but_requires_plan_reassessment() {
        assert_eq!(
            hash(v7().standard.as_bytes()),
            "108b1d020bfc5285f8ef5ab67f1a315fc734d6f519592c16fafa768773d0f0b9"
        );
        for kind in ["brd", "testcase", "delivery_plan", "plan"] {
            let meta = json!({"type":kind});
            let prior = hash(standard(&v7().standard, &meta).as_bytes());
            assert_ne!(prior, current_standard(&meta));
            assert_eq!(
                reusable_policy(7, &prior, &meta),
                matches!(kind, "brd" | "testcase")
            );
        }
    }

    #[test]
    fn frozen_v6_keeps_design_receipts_but_requires_plan_reassessment() {
        assert_eq!(
            hash(v6().standard.as_bytes()),
            "e86e3695986f43395973ec13cbff91f3452c760e6b88cbcf777027eb5f6bef56"
        );
        for kind in ["brd", "testcase", "delivery_plan", "plan"] {
            let meta = json!({"type":kind});
            let prior = hash(standard(&v6().standard, &meta).as_bytes());
            assert_ne!(prior, current_standard(&meta));
            assert_eq!(
                reusable_policy(6, &prior, &meta),
                matches!(kind, "brd" | "testcase")
            );
        }
    }

    #[test]
    fn frozen_v5_reuses_only_the_original_design_scope() {
        assert_eq!(
            hash(v5().standard.as_bytes()),
            "8f07c6bc86bf659fbf6268dc2edbaf0ae898a663d652f5ff2ac869eca25d06ed"
        );
        for kind in ["brd", "testcase", "delivery_plan"] {
            let m = json!({"type":kind});
            let digest = hash(standard(&v5().standard, &m).as_bytes());
            assert_ne!(digest, current_standard(&m));
            assert_eq!(reusable_policy(5, &digest, &m), kind != "delivery_plan");
            assert!(!reusable_policy(5, &current_standard(&m), &m));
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
