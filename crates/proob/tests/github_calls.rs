//! How often a run asks GitHub, against a GitHub served over HTTP: the real
//! client, the call budget and the fact cache, in GitHub Actions and outside.
mod common;

use common::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

/// A scenario served as the REST API, and every request it answered.
#[derive(Clone)]
struct Served {
    url: String,
    scenario: Arc<Mutex<Value>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Served {
    fn new(scenario: Value) -> Served {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let served = Served { url, scenario: Arc::new(Mutex::new(scenario)), asked: Arc::default() };
        let server = served.clone();
        std::thread::spawn(move || listener.incoming().flatten().for_each(|stream| server.answer(stream)));
        served
    }

    fn answer(&self, mut stream: TcpStream) {
        let mut lines = BufReader::new(stream.try_clone().expect("clone")).lines().map_while(Result::ok);
        let request = lines.next().unwrap_or_default();
        lines.take_while(|l| !l.is_empty()).for_each(drop);
        let target = request.split(' ').nth(1).unwrap_or_default().to_string();
        let answer = lookup(&self.scenario.lock().expect("scenario"), &target);
        self.asked.lock().expect("log").push(target);
        let (status, body) = answer.map_or(("404 Not Found", "{}".to_string()), |v| ("200 OK", v.to_string()));
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    /// The requests since the last call, with how often each was made.
    fn take_asked(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for target in std::mem::take(&mut *self.asked.lock().expect("log")) {
            *counts.entry(target).or_default() += 1;
        }
        counts
    }
}

/// GitHub's answer to a path; `None` is a 404.
fn lookup(s: &Value, target: &str) -> Option<Value> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let parts: Vec<&str> = path.strip_prefix("/repos/acme/widgets/")?.split('/').collect();
    let found = |v: &Value| (!v.is_null()).then(|| v.clone());
    match parts[..] {
        ["commits", sha, "pulls"] => Some(found(&s["pulls_for_commit"][sha]).unwrap_or(json!([]))),
        ["commits", sha] => found(&s["commits"][sha]),
        ["pulls", n] => found(&s["pulls"][n]),
        ["pulls", n, "reviews"] => Some(found(&s["reviews"][n]).unwrap_or(json!([]))),
        ["pulls", n, "commits"] => found(&s["pull_commits"][n]),
        ["collaborators", login, "permission"] => found(&s["permissions"][login]),
        ["contents", ..] => {
            let rev = query.split('&').find_map(|q| q.strip_prefix("ref="))?;
            let sha = found(&s["blobs"][format!("{rev}:{}", parts[1..].join("/"))])?;
            Some(json!({ "type": "file", "sha": sha }))
        }
        ["branches", _] => found(&s["branch"]),
        ["rules", "branches", _] => found(&s["branch_rules"]),
        _ => None,
    }
}

const RULES: usize = 60;

fn rule(n: usize) -> String {
    property_path(&format!("01J9Z3W1V8Q4K7N2M5R8T1X4{n:02}"))
}

/// Main got `RULES` rules over one file in one commit, PR #7, which bob
/// approved; the branch `pr` (PR #8) changes that file.
fn many_rules() -> (TempRepo, Value) {
    let repo = TempRepo::new();
    repo.write("src/lib.rs", "pub fn f() {}\n");
    repo.write("proob/config.toml", CONFIG_TOML);
    for n in 0..RULES {
        let id = rule(n).replace("proob/properties/", "").replace(".toml", "");
        repo.write(&rule(n), &property_toml(&id, &format!("rule {n:02}"), &["src/lib.rs"], "test"));
    }
    let c1 = repo.commit("introduce proob (PR #7)", NOW - 10 * DAY);
    repo.branch("pr");
    repo.write("src/lib.rs", "pub fn f() -> u8 { 1 }\n");
    let c2 = repo.commit("touch the file", NOW - DAY);
    let governed: Vec<String> = (0..RULES).map(rule).chain(["proob/config.toml".to_string()]).collect();
    let paths: Vec<&str> = governed.iter().map(String::as_str).collect();
    let mut scenario = ScenarioBuilder::new();
    scenario
        .governance(true, true, true, true)
        .merged_pr(7, ALICE, &c1, &paths)
        .review(7, 701, BOB, "APPROVED", &c1)
        .open_pr(8, ALICE, &c2)
        .pr_commit(8, ALICE, &c2, &["src/lib.rs"], &[&c1]);
    for path in paths {
        scenario.blob(&c1, path, Some(&repo.blob(&c1, path)));
    }
    (repo, scenario.build())
}

/// `proob check` with a token, on a runner or on a laptop. `tmp` is the
/// machine's temporary directory.
fn check(repo: &TempRepo, github: &Served, tmp: &Path, in_actions: bool) -> Command {
    let mut cmd = repo.proob();
    cmd.args(["check", "--base", "main", "--head", "pr", "--pr", "8", "--json"])
        .env("GITHUB_TOKEN", "ghp_simulatedsimulatedsimulatedsimula")
        .env("GITHUB_REPOSITORY", "acme/widgets")
        .env("GITHUB_API_URL", &github.url)
        .env("TMPDIR", tmp)
        .env("TMP", tmp);
    if in_actions {
        cmd.env("GITHUB_ACTIONS", "true");
    }
    cmd
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    entries.flat_map(|p| if p.is_dir() { files_under(&p) } else { vec![p] }).collect()
}

fn tmp() -> TempDir {
    tempfile::tempdir().expect("tempdir")
}

/// Sixty rules that came in with one commit share its pull request, review and
/// commits: each is asked for once, and every rule is read within the budget.
#[test]
fn a_run_in_actions_asks_github_each_question_once() {
    let (repo, scenario) = many_rules();
    let (github, tmp) = (Served::new(scenario), tmp());
    let out = run(&mut check(&repo, &github, tmp.path(), true));
    let report = out.json();
    assert_eq!(out.code, 0, "{}", report["headline"]);
    let rows = report["properties"].as_array().expect("rows");
    assert_eq!(rows.len(), RULES);
    for row in rows {
        assert_eq!((&row["affected"], &row["reason"]), (&json!(true), &json!("no adapter")), "{row}");
    }
    let asked = github.take_asked();
    let once = ["/pulls/7", "/commits/", "/contents/", "/collaborators/"];
    let again: Vec<_> = asked.iter().filter(|(q, n)| **n > 1 && once.iter().any(|o| q.contains(o))).collect();
    assert!(again.is_empty(), "asked again: {again:?}");
    // One call per rule, for its own file, and a few for the whole run.
    let calls: usize = asked.values().sum();
    assert!((RULES..RULES + 30).contains(&calls), "{calls} calls: {asked:#?}");
    assert_eq!(report["inputs"]["calls_spent"], calls);
    assert_eq!(files_under(tmp.path()), Vec::<PathBuf>::new(), "what the run kept is gone");
    assert!(!repo.root().join("proob/.cache/facts").exists(), "nothing is written to the checkout");
}

/// A cache in the checkout says bob approved; GitHub says nobody did. On a
/// laptop the cache is the user's own and counts, in Actions it does not.
#[test]
fn a_cache_in_the_checkout_is_ignored_in_actions() {
    let (repo, mut scenario) = many_rules();
    let (github, tmp) = (Served::new(scenario.clone()), tmp());
    let facts = repo.root().join("proob/.cache/facts");
    let signature = |in_actions| {
        let report = run(&mut check(&repo, &github, tmp.path(), in_actions)).json();
        report["properties"][0]["status"]["decl"]["sig"].as_str().unwrap_or("none").to_string()
    };
    assert_eq!(signature(false), "team", "approved, and now cached");
    let planted = files_under(&facts);
    assert!(planted.iter().any(|p| p.ends_with("reviews/7.json")), "{planted:?}");

    scenario["reviews"] = json!({});
    *github.scenario.lock().expect("scenario") = scenario;
    assert_eq!(signature(false), "team", "the planted review is one a run could believe");
    github.take_asked();
    assert_eq!(signature(true), "self_signed");
    assert!(github.take_asked().keys().any(|q| q.contains("/pulls/7/reviews")), "GitHub was asked");
    assert_eq!(files_under(&facts), planted, "and the planted cache is as it was");
}

/// `check` on a laptop, where only `origin` says which repository to ask.
/// The GitHub it is set up for is the local one, on 127.0.0.1.
fn check_by_origin(repo: &TempRepo, github: &Served, tmp: &Path, origin: &str) -> Run {
    repo.git(&["config", "remote.origin.url", origin]);
    run(check(repo, github, tmp, false).env_remove("GITHUB_REPOSITORY"))
}

/// A repository of the same name on another server is somebody else's: GitHub
/// is not asked, and what it said before is not used either.
#[test]
fn an_origin_on_another_server_never_reaches_github() {
    let (repo, scenario) = many_rules();
    let (github, tmp) = (Served::new(scenario), tmp());
    let before = check_by_origin(&repo, &github, tmp.path(), "https://127.0.0.1/acme/widgets.git");
    assert_eq!(before.json()["properties"][0]["status"]["decl"]["sig"], "team", "approved, and now cached");
    github.take_asked();

    for origin in ["https://git.example.com/acme/widgets.git", "https://127.0.0.1@git.example.com/acme/widgets"] {
        let out = check_by_origin(&repo, &github, tmp.path(), origin);
        let report = out.json();
        assert_eq!(github.take_asked(), BTreeMap::new(), "{origin}");
        assert_eq!(out.code, 1, "as without a remote: {}", report["headline"]);
        assert_eq!(report["verification"]["state"], "unverified");
        assert_eq!(report["verification"]["reason"], "not_on_github");
        assert_eq!(report["footer"]["approvals_verified"], "no");
        assert_eq!(report["inputs"]["repository"], Value::Null);
        let note = "origin is on git.example.com, and proob reads approvals only from GitHub (127.0.0.1), so it can verify none here; `proob run` still works";
        assert!(report["notes"].as_array().expect("notes").contains(&json!(note)), "{}", report["notes"]);
        for row in report["properties"].as_array().expect("rows") {
            assert_eq!((&row["verification"], &row["verdict"]), (&json!("not_on_github"), &Value::Null), "{row}");
        }
        let status = run(repo.proob().args(["status"]).env("GITHUB_API_URL", &github.url));
        assert_eq!(status.code, 0, "{}", status.stderr);
        assert!(status.stdout.contains("[unverified: origin is on git.example.com, not on GitHub (127.0.0.1)]"));
        assert!(status.stdout.contains(note), "{}", status.stdout);
        assert!(!status.stdout.contains("no GitHub token"), "a token would not help: {}", status.stdout);
    }
}

/// `GITHUB_REPOSITORY` decides over `origin`, and every form of the output names what was asked.
#[test]
fn the_report_names_the_repository_it_asked() {
    let (repo, scenario) = many_rules();
    let (github, tmp) = (Served::new(scenario), tmp());
    repo.git(&["remote", "add", "origin", "https://git.example.com/other/name.git"]);
    let report = run(&mut check(&repo, &github, tmp.path(), false)).json();
    assert_eq!(report["inputs"]["repository"], "127.0.0.1/acme/widgets");
    assert!(github.take_asked().keys().all(|q| q.starts_with("/repos/acme/widgets/")));
    let status = run(repo
        .proob()
        .arg("status")
        .env("GITHUB_TOKEN", "ghp_simulatedsimulatedsimulatedsimula")
        .env("GITHUB_REPOSITORY", "acme/widgets")
        .env("GITHUB_API_URL", &github.url));
    assert!(status.stdout.contains("- GitHub repository: 127.0.0.1/acme/widgets\n"), "{}", status.stdout);
}

/// An ssh alias is GitHub when ssh's own config says so, and `insteadOf` is
/// applied as git applies it.
#[cfg(unix)]
#[test]
fn an_ssh_alias_and_instead_of_are_resolved() {
    use std::os::unix::fs::PermissionsExt;
    let (repo, scenario) = many_rules();
    let (github, tmp) = (Served::new(scenario), tmp());
    let ssh = repo.gh_config.path().join("bin/ssh");
    let script = "#!/bin/sh\ncase \"$1 $2\" in\n'-G work-alias') echo 'user git'; echo 'hostname 127.0.0.1';;\n'-G other') echo 'hostname git.example.com';;\n*) exit 1;;\nesac\n";
    std::fs::write(&ssh, script).expect("ssh");
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    repo.git(&["config", "url.git@work-alias:.insteadOf", "gh:"]);
    for origin in ["git@work-alias:acme/widgets.git", "gh:acme/widgets.git"] {
        let report = check_by_origin(&repo, &github, tmp.path(), origin).json();
        assert_eq!(report["inputs"]["repository"], "127.0.0.1/acme/widgets", "{origin}: {}", report["headline"]);
        assert!(!github.take_asked().is_empty(), "{origin}");
    }
    let report = check_by_origin(&repo, &github, tmp.path(), "git@other:acme/widgets.git").json();
    assert_eq!(report["verification"]["reason"], "not_on_github");
    assert_eq!(github.take_asked(), BTreeMap::new());
}
