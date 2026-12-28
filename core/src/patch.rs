//! Codex's `apply_patch` format, for the `codex-like` profile:
//!
//! ```text
//! *** Begin Patch
//! *** Add File: path/new.py
//! +line
//! *** Update File: path/old.py
//! @@ def nearby_function():
//!  context
//! -removed
//! +added
//! *** Delete File: path/gone.py
//! *** End Patch
//! ```

use anyhow::{bail, Context, Result};

#[derive(Debug, PartialEq)]
pub enum Op {
    Add { path: String, content: String },
    Delete { path: String },
    Update { path: String, chunks: Vec<Chunk> },
}

impl Op {
    pub fn path(&self) -> &str {
        match self {
            Op::Add { path, .. } | Op::Delete { path } | Op::Update { path, .. } => path,
        }
    }

    /// The Telar tool this change is like, for permission rules and hooks.
    pub fn tool(&self) -> &'static str {
        if matches!(self, Op::Add { .. }) { "write" } else { "edit" }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Chunk {
    /// The `@@` line's text: a line to find first, such as a function's signature.
    pub header: String,
    /// Each line with its mark: ' ' context, '-' removed, '+' added.
    pub lines: Vec<(char, String)>,
    /// `*** End of File`: the old lines end the file.
    pub eof: bool,
}

impl Chunk {
    fn old(&self) -> Vec<String> {
        self.lines.iter().filter(|(m, _)| *m != '+').map(|(_, l)| l.clone()).collect()
    }
}

pub fn parse(text: &str) -> Result<Vec<Op>> {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let start = lines.iter().position(|l| l.trim() == "*** Begin Patch").context("the patch must start with *** Begin Patch")?;
    let end = lines.iter().rposition(|l| l.trim() == "*** End Patch").context("the patch must end with *** End Patch")?;
    let mut ops = vec![];
    let mut i = start + 1;
    while i < end {
        let l = lines[i];
        i += 1;
        if let Some(p) = l.strip_prefix("*** Add File: ") {
            let mut content = String::new();
            while i < end && !lines[i].starts_with("*** ") {
                let line = lines[i].strip_prefix('+').with_context(|| format!("line {}: lines of an added file start with +", i + 1))?;
                content.push_str(line);
                content.push('\n');
                i += 1;
            }
            ops.push(Op::Add { path: p.trim().into(), content });
        } else if let Some(p) = l.strip_prefix("*** Delete File: ") {
            ops.push(Op::Delete { path: p.trim().into() });
        } else if let Some(p) = l.strip_prefix("*** Update File: ") {
            if lines.get(i).is_some_and(|l| l.starts_with("*** Move to: ")) {
                bail!("*** Move to is not supported; add the new file and delete the old one");
            }
            let mut chunks: Vec<Chunk> = vec![];
            while i < end && (!lines[i].starts_with("*** ") || lines[i] == "*** End of File") {
                let l = lines[i];
                i += 1;
                if let Some(h) = l.strip_prefix("@@") {
                    chunks.push(Chunk { header: h.trim().into(), ..Default::default() });
                    continue;
                }
                if chunks.is_empty() {
                    chunks.push(Chunk::default()); // the first @@ may be left out
                }
                let c = chunks.last_mut().unwrap();
                match l.chars().next() {
                    _ if l == "*** End of File" => c.eof = true,
                    // A blank line is a blank context line; models often drop its space.
                    None => c.lines.push((' ', String::new())),
                    Some(m @ (' ' | '-' | '+')) => c.lines.push((m, l[1..].into())),
                    _ => bail!("line {i}: a changed line must start with a space, - or +: {l:?}"),
                }
            }
            if chunks.iter().all(|c| c.lines.iter().all(|(m, _)| *m == ' ')) {
                bail!("the update to {} changes nothing", p.trim());
            }
            ops.push(Op::Update { path: p.trim().into(), chunks });
        } else if !l.trim().is_empty() {
            bail!("line {i}: expected *** Add File, *** Update File or *** Delete File, found {l:?}");
        }
    }
    if ops.is_empty() {
        bail!("the patch has no file changes");
    }
    Ok(ops)
}

/// Applies an update's chunks in order. Each chunk's old lines are looked for after the
/// previous chunk (after its `@@` line when it has one), exactly, then ignoring trailing
/// and then surrounding whitespace. Also returns the line, counted from 1 in the new text,
/// that each chunk starts on.
pub fn apply(text: &str, chunks: &[Chunk]) -> Result<(String, Vec<usize>)> {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut pos = 0;
    let mut starts = vec![];
    for (n, c) in chunks.iter().enumerate() {
        if !c.header.is_empty() {
            let at = (pos..lines.len()).find(|&i| lines[i].trim() == c.header.trim()).with_context(|| format!("hunk {}: the @@ line {:?} was not found", n + 1, c.header))?;
            pos = at + 1;
        }
        let old = c.old();
        let at = if old.is_empty() {
            lines.len()
        } else {
            seek(&lines, &old, pos, c.eof).with_context(|| format!("hunk {}: its context and - lines were not found; read the file again and match it exactly", n + 1))?
        };
        // Context lines keep the file's own text, whitespace included.
        let mut k = at;
        let mut new = vec![];
        for (m, l) in &c.lines {
            match m {
                '+' => new.push(l.clone()),
                ' ' => {
                    new.push(lines[k].clone());
                    k += 1;
                }
                _ => k += 1,
            }
        }
        starts.push(at + 1);
        pos = at + new.len();
        lines.splice(at..at + old.len(), new);
    }
    Ok((lines.join("\n") + "\n", starts))
}

fn seek(lines: &[String], pat: &[String], from: usize, eof: bool) -> Option<usize> {
    let fits: [fn(&str, &str) -> bool; 3] = [|a, b| a == b, |a, b| a.trim_end() == b.trim_end(), |a, b| a.trim() == b.trim()];
    let last = lines.len().checked_sub(pat.len())?;
    for f in fits {
        let at = |i: usize| pat.iter().zip(&lines[i..]).all(|(p, l)| f(l, p));
        if eof && at(last) {
            return Some(last);
        }
        if let Some(i) = (from.min(last + 1)..=last).find(|&i| at(i)) {
            return Some(i);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_applies_codex_patches() {
        let p = "*** Begin Patch\n*** Add File: new.txt\n+hi\n*** Update File: a.py\n@@ def two():\n-    return 1\n+    return 2\n\n*** Delete File: old.txt\n*** End Patch";
        let ops = parse(p).unwrap();
        assert_eq!(ops[0], Op::Add { path: "new.txt".into(), content: "hi\n".into() });
        assert_eq!(ops[2], Op::Delete { path: "old.txt".into() });
        let Op::Update { chunks, .. } = &ops[1] else { panic!() };
        // The @@ line picks the second `return 1`; trailing blank context is kept.
        let src = "def one():\n    return 1\ndef two():\n    return 1\n\n";
        assert_eq!(apply(src, chunks).unwrap(), ("def one():\n    return 1\ndef two():\n    return 2\n\n".into(), vec![4]));

        // Whitespace differences still match; missing context is an error naming the hunk.
        let ops = parse("*** Begin Patch\n*** Update File: b\n a  \n-b\n+c\n*** End Patch").unwrap();
        let Op::Update { chunks, .. } = &ops[0] else { panic!() };
        assert_eq!(apply("a\nb\n", chunks).unwrap().0, "a\nc\n");
        // Lines count in the new text: the first hunk added one above the second.
        let ops = parse("*** Begin Patch\n*** Update File: b\n@@\n+new\n a\n@@\n-c\n+d\n*** End Patch").unwrap();
        let Op::Update { chunks: two, .. } = &ops[0] else { panic!() };
        assert_eq!(apply("a\nb\nc\n", two).unwrap(), ("new\na\nb\nd\n".into(), vec![1, 4]));
        assert!(apply("x\ny\n", chunks).unwrap_err().to_string().starts_with("hunk 1"));
        assert!(parse("*** Begin Patch\n*** End Patch").is_err());
    }
}
