//! Enforcement of auditable review coverage, not tests of model semantic accuracy.
use pm_agent::{
    grounding::{self, Packet, Source},
    provider::{Call, Completion},
    workspace::{hash, note},
};
use serde_json::{Value, json};

fn fixture() -> (Packet, Value) {
    let candidate = note(
        json!({"type":"brd","title":"Fixture","language":"en"}),
        "# Fixture\n\nThe process uses email.\nThe process has no automated validation.",
    )
    .unwrap();
    let content = "The process uses email. No evidence about automated validation is supplied.";
    let packet = Packet {
        contract: Default::default(),
        retained: vec![],
        authoring_sha256: None,
        authoring_version: None,
        plan_holds: vec![],
        task_request: None,
        impact_only: Default::default(),
        inherited: Vec::new(),
        reviewed_ac_lines: Default::default(),
        archive_pins: Default::default(),
        planning_revision: None,
        extraction_ranges: Default::default(),
        partial_line: None,
        resolved_answers: Default::default(),
        delivery_focused: false,
        document_language: "en".into(),
        path: "04_Requirements/BRD-TEST.md".into(),
        candidate_sha256: hash(candidate.as_bytes()),
        units: grounding::review_units(&candidate).unwrap(),
        candidate,
        sources: vec![Source {
            path: "interview.txt".into(),
            sha256: hash(content.as_bytes()),
            content: content.into(),
        }],
    };
    let review = json!({
        "decision":"needs_clarification","checked_sources":[1],
        "assessments":[
            {"unit_id":1,"classification":"structural","rationale":"Title.","evidence":[]},
            {"unit_id":2,"classification":"supported","rationale":"Explicit current workflow.","evidence":[{"source_id":1,"start_line":1,"end_line":1}]},
            {"unit_id":3,"classification":"needs_clarification","rationale":"Email does not prove absence of validation.","evidence":[{"source_id":1,"start_line":1,"end_line":1}]}
        ],
        "findings":[{"unit_id":3,"reason":"The source leaves that fact unknown."}],
        "question":"What evidence establishes whether validation exists?",
        "body":"Supply the current workflow evidence; this BRD claim remains pending."
    });
    (packet, review)
}
fn parse(packet: &Packet, value: Value) -> anyhow::Result<grounding::Review> {
    grounding::parse(
        packet,
        &Completion {
            reasoning: String::new(),
            text: String::new(),
            calls: vec![Call {
                execution_id: None,
                id: "review".into(),
                name: "submit_grounding_review".into(),
                arguments: value.to_string(),
            }],
            items: vec![],
            usage: None,
        },
    )
}

#[test]
fn review_requires_all_candidate_units_and_real_source_quotations() {
    let (packet, review) = fixture();
    assert!(parse(&packet, review.clone()).is_ok());
    for mutation in 0..7 {
        let mut changed = review.clone();
        match mutation {
            0 => {
                changed["assessments"].as_array_mut().unwrap().pop();
            }
            1 => changed["assessments"][2]["unit_id"] = json!(2),
            2 => changed["assessments"][1]["evidence"] = json!([]),
            3 => changed["assessments"][1]["evidence"][0]["quote"] = json!("Invented evidence"),
            4 => changed["assessments"][1]["evidence"][0]["source_id"] = json!(2),
            5 => changed["assessments"][1]["evidence"][0]["quote"] = json!(" "),
            _ => changed["assessments"][1]["rationale"] = json!(" "),
        }
        assert!(parse(&packet, changed).is_err(), "mutation {mutation}");
    }
}

