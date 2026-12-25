//! Releasing: write the version everywhere (`prepare`), notice when a place
//! disagrees (`check`), and refuse a release that is not ready (`gate`, which
//! `tag` runs before it tags). CONTRIBUTING.md, "Releases", is the procedure.

use std::fmt;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use crate::error::Error;

/// Every place the version is written: the file, and the text right before the
/// number. The first is the one the others must agree with. Cargo.lock is
/// cargo's: `prepare` has cargo rewrite it, and `--locked` refuses a stale one.
const PLACES: [(&str, &str); 10] = [
    ("Cargo.toml", "\nversion = \""),
    ("Cargo.toml", "\", version = \""),
    ("action.yml", "\n    default: \""),
    ("scripts/proob", "\nPROOB_VERSION=\""),
    ("scripts/proob.ps1", "\n$PROOB_VERSION = \""),
    (".claude-plugin/plugin.json", "\"version\": \""),
    (".claude-plugin/marketplace.json", "\"version\": \""),
    (".github/ISSUE_TEMPLATE/1-bug-report.yml", "placeholder: proob "),
    ("docs/guide.md", "\nversion="),
    ("docs/guide.md", "\n$version = \""),
];

/// Files that may mention the current version without a release rewriting it.
/// Anywhere else, a mention is a new place, and `check` fails until it is
/// listed here or in `PLACES`.
const HISTORY: [&str; 6] = [
    "CHANGELOG.md",
    "bench",
    "docs/benchmark.md",
    "docs/guide.md",
    "crates/proob/tests/cli.rs",
    ":(glob)**/Cargo.lock",
];

const CHANGELOG: &str = "CHANGELOG.md";
const UNRELEASED: &str = "## Unreleased";
/// CI on master takes about 10 minutes; the gate gives up after 45.
const CI_TRIES: u32 = 90;
const CI_PAUSE: Duration = Duration::from_secs(30);

/// `X.Y.Z`. No pre-releases: nothing here releases one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64, u64, u64);

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let numbers = text.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u64>>>()?;
        let [major, minor, patch] = numbers[..] else { return None };
        let version = Version(major, minor, patch);
        (version.to_string() == text).then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Prepare(Version),
    Check,
    Tag(Version),
    /// The tag as pushed, so one that is not `vX.Y.Z` is refused, not misread.
    Gate(String),
}

pub fn run(root: &Path, action: &Action) -> Result<(), Error> {
    match action {
        Action::Prepare(version) => prepare(root, *version),
        Action::Check => refuse(check(root)?),
        Action::Tag(version) => tag(root, *version),
        Action::Gate(tag) => gate(root, tag, &mut || ci_run(root), CI_PAUSE),
    }
}

fn refuse(problems: Vec<String>) -> Result<(), Error> {
    match problems.is_empty() {
        true => Ok(()),
        false => Err(Error::Refused(problems)),
    }
}

fn refusal(problem: String) -> Error {
    Error::Refused(vec![problem])
}

fn prepare(root: &Path, version: Version) -> Result<(), Error> {
    refuse(place_problems(root)?)?;
    let current = current(root)?;
    let released = git_ok(root, &["rev-parse", "--verify", "--quiet", &format!("refs/tags/v{version}")])?;
    let changelog = read(root, CHANGELOG)?;
    if version == current && !released && section(&changelog, &heading(version)).is_some() {
        println!("  v{version} is already prepared; nothing to write");
        return Ok(());
    }
    if version <= current {
        return Err(refusal(format!("{version} is not newer than {current}, the version in Cargo.toml")));
    }
    if !git(root, &["status", "--porcelain"])?.is_empty() {
        return Err(refusal("the working tree has uncommitted changes; commit or restore them first".to_owned()));
    }
    if !has_entries(section(&changelog, UNRELEASED)) {
        return Err(refusal(format!("{CHANGELOG} has no entry under \"{UNRELEASED}\"")));
    }
    let today = output(root, "date", &["-u", "+%F"])?;
    let dated = format!("\n{UNRELEASED}\n\n{} ({today})\n", heading(version));
    PLACES
        .iter()
        .try_for_each(|(file, before)| write(root, file, &rewrite(&read(root, file)?, before, &version.to_string())))?;
    write(root, CHANGELOG, &changelog.replacen(&format!("\n{UNRELEASED}\n"), &dated, 1))?;
    output(root, "cargo", &["update", "--workspace", "--offline"])?;
    refuse(place_problems(root)?)?;
    println!("  prepared v{version}; still to write: {}", results(version));
    Ok(())
}

