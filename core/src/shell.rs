//! Finds the commands in a bash command line, for the permission rules (`perm`).
//!
//! It is not a full parser. What it isn't sure about makes the script not `clear`, and then
//! no allow rule applies; it goes on looking all the same, so deny and ask rules still see
//! the commands it can find.

/// Nested deeper than this, a command is only cut up at every operator. Each level can be
/// read twice, so this also bounds the work.
const DEEP: usize = 10;

/// Programs that run the command they are given.
const WRAPPERS: &[&str] = &["env", "command", "builtin", "exec", "nohup", "time", "nice", "ionice", "timeout", "xargs", "sudo", "doas", "stdbuf", "setsid"];
const SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "ash", "fish"];
/// Keywords with a command after them.
const BEFORE: &[&str] = &["!", "{", "}", "if", "then", "elif", "else", "while", "until", "do", "fi", "done", "esac"];

/// Whether a rule for every use of `program` would be a rule for any command at all.
pub fn runs_others(program: &str) -> bool {
    let name = program.rsplit('/').next().unwrap_or(program);
    [WRAPPERS, SHELLS, &["find", "eval", "source", ".", "trap", "alias", "export"]].iter().any(|l| l.contains(&name))
}

#[derive(Debug)]
pub struct Script {
    pub parts: Vec<Part>,
    /// Everything in it was understood.
    pub clear: bool,
    /// There is a redirection in it, other than `2>&1` and the like or to `/dev/null`.
    pub redirects: bool,
}

/// One command, without the operators around it.
#[derive(Debug, Default)]
pub struct Part {
    /// As written.
    pub text: String,
    /// As written, without redirections that touch no file (`2>&1`, `>/dev/null`).
    pub bare: String,
    /// What it runs, quotes removed: as a whole, then without the assignments and wrappers
    /// (`env`, `sudo`, `timeout 5`, git's own options) in front of it.
    pub runs: Vec<String>,
    /// Its output goes to a file.
    pub writes: bool,
    /// The only command of an `sh -c '...'`, whose own text already shows it.
    pub shown: bool,
    /// Its words as the program gets them; None when bash would still put something in their
    /// place (a variable, matching file names, `{a,b}`, `~`).
    pub words: Option<Vec<String>>,
}

pub fn read(text: &str) -> Script {
    read_at(text.as_bytes(), 0)
}

fn read_at(b: &[u8], depth: usize) -> Script {
    let mut s = Scan::new(b, depth);
    s.list(false);
    s.out.clear &= s.docs.is_empty();
    s.out
}

struct Word {
    from: usize,
    to: usize,
    /// Quotes and escapes removed; expansions as written.
    value: String,
    /// Holds an expansion, so its real value isn't known.
    dynamic: bool,
    /// Has a pattern, braces or `~` outside quotes, which bash may replace.
    pattern: bool,
}

struct Doc {
    end: Vec<u8>,
    tabs: bool,
    quoted: bool,
}

#[derive(Default)]
struct Cmd {
    span: Option<(usize, usize)>,
    words: Vec<Word>,
    /// Where the words and the redirections that matter are.
    bare: Vec<(usize, usize)>,
    writes: bool,
    /// Here-strings.
    stdin: Vec<String>,
}

struct Scan<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
    /// Heredocs whose text starts on the next line.
    docs: Vec<Doc>,
    /// A shell reads its commands from what it is sent, which can be a heredoc.
    fed: bool,
    out: Script,
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn assigns(w: &str) -> bool {
    let name = w.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
    let rest = if name.starts_with('[') { name.split_once(']').map_or("", |r| r.1) } else { name };
    name.len() < w.len() && !w.starts_with(|c: char| c.is_ascii_digit()) && (rest.starts_with('=') || rest.starts_with("+="))
}

/// Where the command given to the program at `i` may start: after its options, each of
/// which may or may not take the next word as its value.
fn after(words: &[&str], i: usize) -> Vec<usize> {
    let (mut may, mut out) = (std::collections::BTreeSet::from([i + 1]), vec![]);
    while let Some(j) = may.pop_first().filter(|j| *j < words.len()) {
        match words[j] {
            "--" => out.push(j + 1),
            w if w.starts_with('-') => may.extend([j + 1, j + 2]),
            _ => out.push(j),
        }
    }
    out
}

