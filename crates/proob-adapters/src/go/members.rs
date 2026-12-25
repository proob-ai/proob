//! Which test files of a directory can change what a labelled test does.
//!
//! Go compiles every `_test.go` file of a directory into one binary, but
//! `go test -run` starts one test in it. A file counts when that test can
//! reach it by name, or when it acts without being named:
//!
//! - By name: it declares a top-level name, or a method of a type, whose name
//!   is a word in a file already in the set. Words, not references, so a
//!   coincidence adds a file and nothing named is missed. A type's name stands
//!   for its methods: a call through an interface names neither, but no value
//!   of a test's own type exists without a file that names the type.
//! - Unnamed: `TestMain`, `init`, a package-level `var` whose initialiser
//!   calls something (`var _ I = (*T)(nil)` does not), a blank import, `//go:debug`, `//go:linkname`; a method on a type the code
//!   under test declares, whose values reach a test unnamed; and a name that
//!   the code under test may mean too, because it is predeclared (`max`) or a
//!   build tag swaps the two.
//!
//! Source this cannot split into declarations counts always.
use crate::go::scan::{mask, word};
use std::collections::BTreeSet;

type Names = BTreeSet<String>;

const PREDECLARED: &str = "any bool byte comparable complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr true false iota nil append cap clear close complex copy delete imag len make max min new panic print println real recover";

/// What one file declares at its top level, and every word of its code.
#[derive(Debug, Default)]
pub struct GoFile {
    declares: Names,
    /// The declared names that are types of their own, and those that are aliases.
    types: Names,
    aliases: Names,
    /// The types its methods are on.
    receivers: Names,
    words: Names,
    acts_unnamed: bool,
}

impl GoFile {
    pub fn read(text: &str) -> GoFile {
        let code = mask(text).replace("//", "  ");
        // Two comments that are code; `//go:linkname` also names what it links to.
        let directive = |l: &&str| l.starts_with("//go:debug") || l.starts_with("//go:linkname");
        let file = GoFile {
            words: words(&code).chain(text.lines().filter(directive).flat_map(words)).map(str::to_string).collect(),
            acts_unnamed: text.lines().any(|l| directive(&l)),
            ..GoFile::default()
        };
        match statements(&code) {
            Some(all) => all.into_iter().fold(file, GoFile::with),
            None => GoFile { acts_unnamed: true, ..file },
        }
    }

    fn with(mut self, statement: &str) -> GoFile {
        let keyword = word(statement);
        let rest = statement[keyword.len()..].trim();
        match keyword.as_str() {
            "package" => {}
            "import" => self.acts_unnamed |= words(rest).any(|w| w == "_"),
            "func" => match rest.strip_prefix('(') {
                Some(receiver) => {
                    let receiver = receiver.split(['[', ')']).next().unwrap_or("");
                    self.receivers.insert(words(receiver).last().unwrap_or("").to_string());
                }
                None => {
                    let name = word(rest);
                    self.acts_unnamed |= name == "init" || name == "TestMain";
                    self.declares.insert(name);
                }
            },
            "var" | "const" | "type" => {
                let group = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')'));
                for spec in group.map_or(Some(vec![rest]), statements).unwrap_or_default() {
                    let value = spec.split_once('=').map(|(_, value)| value);
                    let names = names(spec).filter(|n| n != "_");
                    match keyword.as_str() {
                        "type" if value.is_some() => self.aliases.extend(names),
                        "type" => self.types.extend(names),
                        _ => self.declares.extend(names),
                    }
                    self.acts_unnamed |= keyword == "var"
                        && value.is_some_and(|v| (v.contains('(') || v.contains("<-")) && !is_assertion(spec, v));
                }
            }
            _ => self.acts_unnamed = true,
        }
        self
    }

    fn names(&self) -> impl Iterator<Item = &String> {
        self.declares.iter().chain(&self.types).chain(&self.aliases)
    }
}