/// What a pull request can already get wrong: the places, and what the version
/// they name needs before it is tagged.
fn check(root: &Path) -> Result<Vec<String>, Error> {
    let version = current(root)?;
    let changelog = read(root, CHANGELOG)?;
    let section = section(&changelog, &heading(version));
    let changes = (!has_entries(section)).then(|| format!("{CHANGELOG} has no entries under \"{}\"", heading(version)));
    let file = results(version);
    let measured = (!root.join(&file).is_file()).then(|| format!("{file} is missing (bench/README.md, \"Reporting\")"));
    Ok(place_problems(root)?.into_iter().chain(changes).chain(measured).collect())
}

fn tag(root: &Path, version: Version) -> Result<(), Error> {
    let tag = format!("v{version}");
    output(root, "git", &["fetch", "--quiet", "origin", "master"])?;
    gate(root, &tag, &mut || ci_run(root), CI_PAUSE)?;
    output(root, "git", &["tag", "--annotate", &tag, "--message", &format!("release: {tag}")])?;
    output(root, "git", &["push", "origin", &format!("refs/tags/{tag}")])?;
    println!("  pushed {tag}; the release workflow takes it from here");
    Ok(())
}

/// Every reason HEAD must not be released as `tag`, all at once, and only then
/// CI: it is the one check worth waiting for.
fn gate(root: &Path, tag: &str, ci: &mut dyn FnMut() -> Result<String, Error>, pause: Duration) -> Result<(), Error> {
    let version = current(root)?;
    let expected = format!("v{version}");
    let subject = git(root, &["log", "-1", "--format=%s"])?;
    let on_master = git_ok(root, &["merge-base", "--is-ancestor", "HEAD", "origin/master"])?;
    let clean = git(root, &["status", "--porcelain"])?.is_empty();
    let problems = [
        (tag != expected).then(|| format!("the tag is {tag}, but Cargo.toml says {expected}")),
        (!is_release_commit(&subject, tag))
            .then(|| format!("HEAD is \"{subject}\", not the \"release: {tag}\" commit")),
        (!on_master).then(|| "HEAD is not on origin/master".to_owned()),
        (!clean).then(|| "the working tree has uncommitted changes".to_owned()),
    ];
    refuse(problems.into_iter().flatten().chain(check(root)?).collect())?;
    wait_for_ci(ci, pause)
}

/// GitHub appends the pull request's number to a squash commit's subject.
fn is_release_commit(subject: &str, tag: &str) -> bool {
    match subject.strip_prefix(&format!("release: {tag}")) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix(" (#")
            .and_then(|r| r.strip_suffix(')'))
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())),
        None => false,
    }
}

/// `ci` answers "<status> <conclusion> <url>", or nothing while there is no run.
fn wait_for_ci(ci: &mut dyn FnMut() -> Result<String, Error>, pause: Duration) -> Result<(), Error> {
    for _ in 0..CI_TRIES {
        let run = ci()?;
        match run.split(' ').collect::<Vec<_>>()[..] {
            ["completed", "success", ..] => return Ok(()),
            ["completed", ..] => return Err(refusal(format!("CI did not pass on this commit: {run}"))),
            _ => println!("  waiting for CI on this commit: {}", if run.is_empty() { "no run yet" } else { &run }),
        }
        sleep(pause);
    }
    Err(refusal("CI has not finished on this commit; run this again when it has".to_owned()))
}

/// The newest ci.yml run of the push to master that made HEAD its tip. All of
/// its jobs count, so there is no list of required ones here to go stale.
fn ci_run(root: &Path) -> Result<String, Error> {
    let repo = std::env::var("GITHUB_REPOSITORY").unwrap_or_else(|_| "proob-ai/proob".to_owned());
    let head = git(root, &["rev-parse", "HEAD"])?;
    let runs =
        format!("repos/{repo}/actions/workflows/ci.yml/runs?event=push&branch=master&per_page=1&head_sha={head}");
    let first = ".workflow_runs[] | \"\\(.status) \\(.conclusion) \\(.html_url)\"";
    output(root, "gh", &["api", &runs, "--jq", first])
}

