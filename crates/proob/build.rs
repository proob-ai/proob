//! Embeds the Action reference that `proob init` writes into customer
//! workflows. A release build runs in GitHub Actions, where `GITHUB_SHA` is the
//! release commit, so the rendered workflows pin `proob-ai/proob@<sha>` with
//! the version as a comment. `PROOB_ACTION_SHA` overrides it. A build with
//! neither (a local build) can only pin the version tag, and says so in the
//! comment it writes.
//!
//! Also embeds the commit the binary was built from, for `proob --version`.
fn main() {
    println!("cargo:rerun-if-env-changed=PROOB_ACTION_SHA");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let sha = ["PROOB_ACTION_SHA", "GITHUB_SHA"]
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| is_full_sha(s));
    let (pin, comment) = match sha {
        Some(sha) => (format!("proob-ai/proob@{sha}"), format!("# v{version}")),
        None => (format!("proob-ai/proob@v{version}"), "# pin to a commit SHA before relying on this gate".to_string()),
    };
    println!("cargo:rustc-env=PROOB_ACTION_PIN={pin}");
    println!("cargo:rustc-env=PROOB_ACTION_PIN_COMMENT={comment}");
    println!("cargo:rustc-env=PROOB_ACTION_PINNED_BY_SHA={}", comment.starts_with("# v"));
    let long = match git_commit() {
        Some(commit) => format!("{version} ({commit})"),
        None => version,
    };
    println!("cargo:rustc-env=PROOB_LONG_VERSION={long}");
}

/// The commit `proob --version` names: the short HEAD, `-dirty` when tracked
/// files differ from it. None outside a git checkout (a crates.io or tarball
/// build, which carries `.cargo_vcs_info.json`), or when git is missing.
/// Reruns only when HEAD, the branch it points to, or the index moves, so an
/// edit to a tracked file is reflected at the next commit or `git add`.
fn git_commit() -> Option<String> {
    if std::path::Path::new(".cargo_vcs_info.json").exists() {
        return None;
    }
    let commit = git(&["rev-parse", "--short=12", "HEAD"])?;
    let mut watched = vec!["HEAD".to_string(), "index".to_string()];
    watched.extend(git(&["symbolic-ref", "-q", "HEAD"]));
    for name in watched {
        // A packed ref has no file of its own; watching a missing path would rerun every build.
        let path = git(&["rev-parse", "--git-path", &name])
            .filter(|p| std::path::Path::new(p).exists())
            .or_else(|| git(&["rev-parse", "--git-path", "packed-refs"]));
        if let Some(path) = path {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    Some(if dirty { format!("{commit}-dirty") } else { commit })
}

/// Trimmed stdout of a successful git command.
fn git(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Forty (SHA-1) or sixty-four (SHA-256) hex characters.
fn is_full_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
