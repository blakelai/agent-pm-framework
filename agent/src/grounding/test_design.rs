//! A review can reject any proposal. For a save, derive the admissible
//! instructions from the reviewed declaration, never from a model label.
use super::*;

fn renders(claim: &str, ac: &str, expectation: &str) -> bool {
    if claim == expectation
        || [
            format!("# {ac}"),
            format!("Verify {ac}."),
            format!("Record the initial state for {ac}."),
            format!("Perform the action specified in {ac}."),
            format!("Compare the observed result with {ac}."),
            format!("Expected: {expectation}"),
            format!("驗證 {ac}。"),
            format!("記錄 {ac} 的初始狀態。"),
            format!("執行 {ac} 指定的操作。"),
            format!("比對實際結果與 {ac}。"),
        ]
        .iter()
        .any(|line| line == claim)
    {
        return true;
    }
    // A preservation rule supplies the subject and the exact field to
    // compare. A no-creation clause also supplies the population to check.
    let Some((action, rest)) = expectation
        .trim_end_matches('.')
        .split_once(" preserves the ")
    else {
        return false;
    };
    if claim == format!("# {action}")
        || claim == format!("Verify {} under {ac}.", action.to_lowercase())
    {
        return true;
    }
    let Some((field, entity)) = rest.split_once(" and creates no new ") else {
        return false;
    };
    let Some((_, verb)) = action.rsplit_once(' ') else {
        return false;
    };
    let mut chars = verb.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let step = format!("{}{}", first.to_uppercase(), chars.as_str());
    claim == format!("Record {field} and {entity} identifiers before {verb}ing.")
        || claim == format!("{step} and compare the {field} and complete identifier set.")
        || claim == format!("Verify unchanged IDs and no {entity} creation in the audit interval.")
}

