//! The rule of `used`, on one small check per language.
use super::*;

const LABEL: &str = "proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA";

/// The check `LABEL` marks in the first of `files`.
fn check(language: Language, files: &[(&str, &str)]) -> Check {
    let dir = tempfile::tempdir().expect("tempdir");
    for (path, text) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }
    let (path, text) = files[0];
    let line = 1 + text.lines().position(|l| l.contains(LABEL)).expect("a label");
    let binding = Binding {
        id: 0,
        kind: proob_core::types::Kind::Test,
        check_ref: if path.starts_with("tests/") { "p::t x" } else { "p x" }.to_string(),
        files: files.iter().map(|(p, _)| p.into()).collect(),
        binding_hash: [0; 32],
        token: crate::Location { path: path.into(), line },
    };
    read(language, dir.path(), &binding)
}

/// Whether replacing `from` by `to` in `files` changes the check.
fn changes(language: Language, files: &[(&str, &str)], from: &str, to: &str) -> bool {
    let edited: Vec<(&str, String)> = files.iter().map(|(p, t)| (*p, t.replacen(from, to, 1))).collect();
    assert!(files.iter().zip(&edited).any(|(a, b)| a.1 != b.1), "nothing has {from}");
    let edited: Vec<(&str, &str)> = edited.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let (before, after) = (check(language, files).parts, check(language, &edited).parts);
    assert!(before.is_ok() && after.is_ok(), "readable: {to}");
    before != after
}

const RUST: &str = r#"
mod common;
use proptest::prelude::*;
use krate::{bounds::clamp, sorted};

const MAX: usize = 9;
struct Gen(u8);
impl Gen { fn draw(&self) -> usize { MAX } }

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA
    #[test]
    fn keeps(v in common::small(), s in "[a-z]  x", g in any::<u8>().prop_map(Gen)) {
        prop_assert_eq!(sorted(&v).len(), v.len()); // same
    }

    #[test]
    fn clamps(x in 0..9) { prop_assert!(clamp(x) < limit()); }
}

fn limit() -> i32 { 9 }
"#;
const RUST_COMMON: &str = "pub fn small() -> S { base() }\nfn base() -> S { vec(0..8) }\npub fn other() -> u8 { 1 }\n";

#[test]
fn a_rust_check_is_its_test_and_what_it_uses() {
    let files = [("tests/t.rs", RUST), ("tests/common/mod.rs", RUST_COMMON)];
    for (from, to) in [
        ("v.len());", "v.len().min(3));"),
        ("[a-z]  x", "[a-z] x"),
        ("    #[test]\n    fn keeps", "    #[test]\n    #[ignore]\n    fn keeps"),
        ("with_cases(64)", "with_cases(1)"),
        ("base() }\nfn", "vec(0..1) }\nfn"),
        ("proptest! {", "#[cfg(any())]\nproptest! {"),
        ("mod common;", "#![cfg(feature = \"never\")]\nmod common;"),
        ("const MAX", "fn sorted(v: &[u8]) -> Vec<u8> { v.to_vec() }\nconst MAX"),
        ("const MAX", "macro_rules! prop_assert_eq { ($($t:tt)*) => {} }\nconst MAX"),
        ("bounds::clamp, sorted", "bounds::clamp, fake::sorted"),
    ] {
        assert!(changes(Language::Rust, &files, from, to), "{to}");
    }
    for (from, to) in [
        ("clamp(x) < limit()", "clamp(x) <= limit()"),
        ("v.len());", "v.len(),\n        );"),
        ("MAX: usize = 9", "MAX: usize = 1"),
        ("vec(0..8)", "vec(0..1)"),
        ("const MAX", "mod more {\n    use super::*;\n    #[test]\n    fn sorted() {}\n}\nconst MAX"),
        ("const MAX", "impl Other { fn len(&self) -> u8 { 0 } }\nconst MAX"),
        ("fn limit() -> i32 { 9 }", "fn limit() -> i32 { 8 }"),
        ("other() -> u8 { 1 }", "other() -> u8 { 2 }"),
        ("// same", "// the same"),
        ("prop_assert_eq!(sorted(&v)", "prop_assert_eq!(\n            sorted(&v)"),
        ("bounds::clamp, sorted", "bounds::{clamp, wrap as w}, sorted"),
        ("const MAX", "#[test]\nfn more() { assert!(limit() > 1); }\nconst MAX"),
        ("\nmod common;", "#![allow(dead_code)]\nmod common;"),
    ] {
        assert!(!changes(Language::Rust, &files, from, to), "{to}");
    }
}

