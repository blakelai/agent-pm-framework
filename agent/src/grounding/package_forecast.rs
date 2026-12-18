//! Read the narrow two-role, three-period estimate-sheet dialect. Unknown layouts,
//! additional qualifications and partial sheets stay on the ordinary planning path.
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate, Weekday};
use regex::Regex;
use serde_json::Value;

pub(super) const TITLE: &str = "Conditional package forecast";
pub(super) const REQUEST: &str = "# Conditional package forecast";

fn captures<'a>(pattern: &str, line: &'a str) -> Result<regex::Captures<'a>> {
    Regex::new(pattern)?
        .captures(line)
        .context("Unrecognized estimate-sheet field; keep the proposal pending")
}

// Thousandths, for exact fit comparisons without rounding a package into capacity.
fn scaled(s: &str) -> Result<i128> {
    let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
    ensure!(
        whole.len() <= 6
            && fraction.len() <= 3
            && !whole.is_empty()
            && whole
                .bytes()
                .chain(fraction.bytes())
                .all(|c| c.is_ascii_digit()),
        "Invalid estimate-sheet quantity"
    );
    Ok(whole.parse::<i128>()? * 1000 + format!("{fraction:0<3}").parse::<i128>()?)
}

pub(super) fn render(source: &str, packages: &[Value], zh: bool) -> Result<String> {
    let lines: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, s)| !s.trim().is_empty())
        .collect();
    ensure!(
        packages.len() == 2 && lines.len() == 6 && lines[0].1.starts_with("# "),
        "A complete two-package estimate sheet is required"
    );
    let scope = captures(
        r"^單位：人日，以下 O/M/P 是團隊對「([^「」]+)」各工作包的條件式估算，((?:[^，。]+若需要|若需要)[^，。]+則不適用，須重估)。$",
        lines[1].1,
    )?;
    ensure!(
        !scope[1].trim().is_empty() && !scope[2].trim().is_empty(),
        "Missing scope or qualification"
    );
    let num = r"([0-9]+(?:\.[0-9]{1,3})?)";
    let mut effort = [0; 2];
    for (i, p) in packages.iter().enumerate() {
        ensure!(
            p["source"] == packages[0]["source"],
            "Use one complete original sheet"
        );
        for (key, row) in [
            ("scope", 1),
            ("estimate", 2 + i),
            ("dependency", 5),
            ("periods", 4),
            ("capacity", 5),
        ] {
            ensure!(
                p[key].as_u64() == Some((lines[row].0 + 1) as u64),
                "Work-package {key} locator does not identify that input"
            );
        }
        let role = ["開發", "測試"][i];
        let suffix = ["", "須在開發項之後。"][i];
        let expr = format!(r"^- [^（）。]+（{role}）：{num} / {num} / {num}。{suffix}$");
        let c = captures(&expr, lines[2 + i].1)?;
        let (o, m, p) = (scaled(&c[1])?, scaled(&c[2])?, scaled(&c[3])?);
        ensure!(
            0 < o && o <= m && m <= p,
            "Unordered or zero package estimate"
        );
        effort[i] = o + 4 * m + p;
    }
    let date = r"([0-9]{2}-[0-9]{2})";
    let c = captures(
        &format!(
            "^- A 迭代 {date}～{date}；B 迭代 {date}～{date}；C 迭代 {date}～{date}（皆 ([0-9]{{4}})，每段 ([1-9][0-9]?) 工作日，無請假；日期為剩餘工作日）。$"
        ),
        lines[4].1,
    )?;
    let days = c[8].parse::<i128>()?;
    let mut previous = None;
    for i in 0..3 {
        let parse =
            |n: usize| NaiveDate::parse_from_str(&format!("{}-{}", &c[7], &c[n]), "%Y-%m-%d");
        let (start, end) = (parse(2 * i + 1)?, parse(2 * i + 2)?);
        ensure!(
            previous.is_none_or(|p| p < start)
                && start <= end
                && start
                    .iter_days()
                    .take_while(|d| *d <= end)
                    .filter(|d| !matches!(d.weekday(), Weekday::Sat | Weekday::Sun))
                    .count() as i128
                    == days,
            "Invalid period order or working-day count"
        );
        previous = Some(end);
    }
    let c = captures(
        &format!(
            "^- 開發人員於 A/B/C 的本專案 FTE 分別為 {num} / {num} / {num}，測試為 {num} / {num} / {num}。兩角色所有迭代的 Focus = {num}、Reserve = 0；無其他消耗。每個工作包不可跨迭代切半；測試至少在下一個迭代。$"
        ),
        lines[5].1,
    )?;
    let focus = scaled(&c[7])?;
    ensure!(focus <= 1000, "Invalid focus fraction");
    let mut result = Vec::new();
    let mut start = 0;
    for (i, e) in effort.into_iter().enumerate() {
        let mut fit = None;
        for t in 0..3 {
            let fte = scaled(&c[1 + i * 3 + t])?;
            ensure!(fte <= 1000, "Invalid single-role FTE");
            let capacity = days * fte * focus;
            if fit.is_none() && t >= start && 6 * capacity >= 1000 * e {
                fit = Some((t, capacity));
            }
        }
        let (t, cap) = fit.context("Whole work package does not fit after its predecessor")?;
        start = t + 1;
        let period = ["A", "B", "C"][t];
        let role = if zh {
            ["開發", "測試"][i]
        } else {
            ["Development", "Testing"][i]
        };
        result.push(format!(
            "{role} | {period} | {} | {}",
            e as f64 / 6000.,
            cap as f64 / 1_000_000.
        ));
    }
    let (title, header, condition) = if zh {
        (
            "條件式工作包試算",
            "角色 | 可討論迭代 | PERT 人日 | 可用人日",
            "僅在原始估算範圍及其前提成立時適用。保留未決問題；不分派工作或核准驗收。",
        )
    } else {
        (
            "Conditional package forecast",
            "Role | Possible period | PERT days | Available days",
            "Conditional on the original estimate scope and assumptions. Open decisions are retained. No work assignment or acceptance approval.",
        )
    };
    Ok(format!(
        "# {title}\n\n{condition}\n\n{header}\n--- | --- | ---: | ---:\n{}",
        result.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SHEET: &str = include_str!("../../tests/fixtures/conditional-estimate.zh-TW.txt");
    fn inputs() -> Vec<Value> {
        [5,6].into_iter().map(|line| json!({"source":"sheet","scope":3,"estimate":line,"dependency":8,"periods":7,"capacity":8})).collect()
    }

    #[test]
    fn original_quantities_change_the_forecast_and_missing_capacity_blocks() {
        let inputs = inputs();
        let baseline = render(SHEET, &inputs, false).unwrap();
        assert!(baseline.contains("Development | B | 2 | 2.4"));
        assert!(baseline.contains("Testing | C | 1 | 1.6"));
        let changed = render(&SHEET.replace("1 / 2 / 3", "1 / 1 / 1"), &inputs, false).unwrap();
        assert!(changed.contains("Development | A | 1 | 1.2"));
        assert!(changed.contains("Testing | B | 1 | 1.6"));
        for (old, new) in [
            ("1 / 2 / 3", "1 / 4 / 3"),
            ("0.3 / 0.6 / 0.6", "0.1 / 0.2 / 0.3"),
            ("01-11～01-15", "01-04～01-08"),
            ("須在開發項之後。", "待核准入口後。"),
            ("若需要新增欄位則不適用，須重估", "須先決定入口"),
        ] {
            let modified = SHEET.replace(old, new);
            assert_ne!(modified, SHEET);
            assert!(render(&modified, &inputs, false).is_err(), "{old}");
        }
    }

    #[test]
    fn existing_but_unrelated_line_cannot_supply_a_measurable_field() {
        for field in super::super::PACKAGE_FIELDS {
            let mut inputs = inputs();
            inputs[0][field] = json!(1); // the pinned title exists
            assert!(render(SHEET, &inputs, false).is_err(), "{field}");
        }
    }
}