/// Places that disagree with Cargo.toml, places gone missing, and mentions of
/// the version in files nobody listed.
fn place_problems(root: &Path) -> Result<Vec<String>, Error> {
    let version = &current(root)?.to_string();
    let places = PLACES
        .iter()
        .map(|(file, before)| Ok((*file, found(&read(root, file)?, before))))
        .collect::<Result<Vec<_>, Error>>()?;
    let wrong = places.iter().flat_map(|(file, found)| {
        let missing = found.is_empty().then(|| format!("{file}: no version where xtask/src/release.rs expects one"));
        let differ = found.iter().filter(|(_, value)| value != version);
        missing
            .into_iter()
            .chain(differ.map(move |(line, v)| format!("{file}:{line}: says {v}, Cargo.toml says {version}")))
    });
    let known: Vec<String> =
        places.iter().flat_map(|(file, found)| found.iter().map(move |(line, _)| format!("{file}:{line}:"))).collect();
    let unknown = mentions(root, version)?
        .into_iter()
        .filter(|hit| !known.iter().any(|place| hit.starts_with(place)))
        .map(|hit| {
            format!("{hit}\n    a new place for the version? add it to PLACES or HISTORY in xtask/src/release.rs")
        });
    Ok(wrong.chain(unknown).collect())
}

/// `file:line:text` of every tracked mention of `version` outside `HISTORY`.
fn mentions(root: &Path, version: &str) -> Result<Vec<String>, Error> {
    let tagged = format!("v{version}");
    let excluded = HISTORY.map(|path| match path.strip_prefix(":(glob)") {
        Some(glob) => format!(":(exclude,glob){glob}"),
        None => format!(":(exclude){path}"),
    });
    let fixed = ["grep", "--line-number", "-I", "--fixed-strings", "--word-regexp", "-e", version, "-e", &tagged, "--"];
    let args: Vec<&str> = fixed.into_iter().chain(["."]).chain(excluded.iter().map(String::as_str)).collect();
    let done = spawn(root, "git", &args)?;
    match done.status.code() {
        Some(0 | 1) => Ok(String::from_utf8_lossy(&done.stdout).lines().map(str::to_owned).collect()),
        code => Err(Error::Failed { command: format!("git {}", args.join(" ")), code }),
    }
}

fn current(root: &Path) -> Result<Version, Error> {
    let (file, before) = PLACES[0];
    let text = read(root, file)?;
    let value = found(&text, before).into_iter().next().map(|(_, value)| value).unwrap_or_default();
    Version::parse(&value).ok_or_else(|| refusal(format!("{file}: \"{value}\" is not a version (X.Y.Z)")))
}

/// Where a value starting a line or a string ends.
const ENDS: [char; 2] = ['"', '\n'];

/// The line and value of every non-empty value right after `before`.
fn found(text: &str, before: &str) -> Vec<(usize, String)> {
    text.match_indices(before)
        .map(|(at, _)| at + before.len())
        .map(|at| (text[..at].matches('\n').count() + 1, text[at..].split(ENDS).next().unwrap_or_default().to_owned()))
        .filter(|(_, value)| !value.is_empty())
        .collect()
}

/// `text` with every value `found` finds replaced.
fn rewrite(text: &str, before: &str, version: &str) -> String {
    let mut parts = text.split(before);
    let head = parts.next().unwrap_or_default().to_owned();
    parts.fold(head, |done, part| match part.find(ENDS).unwrap_or(part.len()) {
        0 => done + before + part,
        end => done + before + version + &part[end..],
    })
}

fn heading(version: Version) -> String {
    format!("## v{version}")
}

fn results(version: Version) -> String {
    format!("bench/results/v{version}.md")
}

