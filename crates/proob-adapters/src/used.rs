//! What of a check's files is the check, so that the gate can compare it
//! between two trees and an ordinary test beside it does not count.
//!
//! The rule: the labelled item with its attributes and the blocks around it,
//! and the items it names itself, in those blocks or at the top of another
//! file of the binding set. One level: not what those items name in turn.
//! Names come from code, never from a string or a comment; a string is part of
//! the text that is compared, a comment is not.
//! Settings count when they change how a check runs. Every other edit still
//! changes the binding hash, so the property reads `Re-approve`.
use crate::{Binding, Language, go, python, read_source, rust, tla};
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;

/// A piece of a check, without its comments and its layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub file: String,
    pub text: String,
}

/// Why there is no check to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// Nothing here tells this language's checks from their code.
    Unsupported,
    /// This file cannot be read, or its brackets do not match.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// The binding set.
    pub files: Vec<String>,
    /// Those that hold no code the check is about.
    pub tests: Vec<String>,
    pub parts: Result<Vec<Part>, Unread>,
    /// The labelled file, and what of it is code, when it holds both.
    pub code: Option<Part>,
}

pub fn read(language: Language, repo: &Path, binding: &Binding) -> Check {
    let files: Vec<String> = binding.files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
    let labelled = binding.token.path.to_string_lossy().into_owned();
    let binary = binding.check_ref.split(' ').next().unwrap_or("");
    let mixed = match language {
        Language::Verus => return Check { files, tests: Vec::new(), parts: Err(Unread::Unsupported), code: None },
        // An integration test's binary is `package::name`.
        Language::Rust => !binary.contains("::") || binary.contains("::bin/"),
        Language::Kani => true,
        Language::Python | Language::Go | Language::Tla => false,
    };
    let tests = files.iter().filter(|f| !mixed || **f != labelled).cloned().collect();
    let (mut parts, mut sources) = (Vec::new(), Vec::new());
    for file in &files {
        let Ok(text) = read_source(&repo.join(file)) else {
            return Check { parts: Err(Unread::Failed(file.clone())), tests, files, code: None };
        };
        if language != Language::Tla && [".rs", ".go", ".py"].iter().any(|e| file.ends_with(e)) {
            sources.push(Source::new(language, file, &text));
        } else {
            let text = if language == Language::Tla { Some(specification(&text)) } else { setting(file, &text) };
            parts.extend(text.map(|text| Part { file: file.clone(), text }));
        }
    }
    let failed = sources.iter().find(|s| !s.balanced).map(|s| s.file.clone());
    let label = sources.iter().find(|s| s.file == labelled).and_then(|s| Some((s, s.labelled(binding.token.line)?)));
    let (parts, code) = match (failed, label) {
        (Some(file), _) => (Err(Unread::Failed(file)), None),
        (None, Some((source, line))) => {
            parts.extend(used(&sources, source, line, mixed));
            (Ok(parts), mixed.then(|| source.code_beside(line)))
        }
        (None, None) if language == Language::Tla => (Ok(parts), None),
        (None, None) => (Err(Unread::Failed(labelled)), None),
    };
    Check { files, tests, parts, code }
}

/// The parts of the check whose item is on `line` of `labelled`.
fn used(sources: &[Source], labelled: &Source, line: usize, mixed: bool) -> Vec<Part> {
    let around: Vec<usize> = std::iter::successors(labelled.parents[line], |&l| labelled.parents[l]).collect();
    let item = labelled.item(line);
    let inner = |l: &usize| {
        let text = labelled.code[*l].trim();
        let lint = ["#![allow", "#![warn", "#![deny", "#![expect"].iter().any(|p| text.starts_with(p));
        text.starts_with("#![") && !lint && labelled.parents[*l].is_none_or(|p| around.contains(&p))
    };
    let blocks = around.iter().map(|&l| labelled.start(l)..l + 1).chain([item]);
    let blocks: Vec<Range<usize>> = blocks.chain((0..labelled.code.len()).filter(inner).map(|l| l..l + 1)).collect();
    let mut parts: Vec<Part> = blocks.iter().map(|b| labelled.part(b.clone())).collect();
    let lines: Vec<usize> = blocks.into_iter().flatten().collect();
    let named: BTreeSet<&str> = lines.iter().flat_map(|l| labelled.named(*l)).collect();
    let code: String = lines.iter().map(|l| labelled.code[*l].as_str()).collect();
    let local = lines.iter().flat_map(|l| labelled.locals(*l)).filter(|w| !code.contains(&format!("{w}(")));
    let named: BTreeSet<&str> = &named - &local.collect();
    for source in sources {
        let beside = |l: &usize| match source.parents[*l] {
            None => !(mixed && source.file == labelled.file),
            Some(p) => source.file == labelled.file && around.contains(&p),
        };
        for l in (0..source.code.len()).filter(beside).filter(|l| source.file != labelled.file || *l != line) {
            parts.extend(source.imports(l, &named));
            if source.names(l).iter().any(|n| named.contains(n.as_str())) {
                parts.push(source.part(source.item(l)));
            }
        }
    }
    parts
}