/// What a command runs, and the scripts in it: which word, or from which word on.
struct Runs {
    all: Vec<String>,
    scripts: Vec<usize>,
    eval: Vec<usize>,
    /// It is a shell without a script, so it runs what it is sent.
    fed: bool,
}

fn runs(words: &[&str]) -> Runs {
    let mut r = Runs { all: vec![], scripts: vec![], eval: vec![], fed: false };
    let (mut todo, mut seen) = (vec![0], std::collections::BTreeSet::new());
    while let Some(i) = todo.pop() {
        // The limit only keeps a line of thousands of `sudo -x` from taking forever.
        if i >= words.len() || seen.len() > 200 || !seen.insert(i) {
            continue;
        }
        let name = words[i].rsplit('/').next().unwrap_or_default();
        let with = |name: &str, from: usize| std::iter::once(name).chain(words[from.min(words.len())..].iter().copied()).collect::<Vec<_>>().join(" ");
        r.all.push(with(words[i], i + 1));
        if name != words[i] {
            r.all.push(with(name, i + 1));
        }
        match name {
            // An expansion can come out empty, and then the next word is the command.
            _ if assigns(words[i]) || words[i].starts_with(['$', '`']) => todo.push(i + 1),
            n if BEFORE.contains(&n) => todo.push(i + 1),
            "timeout" => todo.extend(after(words, i).iter().map(|j| j + 1)),
            n if WRAPPERS.contains(&n) => todo.extend(after(words, i)),
            "coproc" => todo.extend([i + 1, i + 2]),
            "function" => todo.push(i + 2),
            "find" => todo.extend((i..words.len()).filter(|j| matches!(words[*j], "-exec" | "-execdir" | "-ok" | "-okdir")).map(|j| j + 1)),
            "git" => r.all.extend(after(words, i).into_iter().filter(|j| *j > i + 1).map(|j| with("git", j))),
            "eval" => r.eval.push(i + 1),
            "trap" => r.scripts.push(i + 1),
            n if SHELLS.contains(&n) => {
                let given = after(words, i);
                let options = &words[i + 1..given.last().map_or(words.len(), |j| (*j).min(words.len()))];
                match options.iter().position(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('c')) {
                    Some(c) => r.scripts.extend(after(words, i + 1 + c)),
                    None => r.fed |= given.is_empty() || options.contains(&"-s"),
                }
            }
            _ => {}
        }
    }
    r
}

impl<'a> Scan<'a> {
    fn new(b: &'a [u8], depth: usize) -> Self {
        Self { b, i: 0, depth, docs: vec![], fed: false, out: Script { parts: vec![], clear: true, redirects: false } }
    }

    fn at(&self, n: usize) -> Option<u8> {
        self.b.get(self.i + n).copied()
    }

    fn unsure(&mut self) {
        self.out.clear = false;
    }

    fn absorb(&mut self, s: Script) {
        self.out.clear &= s.clear;
        self.out.redirects |= s.redirects;
        self.out.parts.extend(s.parts);
    }

    /// Goes one level down, or cuts up what is left when that is too deep.
    fn down(&mut self) -> bool {
        self.depth += 1;
        if self.depth <= DEEP {
            return true;
        }
        self.unsure();
        let rest = text(&self.b[self.i.min(self.b.len())..]);
        for p in rest.split(|c| "();|&\n`{}\"'".contains(c)).map(str::trim).filter(|p| !p.is_empty()) {
            self.out.parts.push(Part { text: p.into(), runs: runs(&p.split_whitespace().collect::<Vec<_>>()).all, ..Default::default() });
        }
        self.i = self.b.len();
        self.depth -= 1;
        false
    }

