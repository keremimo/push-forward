//! Number for what install.sh puts in /etc. It writes the number into each of our service scripts. An
//! update cannot write /etc, so a release that needs a higher number needs install.sh. A system update
//! takes scripts and number away together, so the number cannot be left over.
//! Plan: plans/2026-12-23-own-identity.md, "When needs_reinstall can become false".

use crate::whole;
use std::path::{Path, PathBuf};

const MARK: &str = "# push-hack-layout:";

/// The lowest number of these scripts. Script missing, no line, two lines, line damaged: 0.
pub fn installed(scripts: &[PathBuf]) -> i64 {
    scripts.iter().map(|path| script(path)).min().unwrap_or(0)
}

fn script(path: &Path) -> i64 {
    let text = whole::read(path, 1 << 20).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.split('\n').filter_map(|line| line.strip_prefix(MARK));
    let (Some(number), None) = (lines.next(), lines.next()) else {
        return 0;
    };
    let number = number.strip_prefix(' ').unwrap_or(number);
    let digits = number.bytes().all(|b| b.is_ascii_digit()); // no sign
    let number = digits.then(|| number.parse::<i32>().ok()).flatten();
    number.unwrap_or(0).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::Folder;

    #[test]
    fn the_lowest_number_counts_and_every_doubt_is_0() {
        let with = |line: &str| format!("#!/bin/sh\nstart\n{line}\n");
        let mark = |rest: &str| with(&format!("{MARK}{rest}"));
        let (one, two) = (mark(" 1"), mark(" 2"));
        let (one, two) = (one.as_str(), two.as_str());
        for (name, texts, want) in [
            ("all the same", vec![two, two, two], 2),
            ("one smaller", vec![two, one, two], 1),
            ("last one smaller", vec![two, two, one], 1),
            ("one without the line", vec![two, &with("exit"), two], 0),
            ("one is missing", vec![two, two, "-"], 0),
            ("all missing", vec!["-", "-", "-"], 0),
            ("no scripts at all", vec![], 0),
            ("empty file", vec![two, ""], 0),
            ("no newline at the end", vec![two.trim()], 2),
            ("more digits", vec![&mark(" 12")], 12),
            ("no space", vec![&mark("3")], 3),
            ("no number", vec![&mark("")], 0),
            ("not filled in", vec![&mark(" {{LAYOUT}}")], 0),
            ("text after the number", vec![&mark(" 2x")], 0),
            ("Windows line end", vec![&mark(" 2\r")], 0),
            ("negative", vec![&mark(" -2")], 0),
            ("plus", vec![&mark(" +2")], 0),
            ("zero", vec![&mark(" 0")], 0),
            ("far too big", vec![&mark(" 99999999999999999999999")], 0),
            ("two numbers", vec![&mark(" 2\n# push-hack-layout: 3")], 0),
            (
                "good and damaged",
                vec![&mark(" 2\n# push-hack-layout: ?")],
                0,
            ),
            (
                "not at the start",
                vec![&with("echo # push-hack-layout: 2")],
                0,
            ),
        ] {
            let t = Folder::new();
            let paths = texts.iter().enumerate().map(|(i, text)| {
                let path = t.0.join(i.to_string());
                if *text != "-" {
                    std::fs::write(&path, text).unwrap();
                }
                path
            });
            assert_eq!(installed(&paths.collect::<Vec<_>>()), want, "{name}");
            assert_eq!(installed(std::slice::from_ref(&t.0)), 0);
        }
    }
}