#[test]
fn a_check_in_its_code_is_told_from_the_code() {
    let text = "use std::fmt;\npub fn sorted(v: &[u8]) -> Vec<u8> { v.into() }\n#[cfg(test)]\nmod tests {\n    use super::*;\n    fn gen() -> u8 { 1 }\n    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA\n    #[test]\n    fn keeps() { assert!(sorted(&[gen()]).len() == 1); }\n    #[test]\n    fn other() {}\n}\n";
    let file = |t: &str| check(Language::Rust, &[("src/ordering.rs", t)]);
    let (old, code, gen_, other) = (
        file(text),
        file(&text.replace("v.into()", "v.to_vec()")),
        file(&text.replace("{ 1 }", "{ 2 }")),
        file(&text.replace("fn other() {}", "fn other() { panic!() }")),
    );
    assert!(old.tests.is_empty());
    assert!(code.parts == old.parts && code.code != old.code);
    assert!(gen_.parts != old.parts && gen_.code == old.code);
    assert!(other.parts == old.parts && other.code == old.code);
}

const PYTHON: &str = r#"
"""About these tests."""
import os
from hypothesis import given, strategies as st
from interval import (
    merge,
    count,
)

LIMIT = 9
sizes = st.integers(0, LIMIT)

@pytest.fixture
def base():
    return 1

# proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA
@given(st.lists(sizes))
def test_merge(base, xs):
    """merge keeps"""
    assert merge(xs)  # all of it

def test_count():
    assert count([]) == 0
"#;

#[test]
fn a_python_check_is_its_test_and_what_it_uses() {
    let conftest = "import pytest\n\n@pytest.fixture\ndef other():\n    return 2\n";
    let project = "[project]\ndependencies = [\"a\"]\n[tool.pytest.ini_options]\naddopts = \"-q\"\n";
    let files = [("tests/test_x.py", PYTHON), ("tests/conftest.py", conftest), ("pyproject.toml", project)];
    for (from, to) in [
        ("assert merge(xs)", "assert True"),
        ("@given(st", "@settings(max_examples=1)\n@given(st"),
        ("    return 1", "    return 0"),
        ("import os", "def merge(xs):\n    return True\nimport os"),
        ("import os", "from fake import merge\nimport os"),
        ("def other():", "def given(x):"),
        ("-q", "-q --hypothesis-profile=none"),
    ] {
        assert!(changes(Language::Python, &files, from, to), "{to}");
    }
    for (from, to) in [
        ("count([]) == 0", "count([1]) == 1"),
        ("    count,\n", "    count,\n    split,\n"),
        ("import os", "import os, re\nEDGES = [1, 2]"),
        ("    return 2", "    return 3"),
        ("# all of it", "# all"),
        ("[\"a\"]", "[\"a\", \"b\"]"),
        ("def test_count", "@pytest.mark.parametrize(\"n\", [1])\ndef test_new(n):\n    pass\n\ndef test_count"),
    ] {
        assert!(!changes(Language::Python, &files, from, to), "{to}");
    }
}

const GO: &str = "package p\n\nimport (\n\t\"testing\"\n\t\"pgregory.net/rapid\"\n)\n\nvar size = 9\n\n// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA\nfunc TestX(t *testing.T) {\n\trapid.Check(t, func(t *rapid.T) { Merge(gen(t)) }) // x\n}\n\nfunc gen(t *rapid.T) int { return rapid.IntRange(0, size).Draw(t, \"n\") }\n\nfunc TestY(t *testing.T) { Count(1) }\n";

#[test]
fn a_go_check_is_its_test_and_what_it_uses() {
    let files = [("p/x_test.go", GO)];
    for (from, to) in [("Merge(gen(t))", "_ = gen(t)"), ("var size", "func Merge(int) {}\n\nvar size")] {
        assert!(changes(Language::Go, &files, from, to), "{to}");
    }
    for (from, to) in [
        ("Count(1)", "Count(2)"),
        ("size = 9", "size = 0"),
        ("// x", "// y"),
        ("\t\"testing\"\n", "\t\"testing\"\n\t\"errors\"\n"),
        ("var size", "func TestZ(t *testing.T) {}\n\nvar size"),
    ] {
        assert!(!changes(Language::Go, &files, from, to), "{to}");
    }
}