    /// Commands up to the end, or with `nested` up to the `)` that closes them.
    fn list(&mut self, nested: bool) {
        if !self.down() {
            return;
        }
        let (mut cmd, mut cases) = (Cmd::default(), 0);
        loop {
            while matches!((self.at(0), self.at(1)), (Some(b' ' | b'\t'), _) | (Some(b'\\'), Some(b'\n'))) {
                self.i += if self.at(0) == Some(b'\\') { 2 } else { 1 };
            }
            let next = self.at(1);
            match self.at(0) {
                None => {
                    self.finish(&mut cmd);
                    self.out.clear &= !nested && cases == 0;
                    break;
                }
                Some(b'#') => self.i += self.b[self.i..].iter().position(|c| *c == b'\n').unwrap_or(self.b.len() - self.i),
                Some(b'\n') => {
                    self.finish(&mut cmd);
                    self.i += 1;
                    self.heredocs(nested);
                }
                Some(b'&') if next == Some(b'>') => self.redirect(&mut cmd, self.i),
                Some(c @ (b';' | b'&' | b'|')) => {
                    self.finish(&mut cmd);
                    self.i += if next == Some(c) || (c == b'|' && next == Some(b'&')) { 2 } else { 1 };
                }
                Some(b'(') => {
                    // After a word: a function, an array or a pattern.
                    self.out.clear &= cmd.span.is_none();
                    self.finish(&mut cmd);
                    self.i += 1;
                    if next != Some(b'(') || !self.sum() {
                        self.list(true);
                    }
                }
                Some(b')') => {
                    self.finish(&mut cmd);
                    self.i += 1;
                    if nested && cases == 0 {
                        self.out.clear &= self.docs.is_empty();
                        break;
                    }
                    self.unsure();
                }
                Some(b'<' | b'>') if next != Some(b'(') => self.redirect(&mut cmd, self.i),
                Some(_) => {
                    let w = self.word();
                    let raw = &self.b[w.from..w.to];
                    if w.value.len() > 2 && w.value.starts_with('{') && w.value.ends_with('}') && matches!(self.at(0), Some(b'<' | b'>')) {
                        self.unsure(); // `{PATH}>x` sets that variable, `{a,b}>x` is two words
                    }
                    let fd = raw.iter().all(u8::is_ascii_digit) || (raw.len() > 2 && raw.starts_with(b"{") && raw.ends_with(b"}"));
                    if fd && matches!(self.at(0), Some(b'<' | b'>')) {
                        self.redirect(&mut cmd, w.from);
                        continue;
                    }
                    if cmd.span.is_none() {
                        match raw {
                            b"!" | b"{" | b"}" => continue,
                            b"case" => cases += 1,
                            b"esac" => cases = (cases - 1).max(0),
                            _ => {}
                        }
                        let raw = text(raw);
                        // Loops and conditions are looked into, but not allowed by rules.
                        self.out.clear &= !matches!(raw.as_str(), "case" | "for" | "select" | "function" | "coproc" | "[[") && !BEFORE.contains(&raw.as_str());
                        if BEFORE.contains(&raw.as_str()) {
                            continue;
                        }
                    }
                    cmd.span = Some((cmd.span.map_or(w.from, |s| s.0), w.to));
                    cmd.bare.push((w.from, w.to));
                    cmd.words.push(w);
                }
            }
        }
        self.depth -= 1;
    }

    fn finish(&mut self, cmd: &mut Cmd) {
        let cmd = std::mem::take(cmd);
        let Some((from, to)) = cmd.span.filter(|_| !cmd.words.is_empty()) else {
            // `> file` by itself, or after a `( )` or `{ }`.
            self.out.clear &= !cmd.writes;
            return;
        };
        // A command whose name isn't known until it runs.
        if let Some(name) = cmd.words.iter().find(|w| !assigns(&w.value)) {
            let raw = &self.b[name.from..name.to];
            self.out.clear &= !name.dynamic && (raw == b"[" || raw == b"[[" || !raw.iter().any(|c| b"$`*?[{~".contains(c)));
        }
        let words: Vec<&str> = cmd.words.iter().map(|w| w.value.as_str()).collect();
        let r = runs(&words);
        let bare = cmd.bare.iter().map(|(a, z)| text(&self.b[*a..*z])).collect::<Vec<_>>().join(" ");
        let known = cmd.words.iter().all(|w| !w.dynamic && !w.pattern).then(|| words.iter().map(|w| w.to_string()).collect());
        self.out.parts.push(Part { text: text(&self.b[from..to]), bare, runs: r.all, writes: cmd.writes, shown: false, words: known });
        self.fed |= r.fed;
        for i in r.scripts.into_iter().filter(|i| *i < words.len()) {
            self.script(words[i], !cmd.words[i].dynamic);
        }
        for i in r.eval {
            self.script(&words[i.min(words.len())..].join(" "), false);
        }
        if r.fed {
            cmd.stdin.iter().for_each(|s| self.script(s, false));
        }
    }

