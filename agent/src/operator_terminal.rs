//! Terminal review helpers. This checks the interaction surface, not operator identity.
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{self, BufRead, IsTerminal, Write},
};

pub fn open() -> Result<File> {
    ensure!(
        io::stdin().is_terminal(),
        msg!(operator_terminal.an_interactive_controlling_terminal_is_required)
    );
    File::options()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .context(msg!(
            operator_terminal.an_interactive_controlling_terminal_is_required
        ))
}

pub fn display(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if c != '\n'
                && (c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

pub fn ask(input: &mut impl BufRead, output: &mut File, prompt: &str) -> Result<String> {
    write!(output, "{prompt} ")?;
    output.flush()?;
    let mut line = String::new();
    ensure!(
        input.read_line(&mut line)? != 0,
        msg!(material_review_cli.review_cancelled)
    );
    let answer = line.trim();
    ensure!(
        !answer.is_empty(),
        msg!(material_review_cli.review_cancelled)
    );
    Ok(answer.to_owned())
}