#[test]
fn pinned_ranges_preserve_original_bytes_and_legacy_readability() {
    let (mut packet, mut review) = fixture();
    let source = "首行\r\n\r\n“中文”\n尾行\n";
    packet.sources[0].content = source.into();
    packet.sources[0].sha256 = hash(source.as_bytes());
    let span = |a, b| json!({"source_id":1,"start_line":a,"end_line":b});
    let mut run = |e: Value| {
        review["assessments"][1]["evidence"] = e;
        parse(&packet, review.clone())
    };
    let v = run(json!([span(4, 4), span(1, 3)])).unwrap();
    let ev = &v.assessments[1].evidence;
    assert_eq!(ev[0].quote, "尾行");
    assert_eq!(ev[1].quote, "首行\r\n\r\n“中文”");
    assert_eq!(ev[1].start_line, Some(1));
    assert_eq!(ev[1].end_line, Some(3));
    assert_eq!(ev[1].sha256.as_ref(), Some(&packet.sources[0].sha256));
    for valid in [
        json!([span(1, 1), span(1, 1)]),
        json!([span(3, 3), span(1, 3), span(1, 3)]),
    ] {
        assert_eq!(run(valid).unwrap().assessments[1].evidence.len(), 1);
    }
    // Wire order and partial overlaps change representation only. The open
    // finding and its requested human decision must survive without a repair.
    for (spans, lo, expected) in [
        (
            json!([span(1, 3), span(3, 4), span(1, 4)]),
            1,
            "首行\r\n\r\n“中文”\n尾行",
        ),
        (
            json!([span(1, 3), span(3, 4)]),
            1,
            "首行\r\n\r\n“中文”\n尾行",
        ),
        (json!([span(4, 3)]), 3, "“中文”\n尾行"),
    ] {
        let actual = run(spans).unwrap();
        assert!(matches!(
            actual.decision,
            grounding::Decision::NeedsClarification
        ));
        assert_eq!(actual.findings.len(), 1);
        let spans = &actual.assessments[1].evidence;
        assert_eq!(spans.len(), 1);
        assert_eq!(
            (spans[0].start_line, spans[0].end_line),
            (Some(lo), Some(4))
        );
        assert_eq!(spans[0].quote, expected);
        assert_eq!(spans[0].sha256.as_ref(), Some(&packet.sources[0].sha256));
    }
    for bad in [
        json!([span(1, 3), span(2, 2)]),
        json!([span(1, 3), span(3, 5), span(1, 4)]),
        json!(vec![span(1, 1); 17]),
        json!([span(1, 3), span(5, 3)]),
        json!([span(2, 2)]),
        json!([span(4, 5)]),
        json!([span(0, 1)]),
        json!([span(4, 0)]),
        json!([{"source_id":1,"quote":"首行"}]),
    ] {
        assert!(run(bad).is_err());
    }
    let old = json!({"path":"old.md","quote":"old text"});
    let support: grounding::Support = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(support).unwrap(), old);
    packet.sources[0].content = "甲".repeat(16001);
    review["assessments"][1]["evidence"] = json!([span(1, 1)]);
    assert!(parse(&packet, review.clone()).is_err());
    packet.sources[0].sha256 = hash(packet.sources[0].content.as_bytes());
    assert!(parse(&packet, review).is_err());
}

#[test]
fn unsupported_unit_must_match_a_finding_and_cannot_be_overridden_by_supported_decision() {
    let (packet, review) = fixture();
    let mut changed = review.clone();
    changed["decision"] = json!("supported");
    changed["findings"] = json!([]);
    changed["question"] = json!("");
    changed["body"] = json!("");
    assert!(parse(&packet, changed).is_err());
    let mut changed = review.clone();
    changed["findings"][0]["claim"] = json!("「The process uses email.」");
    assert!(parse(&packet, changed).is_err());
    let mut extra = review.clone();
    extra["findings"]
        .as_array_mut()
        .unwrap()
        .push(json!({"unit_id":2,"reason":"Unrelated finding on a supported unit."}));
    assert!(parse(&packet, extra).is_err());
    let mut changed = review;
    changed["assessments"][2]["classification"] = json!("unknown");
    assert!(parse(&packet, changed).is_err());
}