    /// The commands of an `sh -c '...'`.
    fn script(&mut self, s: &str, known: bool) {
        let mut s = read_at(s.as_bytes(), self.depth);
        s.clear &= known;
        if s.clear && s.parts.iter().filter(|p| !p.shown).count() == 1 && !s.parts.iter().any(|p| p.writes) {
            s.parts.iter_mut().for_each(|p| p.shown = true);
        }
        self.absorb(s);
    }

    /// A redirection; `from` is where it starts, with the number in front.
    fn redirect(&mut self, cmd: &mut Cmd, from: usize) {
        let ops: [&[u8]; 12] = [b"&>>", b"&>", b"<<<", b"<<-", b"<<", b"<&", b"<>", b"<", b">>", b">&", b">|", b">"];
        let op = ops.into_iter().find(|o| self.b[self.i..].starts_with(o)).unwrap_or(b">");
        self.i += op.len();
        while matches!((self.at(0), self.at(1)), (Some(b' ' | b'\t'), _) | (Some(b'\\'), Some(b'\n'))) {
            self.i += if self.at(0) == Some(b'\\') { 2 } else { 1 };
        }
        let w = self.word();
        let raw = &self.b[w.from..w.to];
        self.out.clear &= !raw.is_empty();
        let fd = !raw.is_empty() && raw.strip_suffix(b"-").unwrap_or(raw).iter().all(u8::is_ascii_digit);
        let mut safe = false;
        match op {
            b"<<" | b"<<-" => {
                self.out.clear &= !w.dynamic;
                self.docs.push(Doc { quoted: raw != w.value.as_bytes(), end: w.value.into_bytes(), tabs: op == b"<<-" });
            }
            b"<<<" => cmd.stdin.push(w.value),
            b"<&" if fd => safe = true,
            b"<" | b"<&" => self.out.clear &= !w.dynamic && !w.value.starts_with("/dev/tcp/") && !w.value.starts_with("/dev/udp/"),
            _ => {
                safe = raw == b"/dev/null" || (op == b">&" && fd);
                cmd.writes |= !safe;
            }
        }
        cmd.span = Some((cmd.span.map_or(from, |s| s.0), self.i));
        self.out.redirects |= !safe;
        if !safe {
            cmd.bare.push((from, self.i));
        }
    }

    /// The text of the heredocs announced on the line that just ended.
    fn heredocs(&mut self, nested: bool) {
        for d in std::mem::take(&mut self.docs) {
            let from = self.i;
            let to = loop {
                let start = self.i;
                // Without quotes around the end word, a line that ends in `\` goes on in the next.
                let (mut line, mut last) = (vec![], false);
                loop {
                    let rest = &self.b[self.i..];
                    let len = rest.iter().position(|c| *c == b'\n');
                    last |= len.is_none();
                    line.extend(&rest[..len.unwrap_or(rest.len())]);
                    self.i = (self.i + len.unwrap_or(rest.len()) + 1).min(self.b.len());
                    if last || d.quoted || line.iter().rev().take_while(|c| **c == b'\\').count() % 2 == 0 {
                        break;
                    }
                    line.pop();
                    self.unsure();
                }
                let tabs = if d.tabs { line.iter().take_while(|c| **c == b'\t').count() } else { 0 };
                if line[tabs..] == d.end {
                    break start;
                }
                // `EOF)` closes both inside `$(...)`, in some versions of bash.
                if let Some(rest) = line[tabs..].strip_prefix(d.end.as_slice()) {
                    self.unsure();
                    if nested && rest.starts_with(b")") {
                        self.i = start + tabs + d.end.len();
                        break start;
                    }
                }
                if last {
                    self.unsure();
                    break self.i;
                }
            };
            let body = &self.b[from..to];
            if !d.quoted {
                let mut s = Scan::new(body, self.depth);
                while let Some(c) = s.at(0) {
                    match c {
                        b'\\' => s.i += 2,
                        b'$' => _ = s.dollar(&mut vec![], true),
                        b'`' => s.tick(),
                        _ => s.i += 1,
                    }
                }
                self.absorb(s.out);
            }
            if self.fed {
                self.absorb(read_at(body, self.depth));
            }
        }
    }