/// The words that can name an item: not a method or a field.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).filter(|w| {
        let before = &text[..w.as_ptr() as usize - text.as_ptr() as usize];
        !before.ends_with('.') || before.ends_with("..")
    })
}

/// One file, line by line.
struct Source {
    language: Language,
    file: String,
    /// Without comments.
    lines: Vec<String>,
    /// `lines` with the inside of strings as spaces.
    code: Vec<String>,
    /// The line that opened the innermost bracket a line starts in.
    parents: Vec<Option<usize>>,
    balanced: bool,
}

impl Source {
    fn new(language: Language, file: &str, text: &str) -> Source {
        let (masked, text, comment) = match language {
            Language::Python => (python::scan::mask(text), text.to_string(), "#"),
            Language::Go => (go::scan::mask(text), go::scan::blanked(text, false), "//"),
            _ => (rust::scan::mask(text), rust::scan::blanked(text, false), "//"),
        };
        let cut = |masked: &str| masked.find(comment).map_or(usize::MAX, |at| masked[..at].chars().count());
        let lines = text.lines().zip(masked.lines()).map(|(l, m)| l.chars().take(cut(m)).collect()).collect();
        let code: Vec<String> = masked.lines().map(|m| m.chars().take(cut(m)).collect()).collect();
        let (mut open, mut balanced, mut parents) = (Vec::new(), true, Vec::new());
        for (l, line) in code.iter().enumerate() {
            parents.push(open.last().copied());
            for c in line.chars() {
                match c {
                    '(' | '[' | '{' => open.push(l),
                    ')' | ']' | '}' => balanced &= open.pop().is_some(),
                    _ => {}
                }
            }
        }
        balanced &= open.is_empty();
        Source { language, file: file.to_string(), lines, code, parents, balanced }
    }

    /// A line's code behind its attributes and its visibility; `None` when an attribute goes on below.
    fn bare(&self, line: usize) -> Option<&str> {
        let code = rust::scan::after_attributes(&self.code[line])?;
        let Some(after) = code.strip_prefix("pub").filter(|r| r.starts_with([' ', '('])) else { return Some(code) };
        let after = after.trim_start();
        Some(after.strip_prefix('(').and_then(|r| r.split_once(')')).map_or(after, |(_, r)| r).trim_start())
    }

    /// The words of a line that can name an item. Of an attribute those are its arguments, not of a `cfg`.
    fn named(&self, line: usize) -> impl Iterator<Item = &str> {
        let code = self.code[line].as_str();
        let bare = rust::scan::after_attributes(code).unwrap_or("");
        let attributes =
            if code.trim_start().starts_with("#[") { &code[..code.trim_end().len() - bare.len()] } else { "" };
        let arguments =
            attributes.split("#[").filter_map(|a| a.split_once('(')).filter(|(path, _)| !path.starts_with("cfg"));
        arguments.flat_map(|(_, a)| words(a)).chain(words(&code[attributes.len()..]))
    }

    /// The variables a line declares, `let a` or `a := 1` or, in Python, `a = 1`. One that is called stays a name.
    fn locals(&self, line: usize) -> impl Iterator<Item = &str> {
        let code = self.code[line].as_str();
        let target = match self.language {
            Language::Go => code.split_once(":=").map(|p| p.0),
            Language::Python => code.split_once(" = ").map(|p| p.0),
            _ => code.split_once("let ").and_then(|p| p.1.split([':', '=']).next()),
        };
        words(target.unwrap_or("")).filter(|w| w.starts_with(char::is_lowercase))
    }