/// The names of the files among `tests` that count for the test in `labelled`;
/// `code` is the directory's other Go files.
pub fn members<'a>(labelled: &str, tests: &'a [(String, GoFile)], code: &[GoFile]) -> Vec<&'a str> {
    let own: BTreeSet<&str> = tests.iter().flat_map(|(_, f)| &f.types).map(String::as_str).collect();
    let shared: BTreeSet<&str> = PREDECLARED
        .split(' ')
        .chain(code.iter().flat_map(GoFile::names).map(String::as_str))
        .chain(tests.iter().flat_map(|(_, f)| &f.aliases).map(String::as_str))
        .collect();
    let unnamed = |f: &GoFile| {
        f.acts_unnamed
            || f.names().any(|n| shared.contains(n.as_str()))
            || f.receivers.iter().any(|r| shared.contains(r.as_str()) || !own.contains(r.as_str()))
    };
    let (mut joined, mut rest): (Vec<_>, Vec<_>) =
        tests.iter().partition(|(name, f)| name.as_str() == labelled || unnamed(f));
    let mut set = Vec::new();
    let mut words: BTreeSet<&str> = BTreeSet::new();
    while !joined.is_empty() {
        words.extend(joined.iter().flat_map(|(_, f)| &f.words).map(String::as_str));
        set.extend(joined.iter().map(|(name, _)| name.as_str()));
        (joined, rest) =
            rest.into_iter().partition(|(_, f)| f.names().chain(&f.receivers).any(|n| words.contains(n.as_str())));
    }
    set.sort_unstable();
    set
}

fn words(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty())
}

/// Whether a `var` only has the compiler check that `*T` satisfies an
/// interface: `_ I = (*T)(nil)`. It runs nothing. `_ I = T{}` has no call.
fn is_assertion(spec: &str, value: &str) -> bool {
    let value: String = value.split_whitespace().collect();
    let of = value.strip_prefix("(*").and_then(|v| v.strip_suffix(")(nil)"));
    word(spec) == "_" && of.is_some_and(|t| !t.contains(['(', ')', '{', '<']))
}

/// The names a spec declares: `a, b` of `a, b = 1, 2`.
fn names(spec: &str) -> impl Iterator<Item = String> {
    let mut rest = Some(spec);
    std::iter::from_fn(move || {
        let name = word(rest?.trim_start());
        rest = rest?.trim_start()[name.len()..].trim_start().strip_prefix(',');
        Some(name)
    })
}

