//! One Rust source file, read for what discovery needs: binding tokens with
//! the test fn each one sits above, and `mod` declarations with their
//! enclosing inline modules and `#[cfg(test)]` status.
//!
//! Two passes. `mask` blanks the inside of every string, character literal,
//! and comment so braces and keywords are read only where they are code,
//! keeping a line comment's two slashes so that a comment-only line masks to
//! `//` while a line inside a string literal masks to nothing; the line pass
//! then walks the masked lines with a brace depth and a stack of inline
//! `mod` frames, and reads token lines from the original text. A token is a
//! comment-only line `// proob:<text>`; it binds the first `fn` that follows
//! with only blank lines, comments, and attributes between, none of the
//! comments declaring another `fn`.
//!
//! A `fn` marked `#[kani::proof]` or `#[kani::proof_for_contract(…)]`, bare
//! or under `#[cfg_attr(kani, …)]`, is a Kani harness, even when it also
//! carries `#[test]`: its token is Kani's, never the Rust adapter's.
use crate::{TokenProblem, commented_out, declaration};
use proob_facts::ulid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
    pub tokens: Vec<Token>,
    pub mods: Vec<ModDecl>,
    /// The first and last lines of each outermost inline module under
    /// `#[cfg(kani)]`: code only Kani compiles.
    pub kani_spans: Vec<(usize, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// 1-based line of the token comment.
    pub line: usize,
    pub bound: Bound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bound {
    Test { id: u128, function: String, module_path: Vec<String> },
    Kani { id: u128, harness: Kani, function: String, module_path: Vec<String> },
    Problem(TokenProblem),
}

/// The two Kani harness markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kani {
    /// `kani::proof`.
    Proof,
    /// `kani::proof_for_contract(…)`.
    Contract,
}

/// What a fn's attributes make it; a later variant wins over an earlier one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Marker {
    #[default]
    None,
    Test,
    Kani(Kani),
}

/// `mod name;` with the attributes and the inline modules around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModDecl {
    pub name: String,
    pub path_attr: Option<String>,
    pub cfg_test: bool,
    /// Under `#[cfg(kani)]`, on the declaration or an enclosing inline module.
    pub cfg_kani: bool,
    pub module_path: Vec<String>,
    pub line: usize,
}

pub fn scan(text: &str) -> Scan {
    let masked = mask(text);
    let mut state = State { text, masked: &masked, ..State::default() };
    for (i, (orig, m)) in text.lines().zip(masked.lines()).enumerate() {
        state.line(i + 1, orig, m);
    }
    state.finish()
}

/// Whether the test whose token is on `line` calls proptest itself. One inside
/// a `proptest!` block does not: the block does.
// shortcut: a call in a helper function goes unseen; the guide says so.
pub fn calls_proptest(text: &str, line: usize) -> bool {
    let masked = mask(text);
    let test = declaration(&masked, line);
    test.contains("proptest!") || test.contains("TestRunner")
}

/// Whether an attribute of the test whose token is on `line` marks it `#[ignore]`.
pub fn is_ignored(text: &str, line: usize) -> bool {
    let masked = mask(text);
    declaration(&masked, line)
        .lines()
        .map(str::trim)
        .take_while(|l| fn_name(l).is_none())
        .any(|l| l.starts_with("#[") && cfg_names(l, "ignore"))
}

/// The `fn` a line that is nothing but the start of its declaration names;
/// prose that mentions a `fn` declares none.
pub(crate) fn declared_fn(line: &str) -> Option<String> {
    let mut words = line.split_whitespace().skip_while(|w| {
        w.starts_with("pub")
            || matches!(*w, "async" | "const" | "unsafe" | "open" | "closed" | "broadcast" | "spec" | "proof" | "exec")
    });
    words.next().filter(|w| *w == "fn")?;
    let name = fn_name(line)?;
    line.split_once(&name)?.1.trim_start().starts_with(['(', '<']).then_some(name)
}

// ---------------------------------------------------------------------------
// Pass 1: masking
// ---------------------------------------------------------------------------

