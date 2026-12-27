//! One source file of a verified crate, read for what the Verus adapter
//! needs: binding tokens with the `verus!` item each one sits above, every
//! `fn` item inside a `verus!` block with its mode, and the inline modules
//! around them. File-level `mod` declarations come from the Rust scanner,
//! which shares the masking pass (`rust::scan::mask`).
//!
//! A token is a comment-only line `// proob:<text>` at item position: at the
//! brace depth where the enclosing file, `verus!` block, inline `mod`, or
//! `impl`/`trait` block holds its items. It binds the first item that follows
//! with only blank lines, comments, and attributes between, none of the
//! comments declaring another `fn`. The item must be
//! a `fn` (exec by default, or `proof fn`, or `spec fn`) and must sit inside
//! a `verus! { … }` block: outside one, Verus does not verify it, so there is
//! nothing a proof could be evidence of. A `// proob:` comment inside a
//! function body is not above an item and is left alone (proob's own
//! `// verify-negative-anchor` in `proob-core` is one, and so would a `proob:` one be).
use crate::rust::scan::{ModShape, declared_fn, in_name, is_space, mask, mod_decl};
use crate::{TokenProblem, commented_out};
use proob_facts::ulid;

/// What Verus makes of a `fn`: executable code (proof obligations from its
/// `ensures`), a proof (a lemma), or a specification (a definition).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Exec,
    Proof,
    Spec,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Exec => "exec fn",
            Mode::Proof => "proof fn",
            Mode::Spec => "spec fn",
        }
    }
}

/// A `fn` inside a `verus!` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub mode: Mode,
    /// Inline modules enclosing the item, outermost first.
    pub module_path: Vec<String>,
    /// 1-based line of the item's header (the line holding `fn`).
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bound {
    Item { id: u128, item: Item },
    Problem(TokenProblem),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// 1-based line of the token comment.
    pub line: usize,
    pub bound: Bound,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scan {
    pub tokens: Vec<Token>,
    /// Every `fn` inside a `verus!` block, bound or not, in source order.
    pub items: Vec<Item>,
}

pub fn scan(text: &str) -> Scan {
    let masked = mask(text);
    let mut state = State::default();
    for (i, (orig, m)) in text.lines().zip(masked.lines()).enumerate() {
        state.line(i + 1, orig, m);
    }
    let mut scan = state.finish();
    for token in &mut scan.tokens {
        if let Bound::Item { item, .. } = &token.bound
            && let Some(problem) = commented_out(text, &masked, token.line..item.line - 1, &item.name, declared_fn)
        {
            token.bound = Bound::Problem(problem);
        }
    }
    scan
}

const TOKEN_PREFIX: &str = "proob:";

/// A block whose braces hold items.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Block {
    Verus,
    Mod(String),
    /// `impl` or `trait`: methods are items too.
    Items,
}

#[derive(Debug)]
struct Frame {
    depth: usize,
    block: Block,
}

#[derive(Debug, Default)]
struct State {
    depth: usize,
    /// The open item blocks, outermost first.
    frames: Vec<Frame>,
    /// A block header was seen on the current line; its `{` opens it.
    pending: Option<Block>,
    token: Option<(usize, String)>,
    tokens: Vec<Token>,
    items: Vec<Item>,
}

struct Header {
    name: String,
    mode: Mode,
}

