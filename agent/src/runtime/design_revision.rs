//! Route a rejected design back to its author only with a current operator binding.
//! The isolated review remains a rejection; every replacement goes through a fresh review.
use super::*;

impl Runtime {
    pub(super) fn design_bindings(
        &self,
        s: &Session,
        packet: &grounding::Packet,
        args: &Value,
    ) -> Result<Vec<Value>> {
        if !packet.path.starts_with("05_Backlog/") {
            return Ok(Vec::new());
        }
        let paths = s
            .questions
            .iter()
            .filter(|q| q.is_pending())
            .map(|q| q.path.as_str())
            .collect();
        clarification::execution::review_bindings(&self.workspace, &s.id, &paths, packet, args)
    }
}

/// Tie a reviewer question to a unique pending note and current receipt. Wording
/// alone cannot identify a decision across records, sessions or draft targets.
pub(super) fn bound_decision<'a>(
    s: &Session,
    title: &str,
    bindings: &'a [Value],
) -> Option<&'a Value> {
    let title = title.trim();
    let mut existing = s
        .questions
        .iter()
        .filter(|q| q.is_pending() && q.question.trim() == title);
    let path = &existing.next()?.path;
    if existing.next().is_some() {
        return None;
    }
    let mut matched = bindings.iter().filter(|b| {
        b["question"] == *path && b["title"].as_str().is_some_and(|t| t.trim() == title)
    });
    let binding = matched.next()?;
    if matched.next().is_some() {
        return None;
    }
    Some(binding)
}

/// Require the rejected unit to be distinct from all source-supported AC units.
/// Multiple unresolved findings remain human decisions.
pub(super) fn repair_scope<'a>(
    s: &Session,
    packet: &grounding::Packet,
    review: &grounding::Review,
    bindings: &'a [Value],
) -> Option<&'a Value> {
    use grounding::Classification;
    let [finding] = review.findings.as_slice() else {
        return None;
    };
    if finding.deferred_until.is_some() {
        return None;
    }
    let binding = bound_decision(
        s,
        finding.question.as_deref().unwrap_or(&review.question),
        bindings,
    )?;
    let rejected = finding.unit_id?;
    if finding
        .question
        .as_deref()
        .is_some_and(|title| title.trim() != review.question.trim())
        || review.assessments.iter().any(|a| {
            a.classification == Classification::NeedsClarification && a.unit_id != rejected
        })
    {
        return None;
    }
    let line = &packet.units.iter().find(|unit| unit.id == rejected)?.text;
    let (_, body) = parse_note(&packet.candidate).ok()?;
    let lines: Vec<_> = body.lines().collect();
    if lines.split(|line| line.trim().is_empty()).any(|paragraph| {
        paragraph.contains(&line.as_str())
            && !crate::traceability::declared_criteria(&paragraph.join("\n")).is_empty()
    }) {
        // A continuation line can change the expected result of the AC above it.
        return None;
    }
    let mut has_ac = false;
    for unit in &packet.units {
        if crate::traceability::declared_criteria(&unit.text).is_empty() {
            continue;
        }
        has_ac = true;
        if unit.id == rejected
            || !review.assessments.iter().any(|a| {
                a.unit_id == unit.id
                    && a.classification == Classification::Supported
                    && a.evidence.iter().any(|e| binding["evidence"] == e.path)
            })
        {
            return None;
        }
    }
    has_ac.then_some(binding)
}
