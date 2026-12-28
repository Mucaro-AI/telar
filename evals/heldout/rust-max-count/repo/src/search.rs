//! Finds the lines and decides which ones are shown.

use crate::settings::Settings;

#[derive(Debug, PartialEq)]
pub struct Found {
    /// How many lines match.
    pub matches: usize,
    /// What to print: matching lines and their context, `--` where lines are left out in between.
    pub lines: Vec<String>,
}

pub fn search(text: &str, wanted: &str, settings: &Settings) -> Found {
    let fold = |s: &str| if settings.ignore_case { s.to_lowercase() } else { s.to_string() };
    let wanted = fold(wanted);
    let all: Vec<&str> = text.lines().collect();
    let hits: Vec<usize> = (0..all.len()).filter(|&i| fold(all[i]).contains(&wanted)).collect();

    let mut lines = Vec::new();
    // The first line that has not been shown yet.
    let mut next = 0;
    for &hit in &hits {
        let from = hit.saturating_sub(settings.context).max(next);
        let to = (hit + settings.context + 1).min(all.len());
        if settings.context > 0 && next > 0 && from > next {
            lines.push("--".to_string());
        }
        for line in &all[from.min(to)..to] {
            lines.push(cut(line, settings.width));
        }
        next = next.max(to);
    }
    Found { matches: hits.len(), lines }
}

fn cut(line: &str, width: usize) -> String {
    if width == 0 || line.chars().count() <= width {
        return line.to_string();
    }
    line.chars().take(width).collect::<String>() + "…"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_is_not_shown_twice() {
        let settings = Settings { context: 1, ..Settings::default() };
        let found = search("a\nx1\nb\nx2\nc\nd\ne\nx3\n", "x", &settings);
        assert_eq!(found.matches, 3);
        assert_eq!(found.lines, ["a", "x1", "b", "x2", "c", "--", "e", "x3"]);
    }
}