/// The lines under a `## ` heading, which may carry a date: `## vX.Y.Z (date)`.
fn section<'a>(changelog: &'a str, heading: &str) -> Option<Vec<&'a str>> {
    let mut lines = changelog
        .lines()
        .skip_while(|line| !line.strip_prefix(heading).is_some_and(|rest| rest.is_empty() || rest.starts_with(" (")));
    lines.next()?;
    Some(lines.take_while(|line| !line.starts_with("## ")).collect())
}

/// More than blank lines and `### ` headings.
fn has_entries(section: Option<Vec<&str>>) -> bool {
    section.is_some_and(|lines| lines.iter().any(|line| !line.trim().is_empty() && !line.starts_with('#')))
}

fn read(root: &Path, file: &str) -> Result<String, Error> {
    let path = root.join(file);
    fs::read_to_string(&path).map_err(|source| Error::Io { path, source })
}

fn write(root: &Path, file: &str, text: &str) -> Result<(), Error> {
    let path = root.join(file);
    fs::write(&path, text).map_err(|source| Error::Io { path, source })
}

fn spawn(root: &Path, program: &str, args: &[&str]) -> Result<std::process::Output, Error> {
    Command::new(program)
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|source| Error::Spawn { program: program.to_owned(), source })
}

/// Trimmed stdout; a non-zero exit is an error that shows stderr.
fn output(root: &Path, program: &str, args: &[&str]) -> Result<String, Error> {
    let done = spawn(root, program, args)?;
    if !done.status.success() {
        eprint!("{}", String::from_utf8_lossy(&done.stderr));
        return Err(Error::Failed { command: format!("{program} {}", args.join(" ")), code: done.status.code() });
    }
    Ok(String::from_utf8_lossy(&done.stdout).trim().to_owned())
}

fn git(root: &Path, args: &[&str]) -> Result<String, Error> {
    output(root, "git", args)
}

