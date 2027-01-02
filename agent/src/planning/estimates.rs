//! One whole-PBI estimate. The table is a checked view, never a second input.
use super::*;

const SLOT: &str = "{{estimates}}";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Row {
    pub role: String,
    pub optimistic: f64,
    pub likely: f64,
    pub pessimistic: f64,
}
impl Row {
    fn days(&self) -> Result<f64> {
        pert(self.optimistic, self.likely, self.pessimistic)
    }
}

fn rows(value: &Value) -> Result<Vec<Row>> {
    let rows: Vec<Row> = serde_json::from_value(value.clone())
        .context("estimates: expected role, optimistic, likely and pessimistic person-days")?;
    ensure!(!rows.is_empty(), "Omit estimates for unestimated work");
    let mut roles = BTreeSet::new();
    for r in &rows {
        ensure!(
            !r.role.is_empty()
                && r.role.trim() == r.role
                && !r
                    .role
                    .chars()
                    .any(|c| c.is_control() || "|<>[]\\`".contains(c))
                && roles.insert(&r.role),
            "Invalid or duplicate estimate role {}",
            r.role
        );
        r.days()?;
    }
    Ok(rows)
}
fn table(rows: &[Row]) -> String {
    let mut table = "| Role | O | M | P |\n|---|---|---|---|".to_string();
    for r in rows {
        table.push_str(&format!(
            "\n| {} | {} | {} | {} |",
            r.role, r.optimistic, r.likely, r.pessimistic
        ));
    }
    table
}
fn checked(meta: &Value, body: &str) -> Result<(Vec<Row>, std::ops::Range<usize>)> {
    let data = rows(&meta["estimates"])?;
    let mut range = estimate_range(body, ESTIMATE)?
        .context("Under ## Estimates put {{estimates}} on its own line")?;
    let text = body[range.clone()].trim_end_matches(['\r', '\n']);
    ensure!(
        text.replace("\r\n", "\n") == table(&data),
        "Estimate view changed. Update metadata.estimates and restore {{{{estimates}}}}"
    );
    range.end = range.start + text.len();
    Ok((data, range))
}
pub(crate) fn original_table(body: &str) -> Result<Option<&str>> {
    Ok(estimate_range(body, ESTIMATE)?.map(|r| body[r].trim_end()))
}
pub(crate) fn render(m: &Value, body: &str) -> Result<String> {
    if m.get("estimates").is_none() {
        return Ok(body.into());
    }
    ensure!(
        body.matches(SLOT).count() == 1 && body.lines().any(|l| l == SLOT),
        "Expected one {SLOT} line under ## Estimates"
    );
    let out = body.replace(SLOT, &table(&rows(&m["estimates"])?));
    checked(m, &out)?;
    Ok(out)
}
pub(crate) fn editable(m: &Value, body: &str) -> Result<String> {
    let mut text = body.to_string();
    if m["type"] == "pbi" && m.get("estimates").is_some() {
        text.replace_range(checked(m, body)?.1, SLOT);
    }
    Ok(text)
}
pub(crate) fn selected(m: &Value, body: &str, start: usize) -> Result<Row> {
    let (rows, range) = checked(m, body)?;
    ensure!(range.contains(&start), "Select the exact estimate row");
    let n = body[range.start..start].lines().count();
    rows.into_iter()
        .nth(n.checked_sub(2).context("Select estimate data")?)
        .context("Missing estimate row")
}
pub(crate) fn initial(m: &Value, body: &str) -> Result<BTreeMap<String, f64>> {
    if m.get("estimates").is_none() {
        return effort(body, false);
    }
    checked(m, body)?
        .0
        .into_iter()
        .map(|r| Ok((r.role.clone(), r.days()?)))
        .collect()
}
pub(crate) fn validate(m: &Value, body: &str) -> Result<()> {
    if m.get("estimates").is_none() {
        return validate_estimates(body);
    }
    checked(m, body)?;
    if let Err(e) = effort(body, true)
        && !e.is::<MissingEstimate>()
    {
        return Err(e);
    }
    Ok(())
}

// A native Markdown submission can import a legacy table once. Never
// upgrade by reading a file or revisiting an unchanged historical estimate.
pub(crate) fn prepare(m: &mut Value, body: &mut String, old: Option<&str>) -> Result<()> {
    if m["type"] != "pbi" {
        return Ok(());
    }
    if m.get("estimates").is_some() {
        if body.contains(SLOT) {
            *body = render(m, body)?;
        }
        checked(m, body)?;
        return Ok(());
    }
    ensure!(
        !body.lines().any(|l| l == SLOT),
        "Supply metadata.estimates for {SLOT}"
    );
    let Some(range) = estimate_range(body, ESTIMATE)? else {
        return Ok(());
    };
    if let Some(previous) = old {
        let (prior, text) = parse_note(previous)?;
        if prior.get("estimates").is_none()
            && let Ok(Some(r)) = estimate_range(&text, ESTIMATE)
            && text[r].trim_end() == body[range.clone()].trim_end()
        {
            return Ok(());
        }
    }
    if let Err(e) = effort(body, false) {
        if e.is::<MissingEstimate>() {
            return Ok(());
        }
        return Err(e);
    }
    let data = estimate_rows(&body[range.clone()], ESTIMATE)?
        .into_iter()
        .map(|r| {
            Ok(Row {
                role: r[0].clone(),
                optimistic: number(&r[1])?,
                likely: number(&r[2])?,
                pessimistic: number(&r[3])?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    m["estimates"] = json!(data);
    let end = range.start + body[range.clone()].trim_end_matches(['\r', '\n']).len();
    body.replace_range(range.start..end, &table(&data));
    checked(m, body)?;
    Ok(())
}
#[test]
fn typed_projection_and_legacy_transition() -> Result<()> {
    let mut m = json!({"type":"pbi"});
    let mut body =
        "# QA\n## Estimates\n| 角色 | O | M | P |\n|---|---|---|---|\n| 測試 | 0.5 | 1 | 1.5 |\n尾"
            .to_string();
    let prior = format!("---\ntype: pbi\n---\n{body}");
    prepare(&mut m, &mut body, Some(&prior))?;
    assert!(m.get("estimates").is_none());
    prepare(&mut m, &mut body, None)?;
    assert_eq!(initial(&m, &body)?["測試"], 1.);
    assert_eq!(render(&m, &editable(&m, &body)?)?, body);
    assert!(initial(&m, &body.replace("1.5", "2.5")).is_err());
    assert!(render(&m, "# QA\n```\n{{estimates}}\n```").is_err());
    Ok(())
}
