//! A project mention, a single path, and an argv element have different wire formats.
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Use {
    #[default]
    Mention,
    WholePath,
    Image,
    PmFile,
    Snapshot(Option<String>),
    Question,
}

pub(super) fn usage(prefix: &str, suffix: &str) -> Use {
    let args: Vec<_> = prefix.split_whitespace().collect();
    match args.as_slice() {
        ["/attach"] => Use::Image,
        ["/force-withdraw-question"] | ["/questionnaire", "export" | "import"] => Use::WholePath,
        ["/answer"] => Use::Question,
        ["/pm", "ingest"] => Use::PmFile,
        ["/pm", "evidence", .., "--path"] => {
            let repo = args
                .iter()
                .copied()
                .chain(suffix.split_whitespace())
                .collect::<Vec<_>>();
            Use::Snapshot(
                repo.windows(2)
                    .find(|w| w[0] == "--repo")
                    .map(|w| w[1].to_owned()),
            )
        }
        _ => Use::Mention,
    }
}

// Double-quoted argv elements use the same JSON string syntax as project mentions.
// Unquoted arguments keep their original bytes (including @ and backslashes).
pub(super) fn pm_args(mut input: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    loop {
        input = input.trim_start();
        if input.is_empty() {
            return Ok(args);
        }
        if input.starts_with('"') {
            let mut parser = serde_json::Deserializer::from_str(input).into_iter::<String>();
            let value = parser
                .next()
                .context(msg!(file_argument.missing_quoted_command_argument))??;
            input = &input[parser.byte_offset()..];
            ensure!(
                input.is_empty() || input.starts_with(char::is_whitespace),
                msg!(file_argument.separate_quoted_pm_arguments_with_whitespace)
            );
            args.push(value);
        } else {
            let end = input.find(char::is_whitespace).unwrap_or(input.len());
            args.push(input[..end].to_owned());
            input = &input[end..];
        }
    }
}

pub(super) fn argv_path(path: &str) -> String {
    if path.chars().any(char::is_whitespace) || path.starts_with('"') {
        serde_json::to_string(path).expect("strings are JSON serializable")
    } else {
        path.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_file_operands_change_format() {
        assert_eq!(usage("/untouched ", ""), Use::Mention);
        assert_eq!(usage("/goal set ", ""), Use::Mention);
        assert_eq!(usage("/answer Q-1 ", ""), Use::Mention);
        assert_eq!(usage("/answer ", ""), Use::Question);
        assert_eq!(usage("/questionnaire import ", ""), Use::WholePath);
        assert_eq!(usage("/questionnaire export ", ""), Use::WholePath);
        assert_eq!(usage("/pm inspect ", ""), Use::Mention);
        assert_eq!(usage("/pm evidence --claim ", ""), Use::Mention);
        assert_eq!(
            usage("/pm evidence --path ", " --repo Booking"),
            Use::Snapshot(Some("Booking".into()))
        );
        assert_eq!(usage("/pm ingest ", ""), Use::PmFile);
    }

    #[test]
    fn generated_pm_arguments_round_trip_and_leave_following_flags_separate() {
        for path in [
            "案 @2/with space.md",
            "@memo.txt",
            "say \"yes\".md",
            "a\\b.md",
        ] {
            let text = format!("evidence --path {} --start 2", argv_path(path));
            assert_eq!(
                pm_args(&text).unwrap(),
                ["evidence", "--path", path, "--start", "2"]
            );
        }
        assert!(pm_args("ingest \"unfinished").is_err());
    }
}