/// The text with string, char-literal, and comment contents replaced by
/// spaces; newlines are kept so lines align with the original, and a line
/// comment keeps its `//` so the line pass can tell it from a string's
/// interior.
pub fn mask(text: &str) -> String {
    blanked(text, true)
}

/// `mask`, or with the strings and characters left as they are.
pub(crate) fn blanked(text: &str, strings: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let (from, before) = (i, out.len());
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            out.push_str("//");
            i = blank_until(&chars, i + 2, &mut out, |cs, j| cs[j] == '\n', 0);
        } else if c == '/' && next == Some('*') {
            i = blank_block_comment(&chars, i, &mut out);
        } else if c == '"' {
            i = blank_string(&chars, i, &mut out);
            i = copy_name(&chars, i, &mut out); // its suffix
        } else if (c == 'r' || c == 'b' || c == 'c') && raw_or_byte_string_at(&chars, i) {
            i = blank_prefixed_string(&chars, i, &mut out);
            i = copy_name(&chars, i, &mut out);
        } else if c == 'b' && next == Some('\'') {
            out.push(' ');
            i = blank_char_literal(&chars, i + 1, &mut out);
            i = copy_name(&chars, i, &mut out);
        } else if c == '\'' && char_literal_at(&chars, i) {
            i = blank_char_literal(&chars, i, &mut out);
            i = copy_name(&chars, i, &mut out);
        } else if c == '\'' || in_name(c) {
            // A name or a lifetime, whole: an `r` that ends one starts no raw string.
            out.push(c);
            let first = if c == '\'' { i + 1 } else { i };
            i = copy_name(&chars, i + 1, &mut out);
            if chars[first..i] == ['r'] && chars.get(i) == Some(&'#') && chars.get(i + 1).is_some_and(|c| in_name(*c)) {
                out.push('#');
                i = copy_name(&chars, i + 1, &mut out);
            }
        } else {
            out.push(c);
            i += 1;
        }
        if !strings && !(c == '/' && matches!(next, Some('/' | '*'))) {
            out.truncate(before);
            out.extend(&chars[from..i.min(chars.len())]);
        }
    }
    out
}

/// Whether Rust can read `c` as part of a name. Any character it might allow
/// counts, so a name is never cut short: a combining mark is one.
pub(crate) fn in_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || !(c.is_ascii() || is_space(c))
}

/// White space as Rust has it: the two direction marks too.
pub(crate) fn is_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{200E}' | '\u{200F}')
}

/// Copies the rest of a name from `from`; returns the index after it.
fn copy_name(chars: &[char], from: usize, out: &mut String) -> usize {
    let name = chars[from.min(chars.len())..].iter().take_while(|c| in_name(**c));
    out.extend(name.clone());
    from + name.count()
}

/// Writes spaces (keeping newlines) from `from` until `stop` says so, then
/// copies `keep` more characters blanked too; returns the next index.
fn blank_until(
    chars: &[char],
    from: usize,
    out: &mut String,
    stop: impl Fn(&[char], usize) -> bool,
    keep: usize,
) -> usize {
    let mut i = from;
    while i < chars.len() && !stop(chars, i) {
        out.push(if chars[i] == '\n' { '\n' } else { ' ' });
        i += 1;
    }
    for _ in 0..keep {
        if i < chars.len() {
            out.push(if chars[i] == '\n' { '\n' } else { ' ' });
            i += 1;
        }
    }
    i
}

fn blank_block_comment(chars: &[char], from: usize, out: &mut String) -> usize {
    let mut depth = 0usize;
    let mut i = from;
    while i < chars.len() {
        let pair = (chars[i], chars.get(i + 1).copied());
        match pair {
            ('/', Some('*')) => {
                depth += 1;
                out.push_str("  ");
                i += 2;
            }
            ('*', Some('/')) => {
                depth -= 1;
                out.push_str("  ");
                i += 2;
                if depth == 0 {
                    return i;
                }
            }
            (c, _) => {
                out.push(if c == '\n' { '\n' } else { ' ' });
                i += 1;
            }
        }
    }
    i
}

