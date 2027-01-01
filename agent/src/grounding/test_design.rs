//! Current derived designs bind reviewed declarations. The historical
//! interpreter below retains the closed observation grammar for replay.
use super::*;
mod intent;
use intent::Criterion;

/// A wholly inherited test must substantiate every mapped declaration.
/// Original-backed designs retain independent per-unit quotation checks.
/// The Reviewer assesses whether the steps faithfully exercise the AC.
pub(super) fn check_coverage(
    packet: &Packet,
    meta: &Value,
    assessments: &[Assessment],
) -> Result<()> {
    let Some(ids) = meta["covers_ac"].as_array().filter(|v| !v.is_empty()) else {
        return Ok(());
    };
    let mut credited = BTreeSet::new();
    for a in assessments
        .iter()
        .filter(|a| matches!(a.classification, Classification::Supported))
    {
        for e in &a.evidence {
            if crate::claims::primary(&e.path) && packet.independent_quote(e, false) {
                return Ok(());
            }
            if let (Some(lo), Some(hi), Some(lines)) = (
                e.start_line,
                e.end_line,
                packet.reviewed_ac_lines.get(&e.path),
            ) && crate::claims::eligible(packet, a.unit_id, e)
            {
                credited.extend(
                    lines
                        .iter()
                        .filter(|n| (lo..=hi).contains(*n))
                        .map(|n| (&e.path, *n)),
                );
            }
        }
    }
    ensure!(
        credited.len() == ids.len(),
        "Cite the exact reviewed declaration for each covered AC or supply original evidence"
    );
    Ok(())
}

pub(super) fn eligible(
    packet: &Packet,
    e: &Support,
    decision: &Decision,
    policy: Interpretation,
) -> bool {
    if policy == Interpretation::CompletedBeforeAc {
        return false;
    }
    let (Some(lo), Some(hi)) = (e.start_line, e.end_line) else {
        return false;
    };
    let Some(lines) = packet.reviewed_ac_lines.get(&e.path) else {
        // A mapped requirement passage may explain a wording revision.
        // This is feedback only. It cannot authorize even one saved unit.
        return policy == Interpretation::Current
            && matches!(decision, Decision::ReviseDraft)
            && packet.sources.iter().any(|s| {
                s.path == e.path
                    && parse_note(&s.content).is_ok_and(|(m, _)| m["type"] == "requirement")
                    && packet.sources.iter().any(|owner| {
                        packet.reviewed_ac_lines.contains_key(&owner.path)
                            && parse_note(&owner.content).is_ok_and(|(meta, _)| {
                                meta["sources"].as_array().is_some_and(|pins| {
                                    pins.iter().any(|pin| {
                                        pin["resource"] == s.path && pin["sha256"] == s.sha256
                                    })
                                })
                            })
                    })
            });
    };
    (lo..=hi).all(|n| lines.contains(&n))
}

fn binding<'a>(packet: &'a Packet, e: &'a Support) -> Option<Criterion<'a>> {
    if e.start_line != e.end_line
        || !eligible(packet, e, &Decision::Supported, Interpretation::Current)
    {
        return None;
    }
    let source = packet
        .sources
        .iter()
        .find(|s| s.path == e.path && Some(&s.sha256) == e.sha256.as_ref())?;
    let line = source.content.lines().nth(e.start_line?.checked_sub(1)?)?;
    if line != e.quote {
        return None;
    }
    Criterion::new(&source.content, line)
}

// Never infer an action from a raw mention, even a verbatim sentence.
// Preserve all qualifications by requiring the entire adjudicated body.
fn decision(packet: &Packet, meta: &Value, a: &Assessment, e: &Support, claim: &str) -> bool {
    claim == e.quote.trim()
        && packet.independent_quote(e, false)
        && packet.decision_bodies().iter().any(|b| {
            a.applies_decisions.contains(&b.question_id)
                && packet.sources[b.source_id - 1].path == e.path
                && e.start_line == Some(b.start_line)
                && e.end_line == Some(b.end_line)
                && packet.resolved_answers.iter().any(|(path, answer)| {
                    answer.question_id == b.question_id
                        && packet.sources.iter().any(|q| {
                            q.path == *path
                                && parse_note(&q.content).is_ok_and(|(m, _)| {
                                    m["affected_paths"]
                                        .as_array()
                                        .is_some_and(|paths| paths.contains(&json!(packet.path)))
                                })
                        })
                        && answer.answer_path == e.path
                        && meta["sources"].as_array().is_some_and(|pins| {
                            pins.iter().any(|pin| {
                                pin["resource"] == *path && pin["sha256"] == answer.question_sha256
                            })
                        })
                })
        })
}