/// Masked code split where Go ends a statement outside every bracket: at `;`,
/// and at a newline after a name, a literal or a closing bracket. `None` when
/// the brackets do not match.
fn statements(code: &str) -> Option<Vec<&str>> {
    let (mut depth, mut start, mut last) = (0_usize, 0, ' ');
    let mut out = Vec::new();
    for (i, c) in code.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        let ends = last.is_alphanumeric() || "_\"'`)]}".contains(last);
        if depth == 0 && (c == ';' || (c == '\n' && ends)) {
            out.push(&code[start..i]);
            (start, last) = (i + 1, ' ');
        } else if !c.is_whitespace() {
            last = c;
        }
    }
    out.push(&code[start..]);
    (depth == 0).then(|| out.into_iter().map(str::trim).filter(|s| !s.is_empty()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LABELLED: &str = "package p\nfunc TestX(t *testing.T) { check(t, Merge(gen())) }\n";

    /// Whether `file` counts for the labelled test, beside `others` and the code under test.
    fn counts_with(file: &str, others: &[&str], code: &str) -> bool {
        let read = |(i, text): (usize, &&str)| (format!("f{i}"), GoFile::read(&format!("package p\n{text}\n")));
        let tests: Vec<_> = [LABELLED, file].iter().chain(others).enumerate().map(read).collect();
        members("f0", &tests, &[GoFile::read(code)]).contains(&"f1")
    }

    fn counts(file: &str) -> bool {
        counts_with(file, &[], "package p\n\ntype Interval struct{}\n\nfunc now() int { return 1 }\n")
    }

    #[test]
    fn a_file_the_test_does_not_name_is_left_out() {
        for text in [
            "// gen, check\nfunc TestY(t *testing.T) { t.Log(\"gen\", `check`, '\"') }",
            "import (\n\t\"testing\"\n\tr \"pgregory.net/rapid\"\n)\nfunc other() {}",
            "type fake struct{ n int }\nfunc (f *fake) Get() int { return f.n }\nfunc (fake) String() string { return \"\" }",
            "type fake struct{}\nvar _ Store = (*fake)(nil)\nvar _ Store = fake{}\nvar _ = &fake{n: 1}",
            "var (\n\t_ io.Reader = (*fake)(nil)\n\t_ Set[int] = ( *set[int, p.K] ) ( nil )\n)",
            "type set[K comparable] map[K]int\nfunc (s set[K]) Len() int { return len(s) }",
            "var table = []int{\n\t1,\n\t2,\n}\nvar f func(int) error\nconst size = len(\"abc\")",
            "var (\n\ta, b = 1, 2\n\t_ = `(\n(` + \"(\"\n)\nfunc y() { gen := 1; _ = gen }",
        ] {
            assert!(!counts(text), "{text}");
        }
    }

    #[test]
    fn a_file_the_test_names_counts() {
        for text in [
            "func gen() []int { return nil }",
            "func gen[T any]() []T { return nil }",
            "var other, gen = 1, 2",
            "var other,\n\tgen = 1, 2",
            "var (\n\tother = 1 +\n\t\t2\n\tgen func() []int\n)",
            "const (\n\ta = iota\n\tgen\n)",
            "type (\n\tother struct {\n\t\tn int\n\t}\n\tgen []int\n)",
            "const s = `\n` + `\n`; func gen() {}",
            "/* a\n*/ func gen() {}",
        ] {
            assert!(counts(text), "{text}");
        }
    }

    #[test]
    fn names_are_followed_through_files_and_a_type_brings_its_methods() {
        let gen_file = "func gen() any { return store{} }";
        let store = "type store struct{ inner }";
        for (method, reached) in [
            ("func (s *store) String() string { return \"\" }", true),
            ("func (s ( *store ) ) String() string { return \"\" }", true),
            ("func (inner) Get() int { return 1 }", true),
            ("func (o *other) Get() int { return 1 }", false),
        ] {
            let others = [gen_file, store, "type inner struct{}", "type other struct{}"];
            assert_eq!(counts_with(method, &others, ""), reached, "{method}");
            assert!(!counts_with(method, &others[1..], ""), "nothing names store: {method}");
        }
    }

    #[test]
    fn a_file_that_acts_unnamed_counts() {
        for text in [
            "func TestMain(m *testing.M) { m.Run() }",
            "func init() { other = 2 }\nvar other = 1",
            "var _ = setup()",
            "var _ Store = fake{n: setup()}",
            "var _ Store = (*fake)(setup())",
            "var _ Store = (*fake)(nil).with(nil)",
            "var _ Store = (*pick())(nil)",
            "var _ Store = newFake(nil)",
            "var store Store = (*fake)(nil)",
            "var (\n\t_ Store = (*fake)(nil)\n\t_ = setup()\n)",
            "var (\n\ta = 1\n\tb = func() int { return 2 }()\n)",
            "var a = 1 +\n\tsetup()",
            "var a = `\n` +\n\tsetup()",
            "var a =\n\tfunc() int { return 1 }()",
            "var a = <-c",
            "import _ \"image/png\"",
            "import (\n\t\"testing\"\n\t_ \"image/png\"\n)",
            "//go:debug panicnil=1",
            "//go:linkname other example.com/p.now\nfunc other() int",
            "func (i Interval) String() string { return \"\" }",
            "func (i *Interval) reset() {}",
            "type alias = Interval\nfunc (alias) String() string { return \"\" }",
            "func max(a, b int) int { return a }",
            "func now() int { return 2 }",
            "func broken( {",
            "}",
            "what is this",
        ] {
            assert!(counts(text), "{text}");
        }
    }
}