    /// The names a line declares.
    fn names(&self, line: usize) -> Vec<String> {
        let code = self.bare(line).unwrap_or("").trim_end();
        if code.starts_with("prop_compose!") && line + 1 < self.code.len() {
            return self.names(line + 1);
        }
        let mut words = words(code).skip_while(|w| ["async", "unsafe"].contains(w)).peekable();
        let first = words.next().unwrap_or("");
        let names: Vec<&str> = match first {
            "const" if words.peek() == Some(&"fn") => words.skip(1).take(1).collect(),
            // Of `impl Trait for Type`, the type.
            "impl" => {
                let header = code.split('{').next().unwrap_or("").trim_start_matches("impl");
                self::words(header.rsplit(" for ").next().unwrap_or("")).collect()
            }
            "fn" | "struct" | "enum" | "type" | "trait" | "const" | "static" | "macro_rules" | "def" | "class"
            | "func" | "var" => words.filter(|w| *w != "mut").take(1).collect(),
            _ if self.language == Language::Python && self.code[line].starts_with(first) => {
                let assigns = code[first.len()..].trim_start().starts_with(['=', ':']);
                assigns.then_some(first).into_iter().collect()
            }
            _ => Vec::new(),
        };
        names.into_iter().map(str::to_string).collect()
    }

    /// The first item below a label, beside it.
    fn labelled(&self, label: usize) -> Option<usize> {
        let beside = |l: &usize| self.parents[*l] == self.parents[label - 1];
        (label..self.code.len()).filter(beside).find(|&l| !self.names(l).is_empty())
    }

    /// Where the attributes and decorators above a line start.
    fn start(&self, line: usize) -> usize {
        let mut start = line;
        while start > 0 {
            let above = start - 1;
            // The last line of a long attribute closes a bracket: go to the line that opened it.
            let closes = self.code[above].trim().starts_with([')', ']', '}']);
            let opened = if closes { self.parents[above].unwrap_or(above) } else { above };
            let attribute = self.bare(opened).is_none_or(str::is_empty) && !self.code[opened].trim().is_empty();
            let decorator = self.code[opened].starts_with('@');
            if !(self.lines[opened].trim().is_empty() || attribute || decorator) {
                break;
            }
            start = opened;
        }
        start
    }

    fn item(&self, line: usize) -> Range<usize> {
        let beside = |l: usize| self.parents.get(l).is_none_or(|p| *p == self.parents[line]);
        let ends = |l: &usize| match self.language {
            Language::Python => self.code.get(l + 1).is_none_or(|next| {
                beside(l + 1) && next.starts_with(|c: char| !c.is_whitespace() && !")]}".contains(c))
            }),
            Language::Go => beside(l + 1),
            _ => beside(l + 1) && self.code[*l].trim_end().ends_with([';', '}']),
        };
        let end = (line..self.code.len()).find(ends).map_or(self.code.len(), |l| l + 1);
        self.start(line)..end
    }

    /// Each imported name of `named`, with the path it comes from.
    fn imports(&self, line: usize, named: &BTreeSet<&str>) -> Vec<Part> {
        let code = self.bare(line).unwrap_or("");
        if self.language == Language::Go || !["use ", "from ", "import "].iter().any(|k| code.starts_with(k)) {
            return Vec::new();
        }
        let below = self.code[line + 1..self.item(line).end].join(" ");
        let text = format!("{code} {below}").replace("import ", "import {");
        let (path, names) = text.split_once('{').unwrap_or(("", &text));
        let one =
            |name: &str| Part { file: self.file.clone(), text: format!("{path}{name}").split_whitespace().collect() };
        let called = |name: &&str| words(name).last().is_some_and(|w| named.contains(w));
        names.split(',').filter(called).map(|n| one(n.trim_matches([' ', '(', ')', '{', '}', ';', '\\']))).collect()
    }