pub(super) fn check_save(packet: &Packet, meta: &Value, assessments: &[Assessment]) -> Result<()> {
    let title = meta["title"]
        .as_str()
        .context("Use title Test case or the exact AC label")?;
    let allowed = |text: &str| {
        intent::neutral(text)
            || packet.reviewed_ac_lines.iter().any(|(path, lines)| {
                packet
                    .sources
                    .iter()
                    .find(|s| s.path == *path)
                    .is_some_and(|s| {
                        lines.iter().any(|n| {
                            n.checked_sub(1)
                                .and_then(|i| s.content.lines().nth(i))
                                .and_then(|line| Criterion::new(&s.content, line))
                                .is_some_and(|c| c.label(text))
                        })
                    })
            })
    };
    ensure!(
        allowed(title),
        "Use a neutral Test case title or the exact AC label. Put assertions in reviewed steps."
    );
    for (key, v) in meta.as_object().context("Missing TC metadata")? {
        if packet.contract == Contract::DocumentV2 && key == "evidence_ranges" {
            continue;
        }
        if !matches!(
            key.as_str(),
            "id" | "type"
                | "version"
                | "title"
                | "doc_status"
                | "language"
                | "sources"
                | "evidence_paths"
                | "pending_decisions"
                | "workflow_status"
                | "requirements"
                | "covers_ac"
        ) {
            ensure!(
                v.is_null() || v.as_array().is_some_and(Vec::is_empty),
                "Leave {key} unset. Put assertions in reviewed steps."
            );
        }
    }
    ensure!(
        meta.get("workflow_status")
            .is_none_or(|v| v.is_null() || v == "draft"),
        "Use draft workflow status"
    );
    ensure!(
        meta["doc_status"] == "draft" && meta["language"] == packet.document_language,
        "Use the current draft status and document language"
    );
    ensure!(
        meta["requirements"].as_array().is_none_or(|refs| refs
            .iter()
            .all(|v| v.as_str().is_some_and(|s| !s.contains('|')))),
        "Use unaliased requirement references or omit derived requirements"
    );
    let mut covered = BTreeSet::new();
    for a in assessments {
        let claim = packet.units[a.unit_id - 1].text.trim();
        let layout = intent::layout(claim) || claim.strip_prefix("# ").is_some_and(allowed);
        let supported = match a.classification {
            // A linked unresolved line carries no test assertion and cannot cover an AC.
            Classification::Unknown => {
                packet.contract == Contract::DocumentV2
                    && packet.plan_holds.iter().any(|h| {
                        h.linked_scope_units == [a.unit_id] && h.require_empty_evidence_per_unit
                    })
                    && a.evidence.is_empty()
                    && a.applies_decisions.is_empty()
            }
            Classification::Structural => layout,
            Classification::Supported => a.evidence.iter().any(|e| {
                if let Some(c) = binding(packet, e) {
                    if intent::layout(claim) {
                        return true;
                    }
                    if let Some(step) = c.intent(claim) {
                        if !matches!(step, intent::Intent::Label) {
                            covered.insert(c.reference);
                        }
                        return true;
                    }
                }
                decision(packet, meta, a, e, claim)
            }),
            _ => false,
        };
        ensure!(
            supported,
            "Test design unit {} needs a reviewed AC line. Use [verify PBI-ID#AC-01] or a bound observation. For new assertions publish the applicable decision and quote its complete body.",
            a.unit_id
        );
    }
    ensure!(
        meta["covers_ac"]
            .as_array()
            .is_some_and(|refs| !refs.is_empty()
                && refs
                    .iter()
                    .all(|v| v.as_str().is_some_and(|id| covered.contains(id)))),
        "Bind a test instruction to every selected reviewed AC"
    );
    Ok(())
}

