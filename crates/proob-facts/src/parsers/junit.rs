//! The JUnit XML report cargo-nextest writes for a profile with `junit.path`
//! set: `testsuites > testsuite > testcase`, where a test case that failed
//! carries a `failure` child whose `message` attribute is the short reason
//! and whose body is the captured output, one that could not run (a fixture,
//! setup, teardown or collection error) an `error` child of the same shape,
//! and a skipped one carries `skipped`. nextest names each case by its test path (`name`) and
//! its binary id (`classname`).
use crate::error::ParseError;
use crate::parsers::xml::{self, Element};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JUnitReport {
    pub cases: Vec<TestCase>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestCase {
    /// nextest: the binary id, such as `pkg::props`.
    pub classname: String,
    /// nextest: the test path inside the binary, such as `m::my_test`.
    pub name: String,
    pub status: CaseStatus,
    /// What the test printed (`system-out`, then `system-err`), when the report stores it.
    pub printed: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaseStatus {
    Passed,
    /// The test ran and its assertion failed (`failure`).
    Failed {
        message: String,
        body: String,
    },
    /// The test could not run or complete (`error`): a fixture, setup,
    /// teardown or collection error, which says nothing about the code under test.
    Errored {
        message: String,
        body: String,
    },
    Skipped,
}

impl JUnitReport {
    /// The case for one binary id and test path, if the report has it.
    pub fn case(&self, classname: &str, name: &str) -> Option<&TestCase> {
        self.cases.iter().find(|c| c.classname == classname && c.name == name)
    }

    /// The cases for one test: the one named `name` and pytest's
    /// parametrizations of it, `name[<id>]`.
    pub fn cases_of(&self, classname: &str, name: &str) -> Vec<&TestCase> {
        let ours = |n: &str| n == name || n.strip_prefix(name).is_some_and(|p| p.starts_with('[') && p.ends_with(']'));
        self.cases.iter().filter(|c| c.classname == classname && ours(&c.name)).collect()
    }
}

pub fn parse_junit(text: &str) -> Result<JUnitReport, ParseError> {
    let root = xml::parse(text)?;
    if root.name != "testsuites" && root.name != "testsuite" {
        return Err(ParseError::Schema(format!("junit: root element is `{}`, not `testsuites`", root.name)));
    }
    let cases = root.descendants_named("testcase").into_iter().map(case_of).collect::<Result<Vec<_>, _>>()?;
    Ok(JUnitReport { cases })
}

fn case_of(e: &Element) -> Result<TestCase, ParseError> {
    let name = e.attr("name").ok_or_else(|| ParseError::Schema("junit: testcase without a name".into()))?;
    let classname = e.attr("classname").unwrap_or_default();
    let printed = ["system-out", "system-err"].iter().flat_map(|s| e.children_named(s)).map(Element::text).collect();
    Ok(TestCase { classname: classname.to_string(), name: name.to_string(), status: status_of(e), printed })
}

/// A `failure` wins over an `error` on the same case (pytest adds a teardown
/// error to a case whose call already failed).
fn status_of(e: &Element) -> CaseStatus {
    let text = |f: &Element| (f.attr("message").unwrap_or_default().to_string(), f.text());
    match (e.children_named("failure").next(), e.children_named("error").next()) {
        (Some(f), _) => {
            let (message, body) = text(f);
            CaseStatus::Failed { message, body }
        }
        (None, Some(f)) => {
            let (message, body) = text(f);
            CaseStatus::Errored { message, body }
        }
        (None, None) if e.children_named("skipped").next().is_some() => CaseStatus::Skipped,
        (None, None) => CaseStatus::Passed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="2" failures="1" errors="0">
  <testsuite name="pkg::props" tests="2" failures="1">
    <testcase name="good" classname="pkg::props" time="0.01"/>
    <testcase name="bad" classname="pkg::props" time="0.01">
      <failure message="thread &apos;bad&apos; panicked" type="test failure">Test failed: x.
minimal failing input: x = 1</failure>
      <system-out>out</system-out>
    </testcase>
    <testcase name="skipped" classname="pkg::other"><skipped/></testcase>
  </testsuite>
</testsuites>"#;

    #[test]
    fn reads_passed_failed_and_skipped_cases() {
        let r = parse_junit(REPORT).expect("parses");
        assert_eq!(r.cases.len(), 3);
        assert_eq!(r.case("pkg::props", "good").map(|c| &c.status), Some(&CaseStatus::Passed));
        match &r.case("pkg::props", "bad").expect("bad").status {
            CaseStatus::Failed { message, body } => {
                assert_eq!(message, "thread 'bad' panicked");
                assert!(body.contains("minimal failing input: x = 1"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(r.case("pkg::other", "skipped").map(|c| &c.status), Some(&CaseStatus::Skipped));
        assert!(r.case("pkg::props", "missing").is_none());
    }

    #[test]
    fn a_tests_cases_are_itself_and_its_parametrizations() {
        let r = parse_junit(
            r#"<testsuite name="pytest">
  <testcase classname="tests.t" name="test_a[1-x]"/>
  <testcase classname="tests.t" name="test_a[2]"/>
  <testcase classname="tests.t" name="test_ab"/>
  <testcase classname="tests.t" name="test_ab[1]"/>
  <testcase classname="tests.u" name="test_a[3]"/>
</testsuite>"#,
        )
        .expect("parses");
        let names = |name| r.cases_of("tests.t", name).iter().map(|c| c.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names("test_a"), ["test_a[1-x]", "test_a[2]"]);
        assert_eq!(names("test_ab"), ["test_ab", "test_ab[1]"]);
        assert!(names("test").is_empty());
    }

    #[test]
    fn an_error_is_its_own_status_and_a_failure_wins_over_it() {
        let r = parse_junit(
            r#"<testsuite name="pytest">
  <testcase classname="tests.t" name="test_db"><error message="failed on setup with &quot;ConnectionError: refused&quot;">conftest.py:4: ConnectionError</error></testcase>
  <testcase classname="tests.t" name="test_both"><failure message="assert 1 == 2">x</failure><error message="failed on teardown">y</error></testcase>
</testsuite>"#,
        )
        .expect("parses");
        assert_eq!(
            r.case("tests.t", "test_db").map(|c| &c.status),
            Some(&CaseStatus::Errored {
                message: "failed on setup with \"ConnectionError: refused\"".into(),
                body: "conftest.py:4: ConnectionError".into()
            })
        );
        assert!(
            matches!(&r.case("tests.t", "test_both").expect("case").status, CaseStatus::Failed { message, .. } if message == "assert 1 == 2")
        );
    }

    #[test]
    fn refuses_a_non_junit_document() {
        assert!(parse_junit("<report/>").is_err());
        assert!(parse_junit("not xml").is_err());
    }
}