fn blank_string(chars: &[char], from: usize, out: &mut String) -> usize {
    out.push(' ');
    let mut i = from + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                out.push_str(if chars.get(i + 1) == Some(&'\n') { " \n" } else { "  " });
                i += 2;
            }
            '"' => {
                out.push(' ');
                return i + 1;
            }
            c => {
                out.push(if c == '\n' { '\n' } else { ' ' });
                i += 1;
            }
        }
    }
    i
}

/// `r"`, `r#"`, `b"`, `br"`, `c"`, `cr"` at `i`.
fn raw_or_byte_string_at(chars: &[char], i: usize) -> bool {
    let mut j = i;
    if matches!(chars.get(j), Some('b' | 'c')) {
        j += 1;
    }
    if chars.get(j) == Some(&'r') {
        j += 1;
        while chars.get(j) == Some(&'#') {
            j += 1;
        }
        return chars.get(j) == Some(&'"');
    }
    j == i + 1 && chars.get(j) == Some(&'"')
}

fn blank_prefixed_string(chars: &[char], from: usize, out: &mut String) -> usize {
    let mut i = from;
    if matches!(chars.get(i), Some('b' | 'c')) {
        out.push(' ');
        i += 1;
    }
    if chars.get(i) != Some(&'r') {
        return blank_string(chars, i, out);
    }
    out.push(' ');
    i += 1;
    let mut hashes = 0usize;
    while chars.get(i) == Some(&'#') {
        out.push(' ');
        i += 1;
        hashes += 1;
    }
    out.push(' ');
    i += 1; // the opening quote
    let closes = |cs: &[char], j: usize| cs[j] == '"' && (1..=hashes).all(|k| cs.get(j + k) == Some(&'#'));
    blank_until(chars, i, out, closes, hashes + 1)
}

/// `'x'` or `'\…'` (a char literal), as opposed to a lifetime `'a`.
fn char_literal_at(chars: &[char], i: usize) -> bool {
    match chars.get(i + 1) {
        Some('\\') => true,
        Some(_) => chars.get(i + 2) == Some(&'\''),
        None => false,
    }
}

fn blank_char_literal(chars: &[char], from: usize, out: &mut String) -> usize {
    out.push(' ');
    let mut i = from + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                out.push_str("  ");
                i += 2;
            }
            '\'' => {
                out.push(' ');
                return i + 1;
            }
            '\n' => return i,
            _ => {
                out.push(' ');
                i += 1;
            }
        }
    }
    i
}

// ---------------------------------------------------------------------------
// Pass 2: lines
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct Frame {
    depth_at_open: usize,
    /// The line of the `mod` item.
    line: usize,
    name: String,
    cfg_test: bool,
    cfg_kani: bool,
}

#[derive(Debug, Default)]
struct Pending {
    token: Option<(usize, String)>,
    marker: Marker,
    cfg_test: bool,
    cfg_kani: bool,
    path_attr: Option<String>,
}

#[derive(Debug, Default)]
struct State<'a> {
    text: &'a str,
    masked: &'a str,
    depth: usize,
    stack: Vec<Frame>,
    pending: Pending,
    tokens: Vec<Token>,
    mods: Vec<ModDecl>,
    kani_spans: Vec<(usize, usize)>,
}

const TOKEN_PREFIX: &str = "proob:";