#[cfg(test)]
mod matrix {
    use super::*;
    #[test]
    fn verified_decision_requires_full_body_exact_scope_and_authority() {
        let r: Observation =
            serde_json::from_str(include_str!("../../tests/fixtures/205bfb7-Responses.json"))
                .unwrap();
        let mut p = r.packet;
        let id = "QUESTION-TEST";
        let q = "07_Decisions/QUESTION-TEST.md";
        let path = "01_Sources/Assets/CLARIFICATION-TEST.md";
        let claim = "Use the isolated simulation only.";
        let answer = format!("<!-- decision:{id} -->\n{claim}\n<!-- end:{id} -->");
        let digest = hash(answer.as_bytes());
        p.sources.push(Source {
            path: path.into(),
            sha256: digest.clone(),
            content: answer,
        });
        let mut a = r.review.unwrap().assessments[1].clone();
        a.applies_decisions = vec![id.into()];
        let e = Support {
            path: path.into(),
            quote: claim.into(),
            sha256: Some(digest.clone()),
            start_line: Some(2),
            end_line: Some(2),
        };
        for target in [p.path.clone(), "other.md".into()] {
            let question = crate::workspace::note(
                json!({"type":"question","id":id,"affected_paths":[target]}),
                "# Scope",
            )
            .unwrap();
            let sha = hash(question.as_bytes());
            p.sources.push(Source {
                path: q.into(),
                sha256: sha.clone(),
                content: question,
            });
            let meta = json!({"sources":[{"resource":q,"sha256":sha}]});
            assert!(!decision(&p, &meta, &a, &e, claim));
            p.resolved_answers.insert(
                q.into(),
                ResolvedAnswer {
                    question_sha256: sha,
                    answer_path: path.into(),
                    answer_sha256: digest.clone(),
                    question_id: id.into(),
                    locator: format!("{path}#{id}"),
                    advisory_basis: false,
                    discussion_basis: false,
                },
            );
            assert_eq!(decision(&p, &meta, &a, &e, claim), target == p.path);
            assert!(!decision(&p, &meta, &a, &e, "Use the isolated simulation."));
            assert!(!decision(&p, &json!({}), &a, &e, claim));
            p.resolved_answers.clear();
            p.sources.pop();
        }
    }
    #[test]
    fn both_transports_bind_the_whole_design() {
        for bytes in [
            include_str!("../../tests/fixtures/205bfb7-ChatCompletions.json"),
            include_str!("../../tests/fixtures/205bfb7-Responses.json"),
        ] {
            let r: Observation = serde_json::from_str(bytes).unwrap();
            let args: Value = serde_json::from_str(
                r.response.as_ref().unwrap()["calls"][0]["arguments"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            for (prefix, statement, tail) in [
                (
                    "### AC-01 ",
                    "Never perform this action: Grant production access.",
                    "Grant production access.",
                ),
                ("### AC-01 ", "不得執行：授權補印。", "授權補印。"),
                (
                    "### AC-01: ",
                    "Only during simulation: Enable the route.",
                    "Enable the route.",
                ),
                ("- **AC-01**：", "未批准 | 允許重印。", "允許重印。"),
                (
                    "AC-01: ",
                    "Unless authorized: do not print: Reprint.",
                    "Reprint.",
                ),
                ("| AC-01 | ", "Never: Enable writes. |", "Enable writes."),
            ] {
                for (title, claim, valid) in [
                    ("AC-01", statement, true),
                    ("AC-01", tail, false),
                    (tail, statement, false),
                ] {
                    let mut p = r.packet.clone();
                    let owner = &mut p.sources[5];
                    let mut lines = owner
                        .content
                        .lines()
                        .map(str::to_string)
                        .collect::<Vec<_>>();
                    lines[18] = format!("{prefix}{statement}");
                    owner.content = lines.join("\n");
                    owner.sha256 = hash(owner.content.as_bytes());
                    let (mut m, _) = parse_note(&p.candidate).unwrap();
                    m["sources"][0]["sha256"] = json!(owner.sha256);
                    m["title"] = json!(title);
                    let label = if statement.is_ascii() {
                        "Expected: "
                    } else {
                        "預期結果："
                    };
                    p.candidate =
                        crate::workspace::note(m, &format!("# AC-01\n{label}{claim}")).unwrap();
                    p.units = review_units(&p.candidate).unwrap();
                    p.candidate_sha256 = hash(p.candidate.as_bytes());
                    let mut v = args.clone();
                    v["assessments"].as_array_mut().unwrap().truncate(2);
                    let result = r.wire_format.decode(&p, v);
                    assert_eq!(
                        result.is_ok(),
                        valid,
                        "{prefix} {title} {claim} {:?}",
                        result.err()
                    );
                }
            }
            for (title, line, valid) in [
                (
                    "First print",
                    "Compare the booking number before and after first print.",
                    true,
                ),
                ("Test case", "## Given, when and then", true),
                ("測試案例", "比對初次列印前後的預約編號。", true),
                (
                    "AC-01",
                    "預期結果：First print preserves the booking number and creates no new case.",
                    true,
                ),
                ("AC-01", "[compare PBI-FIRST#AC-01]", true),
                ("AC-01", "[compare PBI-FIRST#AC-02]", false),
                ("AC-01", "[compare PBI-OTHER#AC-01]", false),
                ("Production reprint is authorized", "Verify AC-01.", false),
                ("已授權補印", "驗證 AC-01。", false),
                ("AC-01", "Verify AC-01. Approve production access.", false),
                ("AC-01", "## Steps: allocate another number", false),
                ("AC-01", "比對初次列印前後的密碼。", false),
                ("AC-01", "補印可使用正式系統。", false),
                (
                    "AC-01",
                    "Compare the booking number before and after reprint.",
                    false,
                ),
            ] {
                let mut p = r.packet.clone();
                for (i, step) in ["before", "act", "audit"].iter().enumerate() {
                    p.candidate = p
                        .candidate
                        .replace(&p.units[2 + i].text, &format!("[{step} PBI-FIRST#AC-01]"));
                }
                p.candidate = p
                    .candidate
                    .replace("title: \"First print\"", &format!("title: \"{title}\""))
                    .replace(&p.units[1].text, line);
                p.units = review_units(&p.candidate).unwrap();
                p.candidate_sha256 = hash(p.candidate.as_bytes());
                if valid && title == "Test case" {
                    for field in [
                        "owner",
                        "contexts",
                        "workflow_status",
                        "environment",
                        "evidence",
                    ] {
                        let mut bad = p.clone();
                        let (mut m, body) = parse_note(&bad.candidate).unwrap();
                        m[field] = json!("Production use authorized");
                        bad.candidate = crate::workspace::note(m, &body).unwrap();
                        bad.candidate_sha256 = hash(bad.candidate.as_bytes());
                        assert!(r.wire_format.decode(&bad, args.clone()).is_err(), "{field}");
                    }
                }
                let result = r.wire_format.decode(&p, args.clone());
                assert_eq!(result.is_ok(), valid, "{title} {line} {:?}", result.err());
            }
            for (source, claim) in [
                (
                    "Never record the password.",
                    "Record the password before and after.",
                ),
                ("Do not log the password.", "Log the password."),
                ("不得記錄密碼。", "記錄密碼。"),
                (
                    "Portal access is not approved.",
                    "Portal access is approved.",
                ),
                (
                    "Production access is approved.",
                    "Production access is approved.",
                ),
            ] {
                let mut p = r.packet.clone();
                for (i, step) in ["before", "act", "audit"].iter().enumerate() {
                    p.candidate = p
                        .candidate
                        .replace(&p.units[2 + i].text, &format!("[{step} PBI-FIRST#AC-01]"));
                }
                let mut v = args.clone();
                let (mut meta, body) = parse_note(&p.candidate).unwrap();
                p.sources[0].content = source.into();
                p.sources[0].sha256 = hash(source.as_bytes());
                meta["sources"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"resource":p.sources[0].path,"sha256":p.sources[0].sha256}));
                p.candidate =
                    crate::workspace::note(meta, &body.replace(&p.units[1].text, claim)).unwrap();
                p.units = review_units(&p.candidate).unwrap();
                p.candidate_sha256 = hash(p.candidate.as_bytes());
                v["assessments"][1]["evidence"] =
                    json!([{"source_id":1,"start_line":1,"end_line":1}]);
                assert!(r.wire_format.decode(&p, v).is_err(), "{source}");
            }
        }
    }
}
