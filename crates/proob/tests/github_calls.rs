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
