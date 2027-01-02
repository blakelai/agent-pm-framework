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

// Field boundaries are lexical. Keep compound labels (負責單位, Business
// unit) intact. A single space can join English words inside a label,
// but a consumed value can never become part of the next label.
fn standalone(prefix: &str, label: &str) -> bool {
    let prefix = prefix.trim_end_matches(['*', '_']);
    if prefix.ends_with(char::is_alphanumeric) {
        return false;
    }
    let Some(word) = prefix.strip_suffix(' ') else {
        return true;
    };
    !label.is_ascii()
        || !word.ends_with(|c: char| c.is_ascii_alphabetic())
        || ORDER.find_iter(word).any(|order| order.end() == word.len())
}

// Inspect every explicit field in the pinned block, leaving ordinary prose
// to semantic review. Match labels separately from values so delimiters
// are never consumed by the preceding field.
fn check_units(block: &[&str], first: usize) -> Result<()> {
    static LABEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(單位|单位|units?)\s*[*_]*\s*[:：]\s*[*_]*\s*").unwrap());
    static PD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(人日|person[- ]days?|PD)(?:$|[\s,，;；.。:：、）)*_|])").unwrap()
    });
    for (offset, line) in block.iter().enumerate() {
        let mut consumed = 0;
        for field in LABEL.captures_iter(line) {
            let span = field.get(0).unwrap();
            if !standalone(&line[consumed..span.start()], &field[1]) {
                continue;
            }
            let Some(value) = PD.captures(&line[span.end()..]) else {
                anyhow::bail!(
                    "Conflicting or unknown estimate unit on line {}. Select a block with consistent person-day declarations",
                    first + offset
                );
            };
            consumed = span.end() + value[1].len();
        }
        if offset == 0 {
            ensure!(
                consumed > 0 && !operands::person_days(line)?.is_empty(),
                "Declare the O/M/P unit in person-days on line {first}"
            );
        }
    }
    Ok(())
}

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
            && order.split_whitespace().collect::<String>() == "O/M/P",
        "Require one explicit O/M/P definition with person-day unit and at most 64 lines through the conditions"
    );
    check_units(&lines[first - 1..], first)?;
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

#[test]
fn explicit_units_govern_the_entire_declared_block() {
    let select_with = |condition: &str| {
        select(
            &format!(
                "單位：人日，以下 O/M/P 是估算\n{condition}\n- 驗證列印（測試）：0.5 / 1 / 1.5。"
            ),
            3,
        )
    };
    for neutral in [
        "單位：人日",
        "Units: PD",
        "僅供討論",
        "負責單位：教務處",
        "- **主辦單位**：教務處",
        "业务单位：教务处",
        "Business unit: Finance",
        "開發後 8 小時開始驗證",
    ] {
        assert!(select_with(neutral).is_ok(), "{neutral}");
    }
    for conflict in [
        "單位：小時",
        "單位：人月",
        "Units: hours",
        "单位：万人日",
        "單位：人日；單位：小時",
        "**單位：**小時",
        "- **單位**：人月",
        "> __Units__: weeks",
        "負責單位：教務處；單位：小時",
        "1. 單位：小時",
    ] {
        assert!(select_with(conflict).is_err(), "{conflict}");
    }
    assert!(select("O/M/P 單位：人日\n- Verify (QA): 1 / 2 / 3", 2).is_ok());
    assert!(select("Unit: PD, O/M/P\n- Verify (QA): 1 / 2 / 3\nUnits: weeks", 2).is_err());
}

#[test]
fn field_boundaries_apply_to_every_estimate_declaration() {
    let valid = |condition: &str| {
        let text = format!(
            "單位：人日，以下 O/M/P 是估算\n{condition}\n- 驗證列印（測試）：0.5 / 1 / 1.5。"
        );
        select(&text, 3).is_ok()
    };
    assert!(select("O/M/P Units: PD\n- Verify (QA): 1 / 2 / 3", 2).is_ok());
    assert!(select("Unit: PD\tUnit: PD, O/M/P\n- Verify (QA): 1 / 2 / 3", 2).is_ok());
    assert!(!valid("Unit: hours  Unit: PD"));
    assert!(!valid("單位：人日\t單位：小時  單位：人日"));
    for separator in [
        "\t", "  ", " ", "　", "\u{a0}", "；", "; ", ",", "，", "。", " | ",
    ] {
        for prefix in ["單位：人日", "Units: PD", "Units: person-days"] {
            for label in [
                "單位：",
                "**单位**:",
                "__Units__: ",
                "Unit: ",
                "- **單位：**",
                "> 單位 : ",
            ] {
                for (unit, accepted) in [
                    ("小時", false),
                    ("人月", false),
                    ("weeks", false),
                    ("PD", true),
                ] {
                    let line = format!("{prefix}{separator}{label}{unit}");
                    assert_eq!(valid(&line), accepted, "{line:?}");
                }
            }
            for other in [
                "負責單位：教務處",
                "**主辦單位**：教務處",
                "Business unit: Finance",
                "8 小時後驗證",
            ] {
                let line = format!("{prefix}{separator}{other}");
                assert!(valid(&line), "{line:?}");
            }
        }
    }
}
