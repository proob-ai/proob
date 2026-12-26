//! One Go file, read for what discovery needs: binding tokens with the test
//! function each one sits above.
//!
//! `mask` blanks strings, runes and comments, keeping the `//` of a line
//! comment and the closing quote of a literal, so a token inside a block
//! comment or a raw string is not one. A token is a comment-only line
//! `// proob:<text>`; it binds the `func` that follows with only blank lines
//! and comments between, none of which declares another test.
use crate::go::rapid::MODULE;
use crate::{TokenProblem, commented_out, declaration};
use proob_facts::ulid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// 1-based line of the token comment.
    pub line: usize,
    pub bound: Result<Bound, TokenProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bound {
    pub id: u128,
    pub function: String,
}

const TOKEN_PREFIX: &str = "proob:";

pub fn scan(text: &str) -> Vec<Token> {
    let masked = mask(text);
    let lines: Vec<(&str, &str)> = text.lines().zip(masked.lines().map(str::trim)).collect();
    let token_at = |(orig, masked): &(&str, &str)| -> Option<String> {
        let comment = orig.trim().strip_prefix("//").filter(|_| *masked == "//")?;
        comment.trim_start().strip_prefix(TOKEN_PREFIX).map(|t| t.trim_end().to_string())
    };
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| {
            let label = token_at(line)?;
            let next =
                (i + 1..lines.len()).find(|&j| !matches!(lines[j].1, "" | "//") || token_at(&lines[j]).is_some());
            let bound = match ulid::decode(&label) {
                Err(error) => Err(TokenProblem::NotUlid { text: label, error }),
                Ok(id) => test_name(next.map_or("", |j| lines[j].1)).and_then(|function| {
                    let removed =
                        commented_out(text, &masked, i + 1..next.unwrap_or(i + 1), &function, |l| test_name(l).ok());
                    removed.map_or(Ok(Bound { id, function }), Err)
                }),
            };
            Some(Token { line: i + 1, bound })
        })
        .collect()
}

/// Whether the test whose token is on `line` calls rapid itself, under the name its file imports it by.
// shortcut: a dot import and a call in a helper function go unseen; the guide says so.
pub fn calls_rapid(text: &str, line: usize) -> bool {
    let import = format!("\"{MODULE}\"");
    let name = text.lines().find_map(|l| l.split_once(&import)).map(|(before, _)| before.trim());
    let name = name.map(|n| n.strip_prefix("import").unwrap_or(n).trim()).filter(|n| !n.is_empty()).unwrap_or("rapid");
    let masked = mask(text);
    let test = declaration(&masked, line);
    ["Check", "MakeCheck"].iter().any(|f| test.contains(&format!("{name}.{f}(")))
}

/// The test a masked line declares: `func TestXxx(t *testing.T) {`.
fn test_name(line: &str) -> Result<String, TokenProblem> {
    let Some(rest) = line.strip_prefix("func").filter(|r| r.starts_with([' ', '\t', '('])).map(str::trim_start) else {
        return Err(TokenProblem::NoGoFunction);
    };
    if rest.starts_with('(') {
        let name = rest.split_once(')').map_or("", |(_, after)| after.trim_start());
        return Err(TokenProblem::NotAGoTest {
            function: word(name),
            why: "it is a method (testify suites are not supported)",
        });
    }
    let function = word(rest);
    let refuse = |why| Err(TokenProblem::NotAGoTest { function: function.clone(), why });
    let after = rest[function.len()..].trim_start();
    if !function.is_ascii() {
        return refuse("its name is not ASCII, and proob passes only ASCII names to a tool");
    }
    // Go's own rule: `Testify` is no test.
    if !function.strip_prefix("Test").is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_lowercase())) {
        return refuse("`go test` runs only functions named `TestXxx`");
    }
    if after.starts_with('[') {
        return refuse("it has type parameters");
    }
    let parameter = after.strip_prefix('(').and_then(|p| p.split_once(')')).map(|(p, _)| p.trim());
    let kind = parameter.and_then(|p| p.split_whitespace().last()).and_then(|p| p.strip_prefix('*'));
    match kind {
        Some(t) if t == "T" || t.ends_with(".T") => Ok(function),
        _ => refuse("a test takes one parameter, `t *testing.T`, on the same line"),
    }
}

pub(super) fn word(text: &str) -> String {
    text.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect()
}

/// The text with strings, runes and comments replaced by spaces; newlines are
/// kept so lines align, a line comment keeps its `//`, and a literal ends in
/// its closing quote, so it still reads as an operand.
pub(crate) fn mask(text: &str) -> String {
    blanked(text, true)
}

/// `mask`, or with the strings and runes left as they are.
pub(crate) fn blanked(text: &str, strings: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let (keep, end) = if rest.starts_with("//") {
            ("//", rest.find('\n').unwrap_or(rest.len()))
        } else if let Some(comment) = rest.strip_prefix("/*") {
            ("", comment.find("*/").map_or(rest.len(), |i| i + 4))
        } else if c == '`' {
            ("", rest[1..].find('`').map_or(rest.len(), |i| i + 2))
        } else if c == '"' || c == '\'' {
            ("", quoted(rest, c))
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        };
        if !strings && c != '/' {
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        out.push_str(keep);
        out.extend(rest[keep.len()..end].chars().map(|c| if c == '\n' { '\n' } else { ' ' }));
        if keep.is_empty() && c != '/' {
            // In place of its last character, so that columns align too.
            out.pop();
            out.push(c);
        }
        rest = &rest[end..];
    }
    out
}