#[test]
fn inventory_keeps_nonempty_markdown_lines_without_semantic_filtering() {
    let body = "# Asserted heading\n\n- 使用者提供的規則\n| Value |\n|---|\n```rust\nlet x = 1;\n```\n<!-- a hidden claim -->";
    let text = note(json!({"type":"Reference"}), body).unwrap();
    let units = grounding::review_units(&text).unwrap();
    assert_eq!(units.len(), 8);
    assert_eq!(units[1].text, "- 使用者提供的規則");
    assert_eq!(units[7].text, "<!-- a hidden claim -->");
    assert_eq!(
        units.iter().map(|u| u.id).collect::<Vec<_>>(),
        (1..=8).collect::<Vec<_>>()
    );
    let oversized = note(json!({"type":"Reference"}), &"Claim\n".repeat(257)).unwrap();
    assert!(grounding::review_units(&oversized).is_err());
    assert!(grounding::review_units(&note(json!({"type":"Reference"}), "").unwrap()).is_err());
}

#[test]
fn historical_reviews_remain_readable_but_cannot_satisfy_current_review_contract() {
    let (packet, mut review) = fixture();
    review["findings"][0]
        .as_object_mut()
        .unwrap()
        .remove("unit_id");
    review["findings"][0]["claim"] = json!(packet.units[2].text);
    review.as_object_mut().unwrap().remove("assessments");
    review["checked_sources"] = json!(["interview.txt"]);
    let old_review: grounding::Review = serde_json::from_value(review.clone()).unwrap();
    assert!(old_review.assessments.is_empty());
    assert!(parse(&packet, review).is_err());
    let mut old_packet = serde_json::to_value(&packet).unwrap();
    old_packet.as_object_mut().unwrap().remove("units");
    let old_packet: Packet = serde_json::from_value(old_packet).unwrap();
    assert_ne!(
        old_packet.fingerprint().unwrap(),
        packet.fingerprint().unwrap()
    );
    assert!(parse(&old_packet, fixture().1).is_err());
}

#[test]
fn focus_change_invalidates_prior_review_and_never_accepts_unsupported_claims() {
    let (mut packet, mut review) = fixture();
    let full = packet.fingerprint().unwrap();
    packet.delivery_focused = true;
    assert_ne!(full, packet.fingerprint().unwrap());
    assert!(parse(&packet, review.clone()).is_err());
    review["decision_impact"] = json!("decision");
    assert!(matches!(
        parse(&packet, review.clone()).unwrap().decision,
        grounding::Decision::NeedsClarification
    ));
    review["decision_impact"] = json!("incidental_management");
    let result = parse(&packet, review).unwrap();
    assert!(matches!(result.decision, grounding::Decision::ReviseDraft));
    assert!(!result.findings.is_empty() && result.question.is_empty());
}

#[test]
fn mixed_focused_findings_preserve_refund_decision_in_either_order() {
    let (mut packet, mut review) = fixture();
    packet.delivery_focused = true;
    packet.candidate = note(
        json!({"type":"brd"}),
        "# Fixture\nKPI owner is Pat.\nStaff can authorize refunds.",
    )
    .unwrap();
    packet.units = grounding::review_units(&packet.candidate).unwrap();
    packet.candidate_sha256 = hash(packet.candidate.as_bytes());
    review["assessments"][1]["classification"] = json!("needs_clarification");
    review["findings"] = json!([
        {"unit_id":2,"reason":"No evidence of ownership.","decision_impact":"incidental_management"},
        {"unit_id":3,"reason":"The authorization rule affects the system.","decision_impact":"decision","question":"Who may authorize a refund?"}
    ]);
    review["decision_impact"] = json!("incidental_management");
    review["question"] = json!("Who owns the KPI?");
    let mut incomplete = review.clone();
    incomplete["findings"][1]
        .as_object_mut()
        .unwrap()
        .remove("decision_impact");
    assert!(parse(&packet, incomplete).is_err());
    let mut incidental = review.clone();
    incidental["findings"][1]["decision_impact"] = json!("incidental_management");
    incidental["findings"][1]
        .as_object_mut()
        .unwrap()
        .remove("question");
    let revision = parse(&packet, incidental).unwrap();
    assert!(matches!(
        revision.decision,
        grounding::Decision::ReviseDraft
    ));
    assert!(revision.question.is_empty());
    for _ in 0..2 {
        let parsed = parse(&packet, review.clone()).unwrap();
        assert!(matches!(
            parsed.decision,
            grounding::Decision::NeedsClarification
        ));
        assert_eq!(parsed.question, "Who may authorize a refund?");
        assert_eq!(parsed.decision_impact.as_deref(), Some("decision"));
        assert_eq!(parsed.findings.len(), 2);
        review["findings"].as_array_mut().unwrap().reverse();
    }
}