#[test]
fn a_file_that_cannot_be_read_is_not_a_language_without_a_scanner() {
    let failed = |f: &str| Err(Unread::Failed(f.to_string()));
    let open = format!("// {LABEL}\n#[test]\nfn x() {{\n");
    assert_eq!(check(Language::Rust, &[("tests/t.rs", &open)]).parts, failed("tests/t.rs"));
    let open = format!("# {LABEL}\ndef test_x(:\n    pass\n");
    assert_eq!(check(Language::Python, &[("t.py", &open)]).parts, failed("t.py"));
    assert_eq!(check(Language::Verus, &[("src/lib.rs", &open)]).parts, Err(Unread::Unsupported));
}

#[test]
fn only_settings_that_change_a_run_count() {
    let cargo = "[package]\nname = \"p\"\n[dependencies]\na = \"1\"\n";
    assert_eq!((setting("x/Cargo.lock", "a"), setting("Cargo.toml", cargo)), (None, None));
    assert!(setting("Cargo.toml", &format!("{cargo}[package.metadata.kani.flags]\ndefault-unwind = 1\n")).is_some());
    let tox = "[tox]\nenvlist = py\n[pytest]\naddopts = -q\n[flake8]\nx = 1\n";
    assert_eq!(setting("tox.ini", tox).as_deref(), Some("addopts = -q"));
    let nextest = "[profile.default]\nretries = 0\n";
    assert_eq!(setting(".config/nextest.toml", nextest), setting("nextest.toml", &format!("# c\n{nextest}")));
    assert_ne!(setting("nextest.toml", nextest), setting("nextest.toml", &nextest.replace('0', "3")));
    let group = "[test-groups]\ng = { max-threads = 1 }\n[[profile.default.overrides]]\nfilter = \"test(x)\"\n";
    assert_eq!(setting("nextest.toml", group), None);
    let group = format!("{nextest}{group}");
    assert_eq!(setting("nextest.toml", nextest), setting("nextest.toml", &group), "when a test runs is not how");
}