pub(super) fn supports(packet: &Packet, a: &Assessment, e: &Support, decision: &Decision) -> bool {
    let (Some(lo), Some(hi)) = (e.start_line, e.end_line) else {
        return false;
    };
    let Some(lines) = packet.reviewed_ac_lines.get(&e.path) else {
        // A mapped requirement passage may explain a wording revision.
        // This is feedback only. It cannot authorize even one saved unit.
        return matches!(decision, Decision::ReviseDraft)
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
    if !((lo..=hi).all(|n| lines.contains(&n))) {
        return false;
    }
    if matches!(decision, Decision::ReviseDraft) {
        return true;
    }
    if lo != hi {
        return false;
    }
    let Some(unit) = packet.units.iter().find(|u| u.id == a.unit_id) else {
        return false;
    };
    let Some((ac, text)) = crate::traceability::declarations(&e.quote)
        .into_iter()
        .next()
    else {
        return false;
    };
    let Some((_, body)) = text.split_once([':', '：']) else {
        return false;
    };
    renders(unit.text.trim(), &ac, body.trim())
}

fn layout(text: &str) -> bool {
    matches!(
        text.trim(),
        "# Scope"
            | "# Intake"
            | "# Test case"
            | "# Test design"
            | "# 測試案例"
            | "## Purpose"
            | "## Preconditions"
            | "## Steps"
            | "## Expected result"
            | "## Observations"
            | "## 目的"
            | "## 步驟"
            | "## 預期結果"
    )
}

// Direct source support is independent of the AC route. Match an entire
// statement or bind observation slots to intact source phrases. A vocabulary
// overlap cannot distinguish "authorized" from "not authorized".
fn original_supports(claim: &str, quote: &str) -> bool {
    if quote.lines().any(|line| line.trim() == claim) {
        return true;
    }
    let Some(sentence) = claim.strip_suffix('.') else {
        return false;
    };
    let phrase = |s: &str| !s.is_empty() && !s.contains(['.', ';', '\n', '!', '?']);
    let field = |s: &str| {
        phrase(s)
            && quote
                .split(['.', ',', ';', '\n'])
                .any(|part| part.trim().ends_with(s))
    };
    if let Some(subject) = sentence
        .strip_prefix("Record ")
        .and_then(|s| s.strip_suffix(" before and after"))
    {
        return field(subject);
    }
    // Bind the operation, object and retained field to one affirmative
    // source clause. No extra assertion can follow the observation.
    if let Some((object, step)) = sentence
        .strip_prefix("Given a ")
        .and_then(|s| s.split_once(", "))
        && let Some((op, attr)) = step.split_once(" it and verify that its original ")
        && let Some(attr) = attr.strip_suffix(" is retained")
    {
        let clause = format!("{op} the {object} {attr}");
        return phrase(object)
            && phrase(attr)
            && op.chars().all(char::is_alphabetic)
            && quote
                .split(['.', ',', ';', '\n'])
                .any(|s| s.trim().eq_ignore_ascii_case(&clause));
    }
    if let Some((action, result)) = sentence.split_once(" and verify ")
        && let Some((op, key)) = action.split_once(' ')
        && let Some(values) = result.strip_suffix(" remain unchanged")
        && let Some((same, fields)) = values.split_once(", ")
    {
        return key == same
            && !key.contains(' ')
            && phrase(key)
            && phrase(fields)
            && op.chars().all(char::is_alphabetic)
            && quote.split(['.', ';', '\n']).any(|s| {
                s.split_whitespace().any(|w| w.eq_ignore_ascii_case(op))
                    && s.trim_end().ends_with(&format!("{key} keep {fields}"))
            });
    }
    false
}

// A distinct original must be a direct, byte-bound citation. A read of an
// unrelated original in the review packet does not license novel prose.
pub(super) fn check_save(packet: &Packet, meta: &Value, a: &Assessment) -> Result<()> {
    let claim = packet.units[a.unit_id - 1].text.trim();
    let direct = |e: &Support| {
        (e.path.starts_with("01_Sources/Assets/") || e.path.starts_with("03_Systems/Snapshots/"))
            && packet.independent_quote(e, false)
            && meta["sources"].as_array().is_some_and(|pins| {
                pins.iter().any(|pin| {
                    pin["resource"] == e.path
                        && pin["sha256"]
                            .as_str()
                            .is_some_and(|sha| Some(sha) == e.sha256.as_deref())
                })
            })
            && original_supports(claim, &e.quote)
    };
    ensure!(
        match a.classification {
            Classification::Structural => layout(claim),
            Classification::Supported =>
                a.evidence
                    .iter()
                    .any(|e| supports(packet, a, e, &Decision::Supported) || direct(e)),
            _ => false,
        },
        "Test design unit {} requires a reviewed AC observation or a directly pinned original source and authority",
        a.unit_id
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn derived_steps_have_no_free_text_slots() {
        let source = "Capture the request ID.";
        assert!(original_supports(
            "Record the request ID before and after.",
            source
        ));
        assert!(!original_supports(
            "Record the request ID and approve portal access.",
            source
        ));
        assert!(!original_supports("The reprint is authorized.", source));
        assert!(!original_supports(
            "Portal use is authorized.",
            "Portal use is not authorized."
        ));
        let ac = "AC-03";
        let rule = "Keep the address unchanged.";
        for text in [
            "# AC-03",
            "Verify AC-03.",
            "Record the initial state for AC-03.",
            "Perform the action specified in AC-03.",
            "Compare the observed result with AC-03.",
            "Expected: Keep the address unchanged.",
            "記錄 AC-03 的初始狀態。",
        ] {
            assert!(renders(text, ac, rule));
            assert!(!renders(
                &format!("{text} Manager approval is implicit."),
                ac,
                rule
            ));
        }
        for text in [
            "Verify AC-04.",
            "# Approved production portal",
            "## Steps: reissue the account.",
            "Record a newly authorized address before printing.",
            "Verify AC-03.\nGrant access.",
        ] {
            assert!(!renders(text, ac, rule) && !layout(text));
        }
    }
}