#[test]
fn identical_candidate_lines_require_separate_bindings_and_old_claims_are_read_only() {
    let (mut packet, mut review) = fixture();
    let line = packet.units[2].text.clone();
    packet.candidate.push_str(&format!("\n{line}\n"));
    packet.units = grounding::review_units(&packet.candidate).unwrap();
    packet.candidate_sha256 = hash(packet.candidate.as_bytes());
    let mut assessment = review["assessments"][2].clone();
    assessment["unit_id"] = json!(4);
    review["assessments"]
        .as_array_mut()
        .unwrap()
        .push(assessment);
    assert!(parse(&packet, review.clone()).is_err());
    review["findings"][0]["question"] = json!("What evidence establishes the validation policy?");
    let mut finding = review["findings"][0].clone();
    finding["unit_id"] = json!(4);
    review["findings"]
        .as_array_mut()
        .unwrap()
        .push(finding.clone());
    review["findings"].as_array_mut().unwrap().push(finding);
    let parsed = parse(&packet, review.clone()).unwrap();
    assert_eq!(
        parsed
            .findings
            .iter()
            .map(|f| f.unit_id)
            .collect::<Vec<_>>(),
        [Some(3), Some(4), Some(4)]
    );
    assert!(parsed.findings.iter().all(|f| f.claim == line));
    let mut stored = serde_json::to_value(parsed).unwrap();
    for f in stored["findings"].as_array_mut().unwrap() {
        f.as_object_mut().unwrap().remove("unit_id");
    }
    assert!(serde_json::from_value::<grounding::Review>(stored.clone()).is_ok());
    assert!(parse(&packet, stored).is_err());
    for id in [Value::Null, json!(2), json!(200)] {
        let mut wrong = review.clone();
        wrong["findings"][0]["unit_id"] = id;
        assert!(parse(&packet, wrong).is_err());
    }
}

#[test]
fn explicit_unknown_requires_no_finding_while_invented_fact_classified_unresolved_does() {
    let (mut packet, mut review) = fixture();
    packet
        .candidate
        .push_str("\nWhether any other checks exist is unknown.\n");
    packet.units = grounding::review_units(&packet.candidate).unwrap();
    packet.candidate_sha256 = hash(packet.candidate.as_bytes());
    review["assessments"].as_array_mut().unwrap().push(json!({"unit_id":4,"classification":"unknown","rationale":"No assertion of presence or absence.","evidence":[]}));
    assert!(parse(&packet, review.clone()).is_ok());
    review["findings"][0]["unit_id"] = json!(4);
    assert!(parse(&packet, review).is_err());
}