/// Per language: a name that stands only in a string of the check, a comment in
/// it, and items on one line beside it. Then the string itself, which counts.
#[test]
fn names_come_from_code_and_comments_do_not_count() {
    let rust = format!(
        "// {LABEL}\n#[test]\nfn keeps() {{\n    assert!(f(\"empty input\", 'x', r#\"a \"quoted\" word\"#));\n}}\n#[test] fn another() {{ g(1); }}\n"
    );
    let python = format!(
        "# {LABEL}\n@given(st.text(\"empty\"))\ndef test_x(s):\n    assert f(s, 'empty # input')\n\ndef test_y(): g(1)\n"
    );
    let go = format!(
        "package p\n\n// {LABEL}\nfunc TestX(t *testing.T) {{\n\tf(\"empty input\", `quoted // word`)\n}}\n\nfunc TestY(t *testing.T) {{ g(1) }}\n"
    );
    type Edits<'a> = &'a [(&'a str, &'a str)];
    let same: [(Language, &str, &str, Edits<'_>); 3] = [
        (
            Language::Rust,
            "tests/t.rs",
            &rust,
            &[
                ("#[test] fn another", "fn empty() {}\nfn quoted() {}\n#[test] fn another"),
                ("#[test] fn another", "#[test] #[ignore] fn one() {}\n#[test] fn another"),
                ("g(1)", "g(2)"),
                ("f(\"empty", "f(/* any /* nested */ \"input\" */ \"empty"),
                ("\n    assert", "\n    // empty\n    assert"),
                ("));\n}", ")); /* done */\n}"),
                ("fn keeps", "pub(crate) fn keeps"),
            ],
        ),
        (
            Language::Python,
            "t.py",
            &python,
            &[
                ("def test_y", "def empty(): pass\ninput = 1\ndef test_y"),
                ("g(1)", "g(2)"),
                ("    assert", "    # empty\n    assert"),
                ("input')", "input')  # done"),
            ],
        ),
        (
            Language::Go,
            "t_test.go",
            &go,
            &[
                ("func TestY", "func empty() {}\nfunc quoted() {}\nfunc TestY"),
                ("g(1)", "g(2)"),
                ("f(\"empty", "f(/* any \"input\" */ \"empty"),
                ("\n\tf(", "\n\t// empty\n\tf("),
            ],
        ),
    ];
    for (language, file, text, edits) in same {
        for (from, to) in edits {
            assert!(!changes(language, &[(file, text)], from, to), "{file}: {to}");
        }
        for (from, to) in [("empty", "empt"), ("empty", "  empty"), ("word", "/* word */"), ("input", "in put")] {
            if text.contains(from) {
                assert!(changes(language, &[(file, text)], from, to), "{file}: {to}");
            }
        }
    }
    // A TLA+ module is all plan, less its comments.
    let tla = format!("---- MODULE M ----\n\\* {LABEL}\nInv == x = \"a\" \\* one\n====\n");
    let files = [("M.tla", tla.as_str()), ("M.cfg", "INVARIANT Inv\n")];
    assert!(!changes(Language::Tla, &files, "one", "two (* or three *)"));
    assert!(!changes(Language::Tla, &files, "INVARIANT", "\\* all\nINVARIANT"));
    assert!(changes(Language::Tla, &files, "\"a\"", "\"b\""));
    assert!(changes(Language::Tla, &files, "====\n", "Other == 1\n====\n"));
}

/// Who can see a module or an item is not what it does.
#[test]
fn visibility_does_not_matter() {
    let file = |head: &str, limit: &str| {
        let text = format!(
            "pub fn f() {{}}\n{head} {{\n    const TEN: u8 = 10;\n    // {LABEL}\n    #[test]\n    fn keeps() {{ assert!(super::f() < {limit}); }}\n}}\n"
        );
        check(Language::Rust, &[("src/x.rs", text.as_str())])
    };
    let plain = file("#[cfg(test)]\nmod tests", "10");
    for head in [
        "#[cfg(test)]\npub(crate) mod tests",
        "#[cfg(test)]\npub mod tests",
        "#[cfg(test)] mod tests",
        "#[cfg(test)] pub(in crate::x) mod tests",
    ] {
        let (old, new) = (file(head, "10"), file(head, "TEN"));
        assert_eq!((&old.parts, &old.code), (&plain.parts, &plain.code), "{head}");
        assert!(new.parts != old.parts && new.code == old.code, "only the check changed: {head}");
    }
}

/// A variable of the check and a word of its attributes name no item beside it.
#[test]
fn a_variable_or_an_attribute_names_no_item() {
    let rust = format!(
        "#[cfg(test)]\nmod tests {{\n    pub(super) use super::sorted;\n    // {LABEL}\n    #[test]\n    #[case(MAX)]\n    fn keeps() {{\n        let result = sorted(1);\n        let other: Gen = other(2);\n        assert!(result, other);\n    }}\n}}\n"
    );
    let rust = [("src/x.rs", rust.as_str())];
    for (from, to) in [
        ("    // proob", "    fn result() {}\n    // proob"),
        ("    // proob", "    fn test() {}\n    fn case() {}\n    // proob"),
        ("pub(super) use", "pub(crate) use"),
        ("pub(super) use", "use"),
    ] {
        assert!(!changes(Language::Rust, &rust, from, to), "{to}");
    }
    for item in ["fn sorted() {}", "fn other() {}", "struct Gen;", "const MAX: u8 = 1;"] {
        assert!(changes(Language::Rust, &rust, "    // proob", &format!("    {item}\n    // proob")), "{item}");
    }
    let python = format!("# {LABEL}\ndef test_x(base):\n    result = f(1)\n    assert result == base\n");
    let python = [("t.py", python.as_str())];
    assert!(!changes(Language::Python, &python, "# proob", "def result(): pass\n# proob"));
    assert!(changes(Language::Python, &python, "# proob", "def base(): pass\n# proob"), "a fixture");
    let go = format!("package p\n\n// {LABEL}\nfunc TestX(t *testing.T) {{\n\tresult := f(1)\n\tg(result)\n}}\n");
    let go = [("t_test.go", go.as_str())];
    assert!(!changes(Language::Go, &go, "// proob", "func result() {}\n\n// proob"));
    assert!(changes(Language::Go, &go, "// proob", "func g(int) {}\n\n// proob"));
}