impl State<'_> {
    fn module_path(&self) -> Vec<String> {
        self.stack.iter().map(|f| f.name.clone()).collect()
    }

    fn in_cfg_test(&self) -> bool {
        self.stack.iter().any(|f| f.cfg_test)
    }

    fn in_cfg_kani(&self) -> bool {
        self.stack.iter().any(|f| f.cfg_kani)
    }

    fn line(&mut self, n: usize, orig: &str, masked: &str) {
        let m = masked.trim();
        if m.is_empty() {
            return; // blank, or inside a string literal or block comment
        }
        if m == "//" {
            self.comment_or_blank(n, orig.trim());
            return;
        }
        if m.starts_with("#![") {
            return;
        }
        if m.starts_with("#[") {
            self.attribute(m, orig);
            return;
        }
        self.item(n, m);
    }

    /// A comment-only or blank line: a token when it is `// proob:…`.
    fn comment_or_blank(&mut self, n: usize, orig: &str) {
        let Some(rest) = orig.strip_prefix("//") else { return };
        if rest.starts_with('/') || rest.starts_with('!') {
            return;
        }
        let Some(text) = rest.trim_start().strip_prefix(TOKEN_PREFIX) else { return };
        self.flush_token(n, None);
        self.pending.token = Some((n, text.trim_end().to_string()));
    }

    fn attribute(&mut self, masked: &str, orig: &str) {
        let masked = masked.split("//").next().unwrap_or("").trim();
        let inner = masked.trim_start_matches("#[").trim_end_matches(']').trim();
        let name = inner.split(|c: char| c == '(' || c == '=' || c.is_whitespace()).next().unwrap_or("").trim();
        let last = name.rsplit("::").next().unwrap_or(name);
        if name == "cfg" && cfg_names(inner, "test") {
            self.pending.cfg_test = true;
        }
        if name == "cfg" && cfg_names(inner, "kani") {
            self.pending.cfg_kani = true;
        }
        let marker = match kani_marker(name, inner) {
            Some(kani) => Marker::Kani(kani),
            None if matches!(last, "test" | "proptest") => Marker::Test,
            None => Marker::None,
        };
        self.pending.marker = self.pending.marker.max(marker);
        if name == "path" {
            self.pending.path_attr = quoted(orig);
        }
    }

    fn item(&mut self, n: usize, masked: &str) {
        let decl = mod_decl(masked);
        if let Some((name, ModShape::File)) = &decl {
            self.mods.push(ModDecl {
                name: name.clone(),
                path_attr: self.pending.path_attr.clone(),
                cfg_test: self.pending.cfg_test || self.in_cfg_test(),
                cfg_kani: self.pending.cfg_kani || self.in_cfg_kani(),
                module_path: self.module_path(),
                line: n,
            });
        }
        let function = fn_name(masked);
        self.flush_token(n, function.as_deref());
        let inline = match decl {
            Some((name, ModShape::Inline)) => Some(Frame {
                depth_at_open: 0,
                line: n,
                name,
                cfg_test: self.pending.cfg_test || self.in_cfg_test(),
                cfg_kani: self.pending.cfg_kani || self.in_cfg_kani(),
            }),
            _ => None,
        };
        self.pending = Pending::default();
        self.braces(n, masked, inline);
    }

    /// Resolves the pending token against the item that follows it, on line `n`.
    fn flush_token(&mut self, n: usize, function: Option<&str>) {
        let Some((line, text)) = self.pending.token.take() else { return };
        let bound = match (ulid::decode(&text), function, self.pending.marker) {
            (Err(error), _, _) => Bound::Problem(TokenProblem::NotUlid { text, error }),
            (Ok(_), None, _) => Bound::Problem(TokenProblem::NoFunction),
            (Ok(_), Some(f), Marker::None) => Bound::Problem(TokenProblem::NotATest { function: f.to_string() }),
            (Ok(_), Some(f), _)
                if let Some(gone) = commented_out(self.text, self.masked, line..n - 1, f, declared_fn) =>
            {
                Bound::Problem(gone)
            }
            (Ok(id), Some(f), Marker::Test) => {
                Bound::Test { id, function: f.to_string(), module_path: self.module_path() }
            }
            (Ok(id), Some(f), Marker::Kani(harness)) => {
                Bound::Kani { id, harness, function: f.to_string(), module_path: self.module_path() }
            }
        };
        self.tokens.push(Token { line, bound });
    }

    fn braces(&mut self, n: usize, masked: &str, mut inline: Option<Frame>) {
        for c in masked.chars() {
            match c {
                '{' => {
                    self.depth += 1;
                    if let Some(frame) = inline.take() {
                        self.stack.push(Frame { depth_at_open: self.depth, ..frame });
                    }
                }
                '}' => {
                    if self.stack.last().is_some_and(|f| f.depth_at_open == self.depth)
                        && let Some(frame) = self.stack.pop()
                        && frame.cfg_kani
                        && !self.in_cfg_kani()
                    {
                        self.kani_spans.push((frame.line, n));
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
                _ => {}
            }
        }
    }

    fn finish(mut self) -> Scan {
        self.flush_token(0, None);
        Scan { tokens: self.tokens, mods: self.mods, kani_spans: self.kani_spans }
    }
}

/// `test` as a whole word inside `cfg(...)`: `cfg(test)`, `cfg(all(test, unix))`.
fn cfg_names(inner: &str, word: &str) -> bool {
    inner.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == word)
}