    fn word(&mut self) -> Word {
        let (from, mut v, mut dynamic, mut pattern, mut brace) = (self.i, vec![], false, false, false);
        while let Some(c) = self.at(0) {
            match c {
                b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'(' | b')' => break,
                b'<' | b'>' if self.at(1) != Some(b'(') => break,
                b'<' | b'>' => {
                    let a = self.i;
                    self.i += 2;
                    self.list(true);
                    v.extend(&self.b[a..self.i]);
                    dynamic = true;
                }
                b'\\' => {
                    v.extend(self.at(1).filter(|c| *c != b'\n'));
                    self.i = (self.i + 2).min(self.b.len());
                }
                b'\'' => {
                    self.i += 1;
                    let n = self.b[self.i..].iter().position(|c| *c == b'\'');
                    self.out.clear &= n.is_some();
                    let to = n.map_or(self.b.len(), |n| self.i + n);
                    v.extend(&self.b[self.i..to]);
                    self.i = (to + 1).min(self.b.len());
                }
                b'"' => dynamic |= self.quoted(&mut v),
                b'`' => {
                    let a = self.i;
                    self.tick();
                    v.extend(&self.b[a..self.i]);
                    dynamic = true;
                }
                b'$' => dynamic |= self.dollar(&mut v, false),
                _ => {
                    pattern |= b"*?[".contains(&c) || (c == b'~' && matches!(v.last(), None | Some(b'=' | b':')));
                    brace |= c == b'{';
                    v.push(c);
                    self.i += 1;
                }
            }
        }
        let value = text(&v);
        // `HEAD@{1}` stays as it is.
        pattern |= brace && (value.contains(',') || value.contains(".."));
        Word { from, to: self.i, value, dynamic, pattern }
    }

    /// `"..."`. Returns whether it holds an expansion.
    fn quoted(&mut self, v: &mut Vec<u8>) -> bool {
        let mut dynamic = false;
        self.i += 1;
        while let Some(c) = self.at(0) {
            match c {
                b'"' => {
                    self.i += 1;
                    return dynamic;
                }
                b'\\' => {
                    match self.at(1) {
                        Some(b'\n') => {}
                        Some(c @ (b'$' | b'`' | b'"' | b'\\')) => v.push(c),
                        c => v.extend([b'\\'].into_iter().chain(c)),
                    }
                    self.i = (self.i + 2).min(self.b.len());
                }
                b'`' => {
                    let a = self.i;
                    self.tick();
                    v.extend(&self.b[a..self.i]);
                    dynamic = true;
                }
                b'$' => dynamic |= self.dollar(v, true),
                _ => {
                    v.push(c);
                    self.i += 1;
                }
            }
        }
        self.unsure();
        dynamic
    }

    /// `` `...` ``
    fn tick(&mut self) {
        let mut inner = vec![];
        self.i += 1;
        loop {
            match self.at(0) {
                None => {
                    self.unsure();
                    break;
                }
                Some(b'`') => {
                    self.i += 1;
                    break;
                }
                Some(b'\\') => {
                    self.unsure();
                    match self.at(1) {
                        Some(c @ (b'`' | b'\\' | b'$' | b'"')) => inner.push(c),
                        c => inner.extend([b'\\'].into_iter().chain(c)),
                    }
                    self.i = (self.i + 2).min(self.b.len());
                }
                Some(c) => {
                    inner.push(c);
                    self.i += 1;
                }
            }
        }
        self.absorb(read_at(&inner, self.depth));
    }