impl State {
    fn module_path(&self) -> Vec<String> {
        self.frames
            .iter()
            .filter_map(|f| match &f.block {
                Block::Mod(name) => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    fn in_verus(&self) -> bool {
        self.frames.iter().any(|f| f.block == Block::Verus)
    }

    /// The depth at which the innermost open block holds its items.
    fn item_depth(&self) -> usize {
        self.frames.last().map_or(0, |f| f.depth)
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
        if m.starts_with("#![") || m.starts_with("#[") {
            // An attribute is not an item, but verusfmt wraps a long
            // `assert forall … by {` so that a continuation line begins with
            // `#[trigger] …) … by {`: its braces still count, or the enclosing
            // `verus!` frame closes early and every later item reads as
            // outside it.
            self.braces(m);
            return;
        }
        self.item(n, m);
    }

    /// A comment-only or blank line: a token when it is `// proob:…` at
    /// item position.
    fn comment_or_blank(&mut self, n: usize, orig: &str) {
        let Some(rest) = orig.strip_prefix("//") else { return };
        if rest.starts_with('/') || rest.starts_with('!') || self.depth != self.item_depth() {
            return;
        }
        let Some(text) = rest.trim_start().strip_prefix(TOKEN_PREFIX) else { return };
        self.flush(n, None);
        self.token = Some((n, text.trim_end().to_string()));
    }

    fn item(&mut self, n: usize, masked: &str) {
        let header = fn_header(masked);
        self.flush(n, header.as_ref());
        if let Some(h) = header
            && self.in_verus()
        {
            self.items.push(Item { name: h.name, mode: h.mode, module_path: self.module_path(), line: n });
        }
        self.pending = block_header(masked);
        self.braces(masked);
    }

    /// Resolves the pending token against the item line that follows it.
    fn flush(&mut self, n: usize, header: Option<&Header>) {
        let Some((line, text)) = self.token.take() else { return };
        let bound = match (ulid::decode(&text), header, self.in_verus()) {
            (Err(error), _, _) => Bound::Problem(TokenProblem::NotUlid { text, error }),
            (Ok(_), None, _) => Bound::Problem(TokenProblem::NoVerusItem),
            (Ok(_), Some(h), false) => Bound::Problem(TokenProblem::OutsideVerus { function: h.name.clone() }),
            (Ok(id), Some(h), true) => Bound::Item {
                id,
                item: Item { name: h.name.clone(), mode: h.mode, module_path: self.module_path(), line: n },
            },
        };
        self.tokens.push(Token { line, bound });
    }

    fn braces(&mut self, masked: &str) {
        for c in masked.chars() {
            match c {
                '{' => {
                    self.depth += 1;
                    if let Some(block) = self.pending.take() {
                        self.frames.push(Frame { depth: self.depth, block });
                    }
                }
                '}' => {
                    if self.frames.last().is_some_and(|f| f.depth == self.depth) {
                        self.frames.pop();
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
                _ => {}
            }
        }
    }

    fn finish(mut self) -> Scan {
        self.flush(0, None);
        Scan { tokens: self.tokens, items: self.items }
    }
}

/// The block an item line opens, when it opens one that holds items:
/// `verus! {`, an inline `mod name {`, or an `impl`/`trait` block (whose
/// `{` may be on a later line).
fn block_header(masked: &str) -> Option<Block> {
    if masked.starts_with("verus!") {
        return Some(Block::Verus);
    }
    if let Some((name, ModShape::Inline)) = mod_decl(masked) {
        return Some(Block::Mod(name));
    }
    let mut words = masked.split_whitespace().skip_while(|w| w.starts_with("pub") || *w == "unsafe" || *w == "default");
    matches!(words.next(), Some(w) if w == "impl" || w.starts_with("impl<") || w == "trait").then_some(Block::Items)
}

/// `[pub[(…)]] [open|closed|uninterp|broadcast|const|unsafe] [spec|proof|exec] fn name`.
fn fn_header(masked: &str) -> Option<Header> {
    let at = fn_keyword(masked)?;
    let before: Vec<&str> = masked[..at].split_whitespace().collect();
    if before.iter().any(|w| matches!(*w, "impl" | "trait" | "type" | "let" | "struct" | "enum" | "use" | "=")) {
        return None;
    }
    let name: String = masked[at + 2..].trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let mode = if before.contains(&"spec") {
        Mode::Spec
    } else if before.contains(&"proof") || before.contains(&"axiom") {
        Mode::Proof
    } else {
        Mode::Exec
    };
    Some(Header { name, mode })
}

/// The byte offset of the first `fn` keyword on an item line.
pub(crate) fn fn_keyword(masked: &str) -> Option<usize> {
    let bytes = masked.as_bytes();
    masked.match_indices("fn").map(|(at, _)| at).find(|&at| {
        let before_ok = at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
        before_ok && masked[at + 2..].starts_with(char::is_whitespace)
    })
}

/// Attributes that leave what they stand on as it is written: the
/// compiler's own, and those of the tools in `TOOLS`.
/// shortcut: goes by name, so a macro imported under one of these names, or
/// as `verus`, passes; ask rustc what a name resolves to if that ever matters.
const INERT: [&str; 33] = [
    "allow",
    "automatically_derived",
    "cfg",
    "cold",
    "coverage",
    "crate_name",
    "crate_type",
    "deny",
    "deprecated",
    "doc",
    "expect",
    "export_name",
    "feature",
    "forbid",
    "inline",
    "link_section",
    "macro_use",
    "must_use",
    "no_builtins",
    "no_implicit_prelude",
    "no_main",
    "no_mangle",
    "no_std",
    "non_exhaustive",
    "path",
    "recursion_limit",
    "target_feature",
    "track_caller",
    "trigger",
    "type_length_limit",
    "via_fn",
    "warn",
    "windows_subsystem",
];
const TOOLS: [&str; 6] = ["clippy", "diagnostic", "rustfmt", "verifier", "verus", "verusfmt"];
const VERUS_MACRO: [&str; 2] = ["verus", "vstd::prelude::verus"];

/// Words an item can start with. After a `}` any other one may go on with the
/// header it is in, as `where` does in `impl T for m!{} where`.
const STARTS: [&str; 30] = [
    "assume_specification",
    "async",
    "auto",
    "axiom",
    "broadcast",
    "closed",
    "const",
    "default",
    "enum",
    "exec",
    "extern",
    "fn",
    "ghost",
    "global",
    "impl",
    "macro_rules",
    "mod",
    "open",
    "proof",
    "pub",
    "spec",
    "static",
    "struct",
    "tracked",
    "trait",
    "type",
    "uninterp",
    "union",
    "unsafe",
    "use",
];

/// The code in one pair of brackets, or in the file, up to where the walk is.
#[derive(Default)]
struct Level {
    /// Where the header of the item being read starts.
    start: usize,
    /// The first macro among its own `#![…]` attributes.
    inner: Option<String>,
}

/// The macro, as written, that the item at `at` (1-based line and column) is
/// handed to: an attribute on it or on a block or file around it, or a macro
/// call around it. Such a macro can leave the item out of the proof and put
/// another at its place, and the verifier's log cannot tell the two apart.
/// What this cannot read counts as a macro, never as none.
pub fn rewriter(text: &str, at: (usize, usize)) -> Option<String> {
    // A first line that is no Rust can hold a quote, and `mask` would read on from there.
    let top = text.trim_start_matches('\u{FEFF}').trim_start();
    if let Some(mark) = ["#!", "---"].into_iter().find(|m| top.starts_with(m))
        && !top[mark.len()..].trim_start().starts_with('[')
    {
        return Some(mark.to_string());
    }
    let masked = mask(text).replace("//", "  ").replace(is_space_not_newline, " ");
    let line_start: usize = masked.split_inclusive('\n').take(at.0 - 1).map(|l| l.chars().count()).sum();
    let code: Vec<char> = masked.chars().take(line_start + at.1 - 1).collect();
    let written = |from: usize, to: usize| code[from..to].iter().collect::<String>();
    let mut level = Level::default();
    let mut around: Vec<(Level, usize)> = Vec::new();
    for (i, c) in code.iter().enumerate() {
        match c {
            '{' | '(' | '[' => around.push((std::mem::replace(&mut level, Level { start: i + 1, inner: None }), i)),
            '}' | ')' | ']' => {
                let Some((outer, open)) = around.pop() else { continue };
                level = outer;
                if *c == '}' && item_starts(&code[i + 1..]) {
                    level.start = i + 1;
                }
                // `#![…]` with nothing before it in its block; one inside a header is part of that.
                let mut before = (level.start..open).rev().filter(|at| !code[*at].is_whitespace());
                let hash = (*c == ']' && before.next().is_some_and(|at| code[at] == '!')).then(|| before.next());
                if hash.flatten().is_some_and(|at| code[at] == '#') && before.next().is_none() {
                    level.inner =
                        level.inner.or_else(|| active(&written(open + 1, i)).map(|name| format!("#![{name}]")));
                    level.start = i + 1;
                }
            }
            ';' => level.start = i + 1,
            _ => {}
        }
    }
    around
        .into_iter()
        .chain([(level, code.len())])
        .find_map(|(level, to)| level.inner.or_else(|| macro_in(&written(level.start, to))))
}

fn is_space_not_newline(c: char) -> bool {
    is_space(c) && c != '\n'
}

/// Whether what follows a `}` is a new item or nothing, and not the rest of a header.
fn item_starts(rest: &[char]) -> bool {
    let mut rest = rest.iter().skip_while(|c| c.is_whitespace()).peekable();
    let mut word = String::new();
    while let Some(c) = rest.next_if(|c| in_name(**c)) {
        word.push(*c);
    }
    match rest.find(|c| !c.is_whitespace()) {
        None => true,
        Some(c) if word.is_empty() => matches!(c, '#' | '}'),
        Some(c) => *c == '!' || STARTS.contains(&word.as_str()),
    }
}

/// The first macro in an item's header: an attribute that is not inert, or a call other than `verus!`.
fn macro_in(header: &str) -> Option<String> {
    let mut rest = header;
    let mut plain = String::new();
    while let Some((before, after)) = rest.split_once('#') {
        if let Some(raw) = before.strip_suffix('r').filter(|b| !b.ends_with(in_name))
            && after.starts_with(in_name)
        {
            plain.push_str(raw); // `r#name` is `name`
            rest = after;
            continue;
        }
        plain.push_str(before);
        let inner = after.trim_start();
        let Some(inner) = inner.strip_prefix('!').unwrap_or(inner).trim_start().strip_prefix('[') else {
            return Some("#".to_string());
        };
        let end = top_level(inner, ']').unwrap_or(inner.len());
        if let Some(name) = active(&inner[..end]) {
            return Some(format!("#[{name}]"));
        }
        rest = inner.get(end + 1..).unwrap_or("");
    }
    plain.push_str(rest);
    plain.match_indices('!').filter(|(i, _)| !plain[i + 1..].starts_with('=')).find_map(|(i, _)| {
        let name = path_before(&plain[..i]);
        (!name.is_empty() && !VERUS_MACRO.contains(&name.trim_start_matches("::"))).then(|| format!("{name}!"))
    })
}

/// The path `text` ends in, without the spaces that may stand around its `::`.
fn path_before(text: &str) -> String {
    let mut path = String::new();
    let mut rest = text.trim_end();
    loop {
        let start =
            rest.rfind(|c: char| !in_name(c)).map_or(0, |i| i + rest[i..].chars().next().map_or(0, char::len_utf8));
        path.insert_str(0, &rest[start..]);
        match rest[..start].trim_end().strip_suffix("::") {
            Some(before) if start < rest.len() => {
                path.insert_str(0, "::");
                rest = before.trim_end();
            }
            _ => return path,
        }
    }
}

/// The path of the attribute if it can change its item, or of the first such
/// one in a `cfg_attr`. The whole of what stands before the arguments must be
/// a known name: a part of one is another macro's.
fn active(attribute: &str) -> Option<String> {
    let end = attribute.find(['(', '[', '{', '=']).unwrap_or(attribute.len());
    let path: String = attribute[..end].split_whitespace().collect();
    if path == "cfg_attr" || path == "unsafe" {
        let Some(mut rest) = attribute[end..].trim_end().strip_prefix('(').and_then(|r| r.strip_suffix(')')) else {
            return Some(path);
        };
        let mut first = path == "cfg_attr"; // the condition
        loop {
            let comma = top_level(rest, ',');
            let one = &rest[..comma.unwrap_or(rest.len())];
            if !std::mem::take(&mut first)
                && !one.trim().is_empty()
                && let Some(name) = active(one)
            {
                return Some(if path == "cfg_attr" { format!("cfg_attr(…, {name})") } else { name });
            }
            rest = &rest[comma? + 1..];
        }
    }
    let tool = path.split("::").next().is_some_and(|first| TOOLS.contains(&first));
    (!tool && !INERT.contains(&path.as_str())).then_some(path)
}

/// The byte offset of the first `wanted` outside any bracket opened in `text`.
fn top_level(text: &str, wanted: char) -> Option<usize> {
    let mut depth = 0usize;
    text.char_indices().find_map(|(i, c)| {
        if depth == 0 && c == wanted {
            return Some(i);
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_macro_that_is_handed_the_item_is_named_and_others_are_not() {
        let named = |text: &str| {
            let (line, l) = text.lines().enumerate().find(|(_, l)| l.contains("fn run")).expect("fn run");
            rewriter(text, (line + 1, l.find("fn run").expect("fn run") + 1))
        };
        for (text, name) in [
            ("verus! {\n#[twin::twin]\nimpl A {\npub fn run() {}\n}\n}", "#[twin::twin]"),
            ("verus! {\n#[inline]\n#[twin(a, \"]\")]\npub fn run() {}\n}", "#[twin]"),
            ("verus! {\npub struct A; #[twin] impl A<{ 1 }> {\nfn run() {}\n}\n}", "#[twin]"),
            ("#[twin]\nmod m {\nverus! {\nfn run() {}\n}\n}", "#[twin]"),
            ("verus! {\n#[\n  twin\n]\nimpl A {\nfn run() {}\n}\n}", "#[twin]"),
            ("verus! {\n#[cfg_attr(all(a, b), inline, twin(x))]\nfn run() {}\n}", "#[cfg_attr(…, twin)]"),
            ("twin! {\nverus! {\nfn run() {}\n}\n}", "twin!"),
            ("t::twin!(\nverus! {\nfn run() {}\n}\n);", "t::twin!"),
            ("twin::verus! {\nverus! {\nfn run() {}\n}\n}", "twin::verus!"),
            ("t :: verus // c\n! {\nverus! {\nfn run() {}\n}\n}", "t::verus!"),
            ("verus! {\n# // c\n[twin]\nfn run() {}\n}", "#[twin]"),
            ("#![twin::twin]\nuse a::b;\nverus! {\nfn run() {}\n}", "#![twin::twin]"),
            ("mod m {\n#![allow(x)]\n#![twin]\nfn a() {}\nverus! {\nfn run() {}\n}\n}", "#![twin]"),
            // Names that only begin or end like a trusted one.
            ("verus! {\n#[allow\u{338}]\nfn run() {}\n}", "#[allow\u{338}]"),
            ("verus! {\n#[verifier\u{338}::external]\nfn run() {}\n}", "#[verifier\u{338}::external]"),
            ("a\u{338}verus! {\nverus! {\nfn run() {}\n}\n}", "a\u{338}verus!"),
            ("verus\u{338}! {\nverus! {\nfn run() {}\n}\n}", "verus\u{338}!"),
            ("twin::r#verus! {\nverus! {\nfn run() {}\n}\n}", "twin::verus!"),
            ("verus! {\n#[r#allow]\nfn run() {}\n}", "#[r#allow]"),
            // White space of Rust's that `char::is_whitespace` does not know.
            ("verus! {\n#\u{200E}[twin]\nfn run() {}\n}", "#[twin]"),
            ("#\u{200E}![twin]\nuse a;\nverus! {\nfn run() {}\n}", "#![twin]"),
            // Braces and `#![…]` inside a header do not end it.
            ("verus! {\n#[twin]\nimpl T for m!{ A } {\nfn run() {}\n}\n}", "#[twin]"),
            ("verus! {\n#[twin]\nimpl T for m!{ A } where A: B {\nfn run() {}\n}\n}", "#[twin]"),
            (
                "verus! {\n#[twin]\nfn f() requires { 1 } == 1, forall|x| #![trigger g(x)] g(x) {\nimpl A {\nfn run() {}\n}\n}\n}",
                "#[twin]",
            ),
            // An `r` that ends a lifetime, a suffix or a raw name starts no raw string.
            ("m!('r\"\\\" \");\nverus! {\n#[twin]\nfn run() {}\n}\n// \"", "#[twin]"),
            ("m!(\"\"r\"\\\" \");\nverus! {\n#[twin]\nfn run() {}\n}\n// \"", "#[twin]"),
            ("m!(r#r\"\\\" \");\nverus! {\n#[twin]\nfn run() {}\n}\n// \"", "#[twin]"),
            ("m!('a\u{338}r\"\\\" \");\nverus! {\n#[twin]\nfn run() {}\n}\n// \"", "#[twin]"),
            ("#!/bin/x \"\nverus! {\n#[twin]\nfn run() {}\n}\n// \"", "#!"),
            ("verus! {\n#[cfg_attr[a, twin]]\nfn run() {}\n}", "#[cfg_attr]"),
            ("verus! {\n#[unsafe(twin)]\nfn run() {}\n}", "#[twin]"),
            ("macro_rules! m { ($t:ident) => { verus! {\nimpl $t {\nfn run() {}\n}\n} } }", "macro_rules!"),
        ] {
            assert_eq!(named(text).as_deref(), Some(name), "{text}");
        }
        for text in [
            "verus! {\n#[twin]\nimpl B { fn other() {} }\n#[twin]\nstruct S;\nimpl A {\nfn run() {}\n}\n}",
            "vstd::prelude::verus! {\n#[verifier::loop_isolation(false)]\n#[cfg_attr(a, inline, verifier::opaque)]\n/// #[twin]\npub(crate) fn run() {}\n}",
            "#![no_std]\n#![cfg_attr(not(test), no_main)]\n#![feature(a)]\nmod m {\nverus! {\nfn run() {}\n}\n}",
            "mod n {\n#![twin]\n}\nverus! {\nfn f() -> ! { loop {} }\nimpl A {\nfn g() requires !x, { a!{} }\nfn run() {}\n}\n}",
            "verus! {\n#[twin]\nstruct S { a: u8 }\npub fn é() {}\n#[unsafe(no_mangle)]\nfn run() {}\n}",
            "verus! {\n#[twin]\nenum E { A }\ntwin! { a }\nopen spec fn g() -> bool { true }\nimpl r#A<{ 1 }> {\nfn run() {}\n}\n}",
            "twin!(a);\n#[macro_use]\nmod m {\nverus! {\nfn a() { assert!(b != c); }\n#[must_use]\nfn run() {}\n}\n}",
        ] {
            assert_eq!(named(text), None, "{text}");
        }
    }

    const FILE: &str = r##"
use vstd::prelude::*;

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA
pub fn outside() -> u32 { 1 }

verus! {

/// `x` brought into `[lo, hi]`; the string "verus! {" and the char '}' are not code.
// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHB
pub fn clamp(x: i32, lo: i32, hi: i32) -> (r: i32)
    requires lo <= hi,
    ensures lo <= r <= hi,
{
    // proob:verify-negative-anchor
    let _s = "verus! {"; let _c = '}';
    if x < lo { lo } else if x > hi { hi } else { x }
}

impl Wrapper {
    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHG
    pub fn get(&self) -> (r: u32) ensures r == self.0 { self.0 }
}

pub open spec fn small(n: nat) -> bool { n < 8 }

mod inner {
    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHC
    #[verifier::opaque]
    pub proof fn lemma_small() ensures small(1) {}
}

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHD
pub struct NotAFunction { pub x: u32 }

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHE:v2
pub fn versioned() {}

} // verus!

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHF
"##;

    #[test]
    fn items_and_tokens_inside_and_outside_verus_blocks() {
        let s = scan(FILE);
        let names: Vec<(&str, Mode, Vec<String>)> =
            s.items.iter().map(|i| (i.name.as_str(), i.mode, i.module_path.clone())).collect();
        assert_eq!(
            names,
            vec![
                ("clamp", Mode::Exec, vec![]),
                ("get", Mode::Exec, vec![]),
                ("small", Mode::Spec, vec![]),
                ("lemma_small", Mode::Proof, vec!["inner".to_string()]),
                ("versioned", Mode::Exec, vec![]),
            ]
        );
        let bound: Vec<&Bound> = s.tokens.iter().map(|t| &t.bound).collect();
        assert!(matches!(bound[0], Bound::Problem(TokenProblem::OutsideVerus { function }) if function == "outside"));
        assert!(matches!(bound[1], Bound::Item { item, .. } if item.name == "clamp" && item.line == 11));
        assert!(
            matches!(bound[2], Bound::Item { item, .. } if item.name == "get" && item.module_path.is_empty()),
            "a method is an item"
        );
        assert!(
            matches!(bound[3], Bound::Item { item, .. } if item.name == "lemma_small" && item.module_path == ["inner"])
        );
        assert!(matches!(bound[4], Bound::Problem(TokenProblem::NoVerusItem)));
        assert!(matches!(bound[5], Bound::Problem(TokenProblem::NotUlid { .. })));
        assert!(matches!(bound[6], Bound::Problem(TokenProblem::NoVerusItem)));
        assert_eq!(s.tokens.len(), 7, "the comment inside clamp's body is not a token");
        assert_eq!(s.tokens[1].line, 10);
    }

    #[test]
    fn a_label_whose_item_is_commented_out_is_a_problem() {
        let one = |comment: &str| {
            let text = format!("verus! {{\n// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA\n{comment}\npub fn next() {{}}\n}}");
            scan(&text).tokens.remove(0).bound
        };
        for gone in
            ["// pub fn gone(x: u8)\n//     ensures x == x,\n// {}\n", "// pub open spec fn gone() -> bool { true }"]
        {
            let problem = TokenProblem::CommentedOut { removed: "gone".into(), next: "next".into() };
            assert_eq!(one(gone), Bound::Problem(problem), "{gone}");
        }
        assert!(matches!(one("/// The proof fn below (a lemma)."), Bound::Item { .. }));
    }

    /// verusfmt's layout of a long `assert forall … by {`: the continuation
    /// line opens with `#[trigger]` and ends with the block's `{`. The brace
    /// must count, or the item after the lemma reads as outside `verus!`.
    #[test]
    fn a_trigger_continuation_line_keeps_the_verus_frame_open() {
        let text = r##"
verus! {

proof fn lemma(s: Seq<u8>)
    ensures forall|i: int| 0 <= i < s.len() ==> s[i] == s[i],
{
    assert forall|i: int, j: int|
        0 <= i < s.len() && 0 <= j < s.len() && i != j implies (#[trigger] s[i]) == (
    #[trigger] s[j]) by {
    }
}

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA
pub fn after(x: u8) -> (r: u8) ensures r == x { x }

} // verus!
"##;
        let s = scan(text);
        assert_eq!(s.tokens.len(), 1);
        assert!(
            matches!(&s.tokens[0].bound, Bound::Item { item, .. } if item.name == "after"),
            "{:?}",
            s.tokens[0].bound
        );
    }

    #[test]
    fn headers_read_modes_and_skip_non_items() {
        assert!(matches!(fn_header("pub(crate) open spec fn f(x: int) -> int"), Some(Header { mode: Mode::Spec, .. })));
        assert!(matches!(fn_header("broadcast proof fn lemma_x()"), Some(Header { mode: Mode::Proof, .. })));
        assert!(
            matches!(fn_header("pub const fn k() -> u8 { 1 }"), Some(Header { name, mode: Mode::Exec }) if name == "k")
        );
        assert!(fn_header("let f: fn(u32) -> u32 = id;").is_none());
        assert!(fn_header("impl Trait for X { fn m() {} }").is_none());
        assert!(fn_header("type F = fn();").is_none());
    }
}
