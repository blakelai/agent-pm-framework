//! Import a deliberately selected, declared O/M/P block. The scenario
//! includes the definition and conditions, never just three slash numbers.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

static ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
 r"^\s*(?:[-*+]\s+)?(?P<scope>[^|\r\n]+?)\s*(?:（(?P<zh>[^（）]+)）|\((?P<en>[^()]+)\))\s*[：:]\s*",
 r"([0-9]+(?:\.[0-9]+)?)\s*/\s*([0-9]+(?:\.[0-9]+)?)\s*/\s*([0-9]+(?:\.[0-9]+)?)\s*(?:[。;；]|\.\s|\.$|$)"
)).unwrap()
});
static ORDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u:\b)[OMP]\s*/\s*[OMP]\s*/\s*[OMP](?-u:\b)").unwrap());
static UNIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:單位|单位|units?)\s*[:：]\s*(?:人日|person[- ]days?\b|PD\b)").unwrap()
});

pub(super) fn candidate(s: &str) -> bool {
    s.contains('/') && ROW.is_match(s)
}
pub(super) fn select(text: &str, line: usize) -> Result<Value> {
    let lines = text.lines().collect::<Vec<_>>();
    let current = lines
        .get(line.wrapping_sub(1))
        .context("Missing original estimate row")?;
    let row=ROW.captures(current).context("Select a Scope | Role | O | M | P table row or a declared scope (role): O / M / P estimate with its person-day definition and conditions")?;
    let role = row
        .name("zh")
        .or_else(|| row.name("en"))
        .unwrap()
        .as_str()
        .trim();
    let scope = row["scope"].trim();
    ensure!(
        description(role) && description(scope) && !role.contains(['/', '、', ',', '，']),
        "Select one scope and one role"
    );
    ensure!(
        !scope.contains(['<', '>', '[', ']', '{', '}'])
            && !role.contains(['<', '>', '[', ']', '{', '}']),
        "Select a plain scope and role"
    );
    operands::person_days(current)?;
    let mut definitions = lines
        .iter()
        .enumerate()
        .flat_map(|(i, l)| ORDER.find_iter(l).map(move |v| (i + 1, v.as_str())));
    let (first, order) = definitions.next().context("Missing O/M/P definition")?;
    let last = lines.len();
    ensure!(
        definitions.next().is_none()
            && first < line
            && last - first < 64
            && order.split_whitespace().collect::<String>() == "O/M/P"
            && UNIT.is_match(lines[first - 1])
            && operands::person_days(lines[first - 1])?.len() == 1,
        "Require one explicit O/M/P definition with person-day unit and at most 64 lines through the conditions"
    );
    for n in [first, line] {
        let offset = lines[n - 1].as_ptr() as usize - text.as_ptr() as usize;
        ensure!(
            !crate::markdown::literal_ranges(text).any(|r| r.contains(&offset)),
            "Estimate examples are not operands"
        );
    }
    ensure!(
        lines
            .iter()
            .filter_map(|s| ROW.captures(s))
            .filter(|r| r["scope"].trim() == scope
                && r.name("zh")
                    .or_else(|| r.name("en"))
                    .unwrap()
                    .as_str()
                    .trim()
                    == role)
            .count()
            == 1,
        "Ambiguous original scope and role"
    );
    let [o, m, p] = [row[4].parse::<f64>()?, row[5].parse()?, row[6].parse()?];
    crate::planning::pert(o, m, p)?;
    Ok(
        json!({"role":role,"scope":scope,"operation":{"op":"pert","optimistic":o,"likely":m,"pessimistic":p},"material":{"definition_line":first,"row":line,"end_line":last,"order":"O/M/P","unit":"person_days"}}),
    )
}

pub(super) fn span(e: &Value) -> Option<std::ops::RangeInclusive<usize>> {
    let m = e.get("material")?;
    Some(m["definition_line"].as_u64()? as usize..=m["end_line"].as_u64()? as usize)
}
pub(super) fn bind(meta: &Value, d: &Definition, actual: &Value, proof: &mut Value) -> Result<()> {
    if let Some(lines) = span(actual) {
        for line in lines {
            ensure!(
                meta["evidence_ranges"]
                    .as_array()
                    .is_some_and(|rs| rs.iter().any(|r| r["path"] == d.source
                        && r["sha256"] == proof["source_sha256"]
                        && r["start_line"].as_u64().is_some_and(|s| s <= line as u64)
                        && r["end_line"].as_u64().is_some_and(|e| e >= line as u64))),
                "Read and cite the estimate definition and conditions, including {} line {line}",
                d.source
            );
        }
        proof["material"] = actual["material"].clone();
    }
    Ok(())
}

#[test]
fn requires_declared_units_order_and_unique_scope() {
    let data = "單位：人日，以下 O/M/P 是估算\n- 驗證列印（測試）：0.5 / 1 / 1.5。須在開發之後。\n不可跨迭代";
    let e = select(data, 2).unwrap();
    assert_eq!(e["role"], "測試");
    assert_eq!(span(&e), Some(1..=3));
    for bad in [
        data.replace("人日", "萬人日"),
        data.replace("O/M/P", "P/M/O"),
        data.replace("0.5", "-0.5"),
        data.replace("1.5", "0.8"),
        data.replace("1.5", "1.5 / 2"),
        data.replace("人日", "hours"),
        format!("```\n{data}\n```"),
        format!("{data}\n{}", data.lines().nth(1).unwrap()),
    ] {
        assert!(select(&bad, 2).is_err(), "{bad}");
    }
}