    /// What of a Rust file is not a test: not the labelled item, and no module under `#[cfg(test)]` or `#[cfg(kani)]`.
    fn code_beside(&self, labelled: usize) -> Part {
        let gated = |l: &usize| {
            let text = self.code[self.start(*l)..*l + 1].concat();
            self.parents[*l].is_none()
                && ["cfg(test)", "cfg(kani)", "cfg(all(test", "cfg(all(kani"].iter().any(|gate| text.contains(gate))
        };
        let module = |l: &usize| self.bare(*l).is_some_and(|c| c.starts_with("mod "));
        let items = (0..self.code.len()).filter(module).filter(gated);
        let tests: BTreeSet<usize> = items.chain([labelled]).flat_map(|l| self.item(l)).collect();
        let text = (0..self.code.len()).filter(|l| !tests.contains(l)).map(|l| self.part(l..l + 1).text).collect();
        Part { file: self.file.clone(), text }
    }

    /// Lines without their layout and visibility: spaces stay inside a string, and where Python needs them.
    fn part(&self, lines: Range<usize>) -> Part {
        let (mut text, mut gap, mut in_string) = (String::new(), String::new(), false);
        for l in lines.filter(|&l| !self.lines[l].trim().is_empty()) {
            if self.language == Language::Python && self.parents[l].is_none() {
                let indent = self.lines[l].len() - self.lines[l].trim_start().len();
                text.push_str(&format!("\n{:indent$}", ""));
            }
            // A visibility stands between the attributes and the bare line.
            let code = self.code[l].trim_end();
            let bare = self.bare(l).map_or(code.len(), |b| code.len() - b.trim_end().len());
            let shown = rust::scan::after_attributes(code).map_or(code.len(), |r| code.len() - r.len());
            for (at, (c, code)) in self.lines[l].chars().zip(self.code[l].chars()).enumerate() {
                if (shown..bare).contains(&at) {
                    continue;
                }
                if c.is_whitespace() {
                    gap.push(c);
                    continue;
                }
                if in_string && code.is_whitespace() {
                    text.push_str(&gap);
                } else if ")]}".contains(code) && gap.contains('\n') && text.ends_with(',') {
                    text.pop();
                }
                gap.clear();
                in_string = code.is_whitespace();
                text.push(c);
            }
            gap.push('\n');
        }
        Part { file: self.file.clone(), text }
    }
}

/// A TLA+ module or its `.cfg` without comments.
fn specification(text: &str) -> String {
    let code = tla::scan::blank(text, false);
    code.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// What of a settings file changes how a check runs; `None` when nothing does.
fn setting(file: &str, text: &str) -> Option<String> {
    let table = |paths: &[&str]| {
        let Ok(root) = text.parse::<toml::Table>() else { return Some(text.to_string()) };
        let root = toml::Value::Table(root);
        let at = |path: &&str| {
            let mut value = path.split('.').try_fold(&root, |v, key| v.get(key))?.clone();
            // nextest's: for tests by name, and mostly about when one runs.
            value.as_table_mut().map(|t| t.remove("overrides"));
            value.as_table().is_none_or(|t| !t.is_empty()).then(|| format!("{path} = {value}\n"))
        };
        Some(paths.iter().filter_map(at).collect::<String>()).filter(|t| !t.is_empty())
    };
    let section = |header: &str| {
        let own = text.lines().skip_while(|l| !l.starts_with(header)).skip(1).take_while(|l| !l.starts_with('['));
        let own = own.filter(|l| !l.trim_start().starts_with(['#', ';']));
        Some(own.collect::<Vec<_>>().join("\n")).filter(|t| !t.is_empty())
    };
    match file.rsplit('/').next().unwrap_or(file) {
        "Cargo.lock" => None,
        "Cargo.toml" => table(&["package.metadata.kani", "workspace.metadata.kani", "kani"]),
        "pyproject.toml" => table(&["tool.pytest"]),
        "nextest.toml" => table(&["profile.default"]),
        "tox.ini" | "pytest.ini" | ".pytest.ini" => section("[pytest]"),
        "setup.cfg" => section("[tool:pytest]"),
        // The scorer's or pytest's own file.
        _ => Some(text.parse::<toml::Table>().map_or(text.to_string(), |t| t.to_string())),
    }
}

#[cfg(test)]
mod tests;