/// For questions git answers with its exit code: 0 yes, 1 no.
fn git_ok(root: &Path, args: &[&str]) -> Result<bool, Error> {
    match spawn(root, "git", args)?.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        code => Err(Error::Failed { command: format!("git {}", args.join(" ")), code }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const V: Version = Version(1, 2, 3);
    const GREEN: &str = "completed success https://ci";

    /// A repository with every place at 1.2.3, released from a commit on master.
    struct Repo(PathBuf);

    impl Repo {
        fn new(name: &str) -> Repo {
            let repo = Repo(std::env::temp_dir().join(format!("xtask-release-{name}-{}", std::process::id())));
            let _ = fs::remove_dir_all(&repo.0);
            PLACES.iter().for_each(|(file, before)| {
                let so_far = fs::read_to_string(repo.0.join(file)).unwrap_or_default();
                repo.put(file, &format!("{so_far}#{before}1.2.3\"\n"));
            });
            // A workspace cargo can lock, with the version where proob has it.
            repo.put("src/lib.rs", "");
            repo.put("b/Cargo.toml", "[package]\nname = \"b\"\nversion.workspace = true\n");
            repo.put("b/src/lib.rs", "");
            repo.put("Cargo.toml", "[workspace]\nmembers = [\"b\"]\n\n[workspace.package]\nversion = \"1.2.3\"\n\n[package]\nname = \"a\"\nversion.workspace = true\n\n[dependencies]\nb = { path = \"b\", version = \"1.2.3\" }\n");
            repo.put(".github/ISSUE_TEMPLATE/1-bug-report.yml", "placeholder: proob 1.2.3\n");
            repo.put(
                CHANGELOG,
                "# Changelog\n\n## Unreleased\n\n### Fixed\n\n- A bug.\n\n## v1.2.3 (2026-12-01)\n\n- The start.\n",
            );
            repo.put("bench/results/v1.2.3.md", "measured\n");
            repo.git(&["init", "--quiet"]);
            output(&repo.0, "cargo", &["generate-lockfile", "--offline"]).expect("locks");
            repo.commit("release: v1.2.3 (#7)");
            repo
        }

        fn put(&self, file: &str, text: &str) {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().expect("a parent")).expect("creates");
            fs::write(path, text).expect("writes");
        }

        fn git(&self, args: &[&str]) {
            let who = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
            git(&self.0, &[&who[..], args].concat()).expect("git");
        }

        /// Commits everything and makes it the tip of master.
        fn commit(&self, subject: &str) {
            self.git(&["add", "--all"]);
            self.git(&["commit", "--quiet", "--message", subject]);
            self.git(&["update-ref", "refs/remotes/origin/master", "HEAD"]);
        }

        fn gate(&self, tag: &str, ci: &str) -> Vec<String> {
            refused(gate(&self.0, tag, &mut || Ok(ci.to_owned()), Duration::ZERO))
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn refused(result: Result<(), Error>) -> Vec<String> {
        match result {
            Ok(()) => vec![],
            Err(Error::Refused(problems)) => problems,
            Err(other) => panic!("not a refusal: {other}"),
        }
    }

    #[test]
    fn versions_are_three_plain_numbers_in_numeric_order() {
        assert_eq!(Version::parse("1.2.3"), Some(V));
        for bad in ["v1.2.3", "1.2", "1.2.3.4", "1.2.3-rc1", "01.2.3", "+1.2.3", ""] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert!(Version(0, 10, 0) > Version(0, 9, 9));
    }

    #[test]
    fn a_ready_release_passes_the_gate() {
        assert_eq!(Repo::new("ready").gate("v1.2.3", GREEN), [""; 0]);
    }

    #[test]
    fn the_gate_refuses_one_place_with_another_version() {
        let repo = Repo::new("place");
        repo.put("scripts/proob", "#!/bin/sh\nPROOB_VERSION=\"1.2.2\"\n");
        repo.commit("release: v1.2.3");
        assert_eq!(repo.gate("v1.2.3", GREEN), ["scripts/proob:2: says 1.2.2, Cargo.toml says 1.2.3"]);
    }

    #[test]
    fn check_lists_every_disagreeing_and_every_missing_place() {
        let repo = Repo::new("places");
        repo.put("action.yml", "inputs:\n    default: \"\"\n");
        repo.put("scripts/proob", "#\nPROOB_VERSION=\"1.2.2\"\n");
        repo.put("scripts/proob.ps1", "#\n$PROOB_VERSION = \"latest\"\n");
        let problems = refused(run(&repo.0, &Action::Check));
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems[0].starts_with("action.yml: no version"), "{problems:?}");
    }

    #[test]
    fn check_names_a_new_place_nobody_listed() {
        let repo = Repo::new("mention");
        repo.put("docs/install.md", "\nuses: proob-ai/proob@0000 # v1.2.3\n");
        repo.put("docs/other.md", "11.2.3 and 1.2.30 are other versions\n");
        repo.commit("docs: x");
        let problems = check(&repo.0).expect("reads");
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("docs/install.md:2:"), "{problems:?}");
    }

    #[test]
    fn the_gate_refuses_a_tag_that_is_not_the_version() {
        let repo = Repo::new("tag");
        for tag in ["v1.2.4", "1.2.3", "other-v1.2.3", "v1.2.3-rc1"] {
            assert!(repo.gate(tag, GREEN)[0].starts_with(&format!("the tag is {tag}")), "{tag}");
        }
    }

    #[test]
    fn the_gate_refuses_a_commit_that_is_not_the_release_commit() {
        let repo = Repo::new("commit");
        repo.put("later.txt", "x");
        repo.commit("fix(sim): expect the gate to block");
        assert_eq!(
            repo.gate("v1.2.3", GREEN),
            ["HEAD is \"fix(sim): expect the gate to block\", not the \"release: v1.2.3\" commit"]
        );
    }

    #[test]
    fn release_subjects_may_carry_only_the_pull_request_number() {
        assert!(is_release_commit("release: v1.2.3", "v1.2.3"));
        assert!(is_release_commit("release: v1.2.3 (#41)", "v1.2.3"));
        for other in ["release: v1.2.30", "release: v1.2.3 (#)", "release: v1.2.3 and more", "release: proob v1.2.3"] {
            assert!(!is_release_commit(other, "v1.2.3"), "{other}");
        }
    }

    #[test]
    fn the_gate_refuses_a_commit_that_is_not_on_master() {
        let repo = Repo::new("branch");
        repo.git(&["commit", "--quiet", "--allow-empty", "--message", "release: v1.2.3"]);
        assert_eq!(repo.gate("v1.2.3", GREEN), ["HEAD is not on origin/master"]);
    }

    #[test]
    fn the_gate_refuses_when_ci_failed() {
        let repo = Repo::new("red");
        for conclusion in ["failure", "cancelled", "skipped", "timed_out", "null"] {
            let problems = repo.gate("v1.2.3", &format!("completed {conclusion} https://ci"));
            assert!(problems[0].starts_with("CI did not pass"), "{problems:?}");
        }
    }

    #[test]
    fn the_gate_refuses_when_ci_never_finishes_or_never_ran() {
        let repo = Repo::new("pending");
        for run in ["in_progress null https://ci", "queued null https://ci", ""] {
            assert!(repo.gate("v1.2.3", run)[0].starts_with("CI has not finished"), "{run}");
        }
    }

    #[test]
    fn the_gate_waits_for_ci_to_finish() {
        let mut runs = ["", "in_progress null https://ci", GREEN].into_iter();
        let mut ci = || Ok(runs.next().expect("asked again after success").to_owned());
        assert!(wait_for_ci(&mut ci, Duration::ZERO).is_ok());
    }

    #[test]
    fn the_gate_refuses_a_missing_or_empty_changelog_section() {
        let repo = Repo::new("changelog");
        for text in ["# Changelog\n\n## v1.2.30 (2026-12-01)\n\n- x\n", "# C\n\n## v1.2.3 (2026-12-01)\n\n### Fixed\n"]
        {
            repo.put(CHANGELOG, text);
            repo.commit("release: v1.2.3");
            assert_eq!(repo.gate("v1.2.3", GREEN), ["CHANGELOG.md has no entries under \"## v1.2.3\""]);
        }
    }

    #[test]
    fn the_gate_refuses_a_missing_results_file() {
        let repo = Repo::new("results");
        fs::remove_file(repo.0.join("bench/results/v1.2.3.md")).expect("removes");
        repo.commit("release: v1.2.3");
        assert!(repo.gate("v1.2.3", GREEN)[0].starts_with("bench/results/v1.2.3.md is missing"));
    }

    #[test]
    fn prepare_writes_every_place_and_a_second_run_writes_nothing() {
        let repo = Repo::new("prepare");
        let next = Version(1, 3, 0);
        prepare(&repo.0, next).expect("prepares");
        assert_eq!(place_problems(&repo.0).expect("reads"), [""; 0]);
        assert_eq!(current(&repo.0).expect("reads"), next);
        assert_eq!(read(&repo.0, "Cargo.lock").expect("reads").matches("version = \"1.3.0\"").count(), 2);
        let changelog = read(&repo.0, CHANGELOG).expect("reads");
        let expected = format!(
            "## Unreleased\n\n## v1.3.0 ({})\n\n### Fixed\n\n- A bug.\n\n## v1.2.3 (2026-12-01)",
            output(&repo.0, "date", &["-u", "+%F"]).expect("date")
        );
        assert!(changelog.contains(&expected), "{changelog}");
        let written = git(&repo.0, &["diff"]).expect("diffs");
        prepare(&repo.0, next).expect("again");
        assert_eq!(git(&repo.0, &["diff"]).expect("diffs"), written);
    }

    #[test]
    fn prepare_refuses_an_old_version_a_dirty_tree_and_no_changes() {
        let repo = Repo::new("refusals");
        repo.git(&["tag", "v1.2.3"]);
        for old in [V, Version(1, 2, 2)] {
            assert!(refused(prepare(&repo.0, old))[0].contains("is not newer than 1.2.3"));
        }
        repo.put("new.txt", "x");
        assert!(refused(prepare(&repo.0, Version(1, 2, 4)))[0].contains("uncommitted"));
        repo.put(CHANGELOG, "# C\n\n## Unreleased\n\n### Fixed\n\n## v1.2.3 (2026-12-01)\n\n- x\n");
        repo.commit("docs: x");
        assert!(refused(prepare(&repo.0, Version(1, 2, 4)))[0].contains("no entry under \"## Unreleased\""));
    }
}