    /// What starts with `$`. Returns whether it is an expansion.
    fn dollar(&mut self, v: &mut Vec<u8>, quoted: bool) -> bool {
        if !self.down() {
            return true;
        }
        // A line that goes on in the next one can be cut right behind the `$`.
        while self.at(1) == Some(b'\\') && self.at(2) == Some(b'\n') {
            self.i += 2;
        }
        let a = self.i;
        let expands = match self.at(1) {
            Some(b'(') => {
                self.i += 2;
                if self.at(0) != Some(b'(') || !self.sum() {
                    self.list(true);
                }
                true
            }
            Some(b'{') => {
                let name = self.b[self.i + 2..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
                self.i += 2;
                if name > 0 && self.at(name) == Some(b'}') {
                    self.i += name + 1;
                } else {
                    self.unsure(); // `${x@P}` and `${a[...]}` can run what a variable holds
                    self.skim(b'}', quoted);
                }
                true
            }
            Some(b'[') => {
                self.unsure();
                self.i += 2;
                self.skim(b']', quoted);
                true
            }
            Some(b'"') if !quoted => {
                self.i += 1;
                let d = self.quoted(v);
                self.depth -= 1;
                return d;
            }
            Some(b'\'') if !quoted => {
                self.i += 2;
                while let Some(c) = self.at(0).filter(|c| *c != b'\'') {
                    if c == b'\\' {
                        self.unsure(); // `$'\x67it'` isn't decoded
                        self.i += 1;
                    }
                    v.extend(self.at(0));
                    self.i += 1;
                }
                self.out.clear &= self.i < self.b.len();
                self.i = (self.i + 1).min(self.b.len());
                self.depth -= 1;
                return false;
            }
            Some(c) if c.is_ascii_alphanumeric() || b"_?#@*!-$".contains(&c) => {
                self.i += 2;
                true
            }
            _ => {
                self.i += 1;
                false
            }
        };
        v.push(b'$');
        v.extend(&self.b[a + 1..self.i]);
        self.depth -= 1;
        expands
    }

    /// Skips to `end`, looking only for commands run on the way.
    fn skim(&mut self, end: u8, quoted: bool) {
        while let Some(c) = self.at(0) {
            match c {
                b'\\' => self.i = (self.i + 2).min(self.b.len()),
                b'"' => _ = self.quoted(&mut vec![]),
                b'\'' if !quoted => self.i = self.b[self.i + 1..].iter().position(|c| *c == b'\'').map_or(self.b.len(), |n| self.i + n + 2),
                b'`' => self.tick(),
                b'$' => _ = self.dollar(&mut vec![], quoted),
                b'<' | b'>' if !quoted && self.at(1) == Some(b'(') => {
                    self.i += 2;
                    self.list(true);
                }
                _ => {
                    self.i += 1;
                    if c == end {
                        return;
                    }
                }
            }
        }
    }

    /// `((...))`, from its second parenthesis. False, without moving, when it doesn't close
    /// with two together: then it is a `(` inside a `(`.
    fn sum(&mut self) -> bool {
        let (from, mut open) = (self.i, 1);
        self.unsure(); // what a variable holds is evaluated too, commands included
        while let Some(c) = self.at(0) {
            match c {
                b'\\' => self.i = (self.i + 2).min(self.b.len()),
                b'"' => _ = self.quoted(&mut vec![]),
                b'`' => self.tick(),
                b'$' => _ = self.dollar(&mut vec![], true),
                _ => {
                    self.i += 1;
                    open += i32::from(c == b'(') - i32::from(c == b')');
                    if open == 1 && c == b')' {
                        if self.at(0) == Some(b')') {
                            self.i += 1;
                            return true;
                        }
                        self.i = from;
                        return false;
                    }
                }
            }
        }
        self.i = from;
        false
    }
}
