//! The instruction identifies a check to perform. It cannot supply additional
//! facts or an arbitrary argument. The cited declaration supplies every value.
use super::*;

pub(super) struct Criterion<'a> {
    pub(super) reference: String,
    ac: String,
    expected: &'a str,
}

pub(super) enum Intent {
    Label,
    Verify,
    Before,
    Act,
    Compare,
    Audit,
    Expected,
}

pub(super) fn neutral(s: &str) -> bool {
    matches!(s, "Test case" | "Test design" | "測試案例" | "測試設計")
}

pub(super) fn layout(s: &str) -> bool {
    s.strip_prefix("## ").is_some_and(|section| {
        matches!(
            section,
            "Purpose"
                | "Preconditions"
                | "Steps"
                | "Expected result"
                | "Observations"
                | "Purpose and covered acceptance criteria"
                | "Preconditions, data and environment"
                | "Given, when and then"
                | "Evidence and pass/fail criteria"
                | "目的"
                | "步驟"
                | "預期結果"
                | "前置條件"
                | "給定、當、則"
                | "證據與通過條件"
        )
    })
}

impl<'a> Criterion<'a> {
    pub(super) fn new(source: &str, line: &'a str) -> Option<Self> {
        let (m, _) = parse_note(source).ok()?;
        let owner = m["id"].as_str()?;
        let (ac, _) = crate::traceability::declarations(line).into_iter().next()?;
        // Only the delimiter immediately after the recognized declaration
        // is syntax. A heading may have no delimiter. Keep every subsequent
        // qualifier, colon and table cell in the expectation.
        let (prefix, rest) = line.split_once(&ac)?;
        let rest = if prefix.ends_with("**") {
            rest.strip_prefix("**")?
        } else if prefix.ends_with("__") {
            rest.strip_prefix("__")?
        } else {
            rest
        };
        let rest = rest.trim_start();
        let expected = if prefix.trim_start().starts_with('|') {
            rest.strip_prefix('|')?
        } else {
            rest.strip_prefix([':', '：']).unwrap_or(rest)
        }
        .trim();
        if expected.is_empty() {
            return None;
        }
        Some(Self {
            reference: format!("{owner}#{ac}"),
            ac,
            expected,
        })
    }

    pub(super) fn label(&self, s: &str) -> bool {
        s == self.ac
            || s == self.reference
            || self.preservation().is_some_and(|(subject, _)| subject == s)
    }

    fn preservation(&self) -> Option<(&str, &str)> {
        // A closed, positive relation. No projection from a negative, a
        // conditional, an arbitrary trailing clause or an original asset.
        static RULE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(
            r"^([A-Z][a-z]+(?: [a-z]+){0,2}) preserves the ([a-z]+(?: [a-z]+){0,2})(?: and creates no new [a-z]+)?\.$"
        ).unwrap()
        });
        let caps = RULE.captures(self.expected)?;
        Some((caps.get(1)?.as_str(), caps.get(2)?.as_str()))
    }

    pub(super) fn intent(&self, s: &str) -> Option<Intent> {
        use Intent::*;
        if let Some(title) = s.strip_prefix("# ") {
            return (neutral(title) || self.label(title)).then_some(Label);
        }
        if let Some(token) = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let (verb, reference) = token.split_once(' ')?;
            if reference != self.reference {
                return None;
            }
            return match verb {
                "verify" | "驗證" => Some(Verify),
                "before" | "記錄" => Some(Before),
                "act" | "執行" => Some(Act),
                "compare" | "比對" => Some(Compare),
                "audit" | "查核" => Some(Audit),
                _ => None,
            };
        }
        let s = s.strip_prefix("- ").unwrap_or(s);
        if s.strip_prefix("Expected: ")
            .or_else(|| s.strip_prefix("預期結果："))
            .unwrap_or(s)
            .trim()
            == self.expected
        {
            return Some(Expected);
        }
        for key in [&self.ac, &self.reference] {
            for (en, zh, intent) in [
                (format!("Verify {key}."), format!("驗證 {key}。"), Verify),
                (
                    format!("Record the initial state for {key}."),
                    format!("記錄 {key} 的初始狀態。"),
                    Before,
                ),
                (
                    format!("Perform the action specified in {key}."),
                    format!("執行 {key} 指定的操作。"),
                    Act,
                ),
                (
                    format!("Compare the observed result with {key}."),
                    format!("比對實際結果與 {key}。"),
                    Compare,
                ),
            ] {
                if s == en || s == zh {
                    return Some(intent);
                }
            }
        }
        let (op, field) = self.preservation()?;
        let op = op.to_lowercase();
        if s == format!("Verify {op} under {}.", self.ac) {
            return Some(Verify);
        }
        if s == format!("Compare the {field} before and after {op}.") {
            return Some(Compare);
        }
        let op = localize(&op)?;
        let field = localize(field)?;
        (s == format!("比對{op}前後的{field}。")).then_some(Compare)
    }
}

// Only lossless controlled vocabulary can cross languages. For arbitrary
// project terminology use a localized instruction with an exact reference.
fn localize(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|w| {
            Some(match w {
                "first" => "初次",
                "print" => "列印",
                "save" => "儲存",
                "update" => "更新",
                "booking" => "預約",
                "order" => "訂單",
                "request" => "申請",
                "account" => "帳戶",
                "number" => "編號",
                "name" => "名稱",
                "code" => "代碼",
                _ => return None,
            })
        })
        .collect()
}