#[test]
fn source_ids_are_packet_local_and_never_replace_quote_validation() {
    let (mut packet, mut review) = fixture();
    let mut other = packet.sources[0].clone();
    other.path = "other.txt".into();
    packet.sources.push(other);
    review["checked_sources"] = json!([2, 1]);
    review["assessments"][1]["evidence"][0]["source_id"] = json!(2);
    review["assessments"][1]["evidence"] = json!([{"source_id":2,"start_line":1,"end_line":1},{"source_id":1,"start_line":1,"end_line":1},{"source_id":2,"start_line":1,"end_line":1}]);
    let parsed = parse(&packet, review.clone()).unwrap();
    assert_eq!(parsed.assessments[1].evidence.len(), 2);
    assert_eq!(parsed.assessments[1].evidence[1].path, "interview.txt");
    assert_eq!(parsed.checked_sources, ["other.txt", "interview.txt"]);
    assert_eq!(parsed.assessments[1].evidence[0].path, "other.txt");
    for ids in [
        json!([1]),
        json!([1, 1, 2]),
        json!([2, 3]),
        json!([]),
        json!(["other.txt", "interview.txt"]),
    ] {
        let mut bad = review.clone();
        bad["checked_sources"] = ids;
        assert!(parse(&packet, bad).is_err());
    }
    packet.sources[1].content = String::new();
    packet.sources[1].sha256 = hash(packet.sources[1].content.as_bytes());
    assert!(
        parse(&packet, review.clone())
            .unwrap_err()
            .to_string()
            .contains("Invalid source")
    );
    review["assessments"][1]["evidence"][0] =
        json!({"path":"interview.txt","quote":"The process uses email."});
    assert!(parse(&packet, review).is_err());
}

#[test]
fn reviewer_example_and_decision_impact_match_the_packet_contract() {
    let (mut packet, mut review) = fixture();
    let source = "Interview\nThe process uses email.";
    packet.sources[0].content = source.into();
    packet.sources[0].sha256 = hash(source.as_bytes());
    let policy = packet.policy();
    let start = policy.find("{\"source_id\"").unwrap();
    let example: Value = serde_json::Deserializer::from_str(&policy[start..])
        .into_iter()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(example, json!({"source_id":1,"start_line":2,"end_line":2}));
    assert!(policy.contains("1 ≤ start_line ≤ end_line ≤ source line_count"));
    review["assessments"][1]["evidence"] = json!([example]);
    review["assessments"][2]["evidence"] = json!([]);
    review["findings"][0] = json!({"unit_id":3,"decision_impact":"wording","reason":"Remove the unverified absence claim. Email remains independently supported."});
    review["decision"] = json!("revise_draft");
    review["question"] = json!("");
    review["body"] = json!("");
    for focused in [false, true] {
        packet.delivery_focused = focused;
        let schema = packet.spec().parameters;
        assert_eq!(
            schema["properties"].get("decision_impact").is_some(),
            focused
        );
        let correction = parse(&packet, review.clone()).unwrap();
        assert!(matches!(
            correction.decision,
            grounding::Decision::ReviseDraft
        ));
        assert_eq!(
            correction.assessments[1].evidence[0].quote,
            "The process uses email."
        );
        let mut wrong = review.clone();
        wrong["decision"] = json!("needs_clarification");
        wrong["question"] = json!("Which validation exists?");
        wrong["body"] = json!("Incidental implementation detail.");
        assert!(parse(&packet, wrong).is_err());
    }
}

#[test]
fn review_ranges_use_the_selected_sources_own_line_count() {
    let (mut packet, mut review) = fixture();
    let source = &mut packet.sources[0];
    source.content = "Interview\n\nThe process uses email.".into();
    source.sha256 = hash(source.content.as_bytes());
    let mut longer = source.clone();
    longer.path = "other.txt".into();
    longer.content.push_str("\nMore\nMore");
    longer.sha256 = hash(longer.content.as_bytes());
    packet.sources.push(longer);
    review["checked_sources"] = json!([1, 2]);
    for (start, end) in [(5, 3), (3, 5), (3, 3)] {
        review["assessments"][1]["evidence"] =
            json!([{"source_id":1,"start_line":start,"end_line":end}]);
        pm_agent::tools::validate_arguments(&packet.spec().parameters, &review).unwrap();
        let result = parse(&packet, review.clone());
        if start == end {
            assert_eq!(
                result.unwrap().assessments[1].evidence[0].quote,
                "The process uses email."
            );
        } else {
            assert!(result.is_err());
        }
    }
}