/// Where the literal that opens `text` ends: past its unescaped `quote`, or at the end of the line.
fn quoted(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        match c {
            '\n' => return i,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == quote => return i + 1,
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XGA";

    fn one(after: &str) -> Result<String, TokenProblem> {
        let mut tokens = scan(&format!("package p\n\n// proob:{ID}\n{after}"));
        assert_eq!(tokens.len(), 1, "{after}: {tokens:?}");
        assert_eq!(tokens[0].line, 3);
        tokens.remove(0).bound.map(|b| b.function)
    }

    #[test]
    fn a_label_binds_the_test_below_it() {
        for text in [
            "func TestX(t *testing.T) {\n",
            "func TestX(t *testing.T) {}",
            "// TestX says something.\n//\n/* more\nfunc helper(t *testing.T) */\n\nfunc TestX(tt *testing.T) {\n",
            "func TestX(*testing.T) {\r\n",
        ] {
            assert_eq!(one(text), Ok("TestX".to_string()), "{text}");
        }
        assert_eq!(one("func Test_x9(t *testing.T) {"), Ok("Test_x9".to_string()));
        assert_eq!(scan(&format!("//proob:{ID}\nfunc TestX(t *testing.T) {{")).len(), 1, "without the space");
    }

    #[test]
    fn a_label_above_anything_else_is_a_problem() {
        for text in ["", "var x = 1\nfunc TestX(t *testing.T) {", "}\nfunc TestX(t *testing.T) {", "function()"] {
            assert_eq!(one(text), Err(TokenProblem::NoGoFunction), "{text}");
        }
        for (text, name) in [
            ("func (s *Suite) TestX() {", "TestX"),
            ("func helper(t *testing.T) {", "helper"),
            ("func Testify(t *testing.T) {", "Testify"),
            ("func TestMain(m *testing.M) {", "TestMain"),
            ("func BenchmarkX(b *testing.B) {", "BenchmarkX"),
            ("func FuzzX(f *testing.F) {", "FuzzX"),
            ("func TestX[T any](t *testing.T) {", "TestX"),
            ("func TestX() {", "TestX"),
            ("func TestX(", "TestX"),
            ("func TestÜ(t *testing.T) {", "TestÜ"),
        ] {
            match one(text) {
                Err(TokenProblem::NotAGoTest { function, .. }) => assert_eq!(function, name, "{text}"),
                other => panic!("{text}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_label_whose_test_is_commented_out_is_a_problem() {
        for comment in [
            "// func TestGone(t *testing.T) {\n//\tcheck(t)\n// }\n\n",
            "//func TestGone(t *testing.T) {}\n",
            "// TestGone says something.\n// func TestGone(t *testing.T) {\n",
            "/*\nfunc TestGone(t *testing.T) {\n}\n*/\n",
            "/* func TestGone(t *testing.T) {} */\n",
        ] {
            let gone = TokenProblem::CommentedOut { removed: "TestGone".into(), next: "TestX".into() };
            assert_eq!(one(&format!("{comment}func TestX(t *testing.T) {{")), Err(gone), "{comment}");
        }
        let old = "// func TestX(t *testing.T) { old(t) }\nfunc TestX(t *testing.T) {";
        assert_eq!(one(old), Ok("TestX".to_string()), "an old version of the same test");
        let after = "func TestX(t *testing.T) {\n}\n\n// func TestGone(t *testing.T) {\n";
        assert_eq!(one(after), Ok("TestX".to_string()), "a comment below the test");
    }

    #[test]
    fn only_the_tests_own_source_says_that_it_calls_rapid() {
        let calls = |import: &str, body: &str| {
            let after = "func helper(t *testing.T) { rapid.Check(t, r.Check(t)) }";
            calls_rapid(
                &format!("import {import}\n// proob:{ID}\nfunc TestX(t *testing.T) {{\n{body}\n}}\n{after}\n"),
                2,
            )
        };
        let usual = "\"pgregory.net/rapid\"";
        assert!(calls(usual, "\tif no() {\n\t\treturn\n\t}\n\trapid.Check(t, f)"));
        assert!(calls(usual, "for _, c := range cs { t.Run(c, rapid.MakeCheck(f)) }"));
        assert!(calls("(\n\tr \"pgregory.net/rapid\"\n)", "r.Check(t, f)"));
        assert!(!calls(usual, "// rapid.Check(t, f)\n\thelper(t)\n\t_ = \"} rapid.Check(\""));
    }

    #[test]
    fn two_labels_and_a_broken_one_are_problems() {
        let two = scan(&format!("// proob:{ID}\n// proob:{ID}\nfunc TestX(t *testing.T) {{"));
        assert_eq!(two[0].bound, Err(TokenProblem::NoGoFunction));
        assert!(two[1].bound.is_ok());
        let versioned = scan(&format!("// proob:{ID}:v2\nfunc TestX(t *testing.T) {{"));
        assert!(matches!(versioned[0].bound, Err(TokenProblem::NotUlid { .. })), "{versioned:?}");
    }

    #[test]
    fn a_label_in_a_string_or_a_block_comment_is_ignored() {
        let decoy = format!("// proob:{ID}\nfunc TestX(t *testing.T) {{");
        for text in [format!("/*\n{decoy}\n*/"), format!("var s = `\n{decoy}\n`"), format!("x := 1 // proob:{ID}")] {
            assert_eq!(scan(&text), vec![], "{text}");
        }
        let after_quotes = format!("var a, b = '\"', \"\\\"`/*\"\n{decoy}");
        assert_eq!(scan(&after_quotes).len(), 1, "a quote in a rune or a string opens nothing");
    }
}