/// The Kani harness marker an attribute carries: `kani::proof` or
/// `kani::proof_for_contract(…)`, bare or among a `cfg_attr`'s attributes.
fn kani_marker(name: &str, inner: &str) -> Option<Kani> {
    let attrs = match name {
        "cfg_attr" => top_level_items(inner.split_once('(')?.1.strip_suffix(')')?).into_iter().skip(1).collect(),
        _ => vec![inner],
    };
    attrs.into_iter().find_map(|a| match a.split('(').next().unwrap_or("").trim() {
        "kani::proof" => Some(Kani::Proof),
        "kani::proof_for_contract" => Some(Kani::Contract),
        _ => None,
    })
}

/// `text` split at the commas outside any parentheses.
fn top_level_items(text: &str) -> Vec<&str> {
    let (mut items, mut depth, mut start) = (Vec::new(), 0usize, 0);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                items.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    items.push(&text[start..]);
    items
}

fn quoted(orig: &str) -> Option<String> {
    let start = orig.find('"')? + 1;
    let len = orig[start..].find('"')?;
    Some(orig[start..start + len].to_string())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ModShape {
    File,
    Inline,
}

/// `[pub[(…)]] mod name ;|{`.
pub(crate) fn mod_decl(masked: &str) -> Option<(String, ModShape)> {
    let mut rest = masked;
    if let Some(after) = rest.strip_prefix("pub") {
        rest = after.trim_start();
        if let Some(after) = rest.strip_prefix('(') {
            rest = after.split_once(')')?.1.trim_start();
        }
    }
    let after = rest.strip_prefix("mod")?;
    if !after.starts_with(char::is_whitespace) {
        return None;
    }
    let after = after.trim_start();
    let name: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    if name.is_empty() {
        return None;
    }
    match after[name.len()..].trim_start().chars().next() {
        Some(';') => Some((name, ModShape::File)),
        Some('{') => Some((name, ModShape::Inline)),
        _ => None,
    }
}

/// The place of the `fn` keyword the token at `token_line` binds: on the first
/// line after it that is no comment, blank, or attribute, as in `State::line`.
/// `None` when an attribute's line holds a fn too: the scan reads past that one.
pub fn fn_after(text: &str, token_line: usize) -> Option<(usize, usize)> {
    let masked = mask(text);
    let (i, header) = masked.lines().enumerate().skip(token_line).find(|(_, l)| {
        let attribute = l.trim().starts_with("#[") || l.trim().starts_with("#![");
        !matches!(l.trim(), "" | "//") && (!attribute || fn_keyword(l).is_some())
    })?;
    let at = fn_keyword(header).filter(|_| !header.trim().starts_with('#'))?;
    Some((i + 1, header[..at].chars().count() + 1))
}

/// The line of the fn `fn_after` finds, when no other item can start on it or
/// between it and the token: a tool that gives a line and no column cannot
/// tell two apart. Before the `fn` only attributes and its qualifiers may
/// stand, and after its closing brace only braces that close what is around it.
pub fn lone_fn_after(text: &str, token_line: usize) -> Option<usize> {
    let (line, column) = fn_after(text, token_line)?;
    let masked = mask(text);
    let mut above = masked.lines().skip(token_line).take(line - 1 - token_line);
    let header: Vec<char> = masked.lines().nth(line - 1)?.chars().collect();
    let (before, from) = header.split_at(column - 1);
    let qualifiers = !before.iter().any(|c| "#!;{}".contains(*c));
    (above.all(only_attributes) && qualifiers && nothing_after_the_body(from)).then_some(line)
}

/// Whether a masked line holds whole attributes, a comment, and nothing else.
fn only_attributes(line: &str) -> bool {
    matches!(after_attributes(line), Some("" | "//"))
}

/// What stands on a masked line behind its attributes; `None` when one goes on below.
pub(crate) fn after_attributes(line: &str) -> Option<&str> {
    let mut rest = line.trim();
    while let Some(inner) = rest.strip_prefix("#![").or_else(|| rest.strip_prefix("#[")) {
        let mut depth = 1usize;
        let close = inner.char_indices().find(|(_, c)| {
            depth = match c {
                '[' => depth + 1,
                ']' => depth - 1,
                _ => depth,
            };
            depth == 0
        });
        let (at, _) = close?;
        rest = inner[at + 1..].trim_start();
    }
    Some(rest)
}

/// `from` runs from a `fn` keyword to the end of its line.
fn nothing_after_the_body(from: &[char]) -> bool {
    let mut depth = 0usize;
    let close = from.iter().position(|c| {
        match c {
            '{' => depth += 1,
            '}' if depth == 1 => return true,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        false
    });
    let rest: String = close.map_or(&[][..], |at| &from[at..]).iter().collect();
    matches!(rest.trim_matches(|c: char| c == '}' || c.is_whitespace()), "" | "//")
}

/// The name after the `fn` keyword on an item line, if any.
fn fn_name(masked: &str) -> Option<String> {
    let after = masked[fn_keyword(masked)? + 2..].trim_start();
    Some(after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect())
}

/// The byte offset of the first `fn` keyword with a name after it.
fn fn_keyword(masked: &str) -> Option<usize> {
    let bytes = masked.as_bytes();
    masked.match_indices("fn").map(|(at, _)| at).find(|&at| {
        let before_ok = at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
        let after = &masked[at + 2..];
        let named = after.trim_start().chars().next().is_some_and(|c| c.is_alphabetic() || c == '_');
        before_ok && after.starts_with(char::is_whitespace) && named
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r##"
mod common;
#[cfg(test)]
mod helpers;
#[path = "x/y.rs"]
pub(crate) mod renamed;
use proptest::prelude::*;

proptest! {
    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA
    #[test]
    fn holds(v in common::small_vec()) { prop_assert!(v.len() <= 8, "{}", "// proob:not-a-token}"); }
}

#[cfg(test)]
mod inner {
    mod deeper;
    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHB
    #[tokio::test]
    async fn nested() { let _c = '{'; let _s = r#"}"#; }
}

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHC
fn not_a_test() {}

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHD:v2
#[test]
fn versioned() {}

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHE
"##;

    #[test]
    fn only_the_tests_own_source_says_that_it_calls_proptest() {
        let calls = |test: &str| {
            calls_proptest(&format!("// proob:x\n{test}\nfn helper() {{ proptest!(|(x in y)| {{}}) }}"), 1)
        };
        assert!(calls("#[test]\nfn t() {\n    if no() { return; }\n    proptest!(|(x in y)| {});\n}"));
        assert!(calls("#[test]\nfn t() { proptest::test_runner::TestRunner::default(); }"));
        assert!(!calls(
            "#[cases({ 1 })]\n#[test]\nfn t() {\n    // proptest!(|(x in y)| {})\n    helper(\"proptest!\");\n}"
        ));
    }

    #[test]
    fn an_ignored_test_is_known_by_its_attributes() {
        let ignored = |test: &str| is_ignored(&format!("// proob:x\n{test}"), 1);
        assert!(ignored("#[test]\n#[ignore = \"slow\"]\nfn t() {}"));
        assert!(ignored("#[cfg_attr(windows, ignore)]\n#[test]\nfn t() {}"));
        assert!(!ignored("/// ignore\n#[test]\nfn ignore() {}\n#[ignore]\nfn next() {}"));
    }

    #[test]
    fn a_label_whose_test_is_commented_out_is_a_problem() {
        let one = |text: &str| scan(&format!("// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA\n{text}")).tokens.remove(0).bound;
        for (gone, below) in [
            ("// #[test]\n// fn gone(v in any::<u8>()) {\n// }\n\n", "#[test]\nfn next() {"),
            ("/*\n#[test]\nfn gone() {}\n*/\n", "#[test]\nfn next() {"),
            ("//pub async fn gone<T>() {}\n", "#[tokio::test]\nasync fn next() {"),
            ("", "#[test]\n// fn gone() {}\nfn next() {"),
            ("", "#[test]\n#[cases(next)]\n// fn gone() {}\nfn next() {"),
            ("// #[kani::proof]\n// fn gone() {}\n", "#[kani::proof]\nfn next() {"),
        ] {
            let problem = TokenProblem::CommentedOut { removed: "gone".into(), next: "next".into() };
            assert_eq!(one(&format!("{gone}{below}")), Bound::Problem(problem), "{gone}{below}");
        }
        for comment in [
            "/// This fn checks (x); the fn below too.\n",
            "// fn names are long here\n",
            "// `fn gone()` was merged into this one.\n",
            "// #[test]\n",
            "// fn next(old: u8) {\n//     fn helper() {}\n// }\n",
        ] {
            let bound = one(&format!("{comment}\n#[test]\nfn next() {{"));
            assert!(matches!(&bound, Bound::Test { function, .. } if function == "next"), "{comment}: {bound:?}");
        }
    }

    #[test]
    fn finds_tokens_tests_and_module_paths() {
        let s = scan(FILE);
        let bound: Vec<&Bound> = s.tokens.iter().map(|t| &t.bound).collect();
        assert!(
            matches!(bound[0], Bound::Test { function, module_path, .. } if function == "holds" && module_path.is_empty())
        );
        assert!(
            matches!(bound[1], Bound::Test { function, module_path, .. } if function == "nested" && module_path == &["inner"])
        );
        assert!(matches!(bound[2], Bound::Problem(TokenProblem::NotATest { function }) if function == "not_a_test"));
        assert!(matches!(bound[3], Bound::Problem(TokenProblem::NotUlid { .. })));
        assert!(matches!(bound[4], Bound::Problem(TokenProblem::NoFunction)));
        assert_eq!(s.tokens.len(), 5);
    }

    #[test]
    fn finds_mod_declarations_with_cfg_and_path() {
        let s = scan(FILE);
        let names: Vec<(&str, bool, Option<&str>, Vec<String>)> = s
            .mods
            .iter()
            .map(|m| (m.name.as_str(), m.cfg_test, m.path_attr.as_deref(), m.module_path.clone()))
            .collect();
        assert_eq!(names[0], ("common", false, None, vec![]));
        assert_eq!(names[1], ("helpers", true, None, vec![]));
        assert_eq!(names[2], ("renamed", false, Some("x/y.rs"), vec![]));
        assert_eq!(names[3], ("deeper", true, None, vec!["inner".to_string()]));
        assert_eq!(s.mods.len(), 4);
    }

    #[test]
    fn cfg_kani_marks_a_mod_declaration_and_those_inside_an_inline_module() {
        let s = scan("#[cfg(kani)]\nmod a;\n#[cfg(kani)]\nmod v {\n    mod b;\n}\nmod c;\n");
        let kani: Vec<(&str, bool)> = s.mods.iter().map(|m| (m.name.as_str(), m.cfg_kani)).collect();
        assert_eq!(kani, vec![("a", true), ("b", true), ("c", false)]);
    }

    #[test]
    fn the_lines_of_each_outermost_cfg_kani_inline_module_are_kept() {
        let s = scan(
            "fn a() {}\n#[cfg(kani)]\nmod v {\n    mod w {\n        fn b() {}\n    }\n}\nmod c { fn d() {} }\n#[cfg(kani)]\nmod e { }\n",
        );
        assert_eq!(s.kani_spans, vec![(3, 7), (10, 10)]);
    }

    #[test]
    fn kani_harnesses_are_recognised_anywhere_and_win_over_test() {
        let text = r#"
// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA
#[kani::proof]
#[kani::unwind(4)]
fn bare() {}

mod checks {
    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHB
    #[cfg_attr(kani, kani::proof, kani::unwind(4))]
    fn gated() {}

    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHC
    #[test]
    #[cfg_attr(kani, kani::proof)]
    fn both() {}
}

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHD
#[cfg_attr(kani, kani::proof_for_contract(crate::f))]
fn contract() {}

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHE
#[cfg_attr(kani, kani::unwind(4))]
fn unwound_only() {}
"#;
        let bound: Vec<Bound> = scan(text).tokens.into_iter().map(|t| t.bound).collect();
        let kani = |b: &Bound| match b {
            Bound::Kani { harness, function, module_path, .. } => {
                Some((*harness, function.clone(), module_path.clone()))
            }
            _ => None,
        };
        assert_eq!(kani(&bound[0]), Some((Kani::Proof, "bare".into(), vec![])));
        assert_eq!(kani(&bound[1]), Some((Kani::Proof, "gated".into(), vec!["checks".into()])));
        assert_eq!(kani(&bound[2]), Some((Kani::Proof, "both".into(), vec!["checks".into()])));
        assert_eq!(kani(&bound[3]), Some((Kani::Contract, "contract".into(), vec![])));
        // Another Kani attribute alone does not make a harness.
        assert!(matches!(&bound[4], Bound::Problem(TokenProblem::NotATest { function }) if function == "unwound_only"));
        assert_eq!(bound.len(), 5);
    }

    #[test]
    fn a_label_binds_the_first_fn_after_its_attributes() {
        assert_eq!(fn_after("// proob:X\n#[cfg(any())]\n\n  /* é */ pub fn h() {}\n", 1), Some((4, 15)));
        assert_eq!(fn_after("// proob:X\n", 1), None);
        assert_eq!(fn_after("// proob:X\n#[cfg(any())] fn h() {}\nfn h() {}\n", 1), None, "read past");
    }

    #[test]
    fn a_line_is_a_harnesss_own_only_when_no_other_item_can_start_there() {
        let line = |text: &str| lone_fn_after(&format!("// proob:X\n{text}\n"), 1);
        // The three ways of the second review, and a macro given `pub` instead of `fn`.
        assert_eq!(line("#[cfg(any())]\nfn h() { a(); } #[cfg(all())] #[kani::proof] fn r#h() { b(); }"), None);
        assert_eq!(line("#[cfg(any())]\nfn h() { a(); } #[cfg(all())] #[kani::proof] fn\nh() { b(); }"), None);
        assert_eq!(line("#[cfg(all())] twin!(fn);\n#[cfg(any())]\nfn h() {\n}"), None);
        assert_eq!(line("#[cfg(any())]\nfn h() { a(); } twin!(pub);"), None);
        // Honest ones: attributes, qualifiers, a one-line body with a fn pointer, a closing module.
        assert_eq!(
            line("#[a([1])] #[b] // c\n#[kani::proof]\npub(crate) async fn h() {\n    a();\n} fn g() {}"),
            Some(4)
        );
        assert_eq!(line("fn h() { let f: fn(u8) = g; { f(1) } } } // end"), Some(2));
    }

    /// A quote or brace in a byte literal is no code. Read as code, `b'"'`
    /// turned the rest of the file inside out: what was code read as a string.
    #[test]
    fn a_byte_literal_is_blanked_like_a_char_literal() {
        assert_eq!(mask("[b'{', b'\\'', b'\"', b'x'] b\"}\" ab'c"), "[    ,      ,     ,     ]      ab'c");
        let text = "fn q() -> u8 { b'\"' }\nmod late;\n// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA\n#[test]\nfn t() {}\nconst S: &str = \"\n// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHB\n#[test]\nfn no() {}\n\";\n";
        let s = scan(text);
        let bound: Vec<&Bound> = s.tokens.iter().map(|t| &t.bound).collect();
        assert!(matches!(bound[..], [Bound::Test { function, .. }] if function == "t"), "{bound:?}");
        assert_eq!(s.mods.len(), 1);
    }

    #[test]
    fn masking_keeps_lines_aligned() {
        let text = "a \"x\ny\" b // c\n'{' /* d\ne */ f";
        let m = mask(text);
        assert_eq!(m.lines().count(), text.lines().count());
        assert_eq!(m, "a   \n   b //  \n        \n     f");
        // A comment-looking line inside a string is not a comment.
        let s = mask("let t = \"\n// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA\n\";");
        assert_eq!(s.lines().nth(1).map(str::trim), Some(""));
        assert_eq!(
            scan("let t = \"\n// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA\n\";\n#[test] // note\nfn f() {}\n").tokens,
            vec![]
        );
    }
}
