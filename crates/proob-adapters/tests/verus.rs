//! The Verus adapter against `tests/fixtures/verus-crate`: discovery and
//! binding sets (pure), the argv it builds (pure), the parser on the captured
//! verifier outputs, and real runs through `cargo verus`. Real runs need the
//! toolchain (`PROOB_VERUS_DIR`, `PATH`, or tools/get-verus.sh's cache); when
//! none is found they say so and return, since the plain-cargo CI job has no
//! Verus. Tests that edit files work on a copy; every copy shares one
//! build directory through `CARGO_TARGET_DIR`, so `vstd` is built once.
use proob_adapters::argv::Checked;
use proob_adapters::label::Label;
use proob_adapters::rust::RustAdapter;
use proob_adapters::rust::scan::fn_after;
use proob_adapters::verus::check::{Judged, judge, missing, partial_dir, plan_clean, plan_crate, plan_item};
use proob_adapters::verus::discover::verified_packages;
use proob_adapters::verus::mutate::{OPERATOR_SET, Operator, mutants};
use proob_adapters::verus::scan::{Bound, rewriter, scan};
use proob_adapters::verus::score::{Fate, fate};
use proob_adapters::verus::tools::{Resolution, Toolchain, resolve};
use proob_adapters::verus::{VerusAdapter, parse_check_ref};
use proob_adapters::{
    Adapter, AdapterError, Binding, Budget, Cases, CheckOutcome, ProofMeasure, ScoreOutcome, Seed, Tally, TokenProblem,
};
use proob_core::types::Kind;
use proob_facts::ulid;
use proob_spawn::Output;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const A: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XVA";
const B: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XVB";
/// A fresh id the edit tests put where they need a token.
const C: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XVC";
/// `classify`: a body that is one `match` of constructors.
const E: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XVE";
/// `ordered`: braces inside the `ensures`.
const F: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XVF";

fn id(text: &str) -> u128 {
    ulid::decode(text).expect("ulid")
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/verus-crate")
        .canonicalize()
        .expect("fixture exists")
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repo root")
}

fn captures() -> PathBuf {
    fixture().join("captures")
}

/// Builds go under the workspace's target directory, not the fixture's.
fn adapter() -> VerusAdapter {
    VerusAdapter::at(".").with_tool_env(vec![(
        OsString::from("CARGO_TARGET_DIR"),
        OsString::from(concat!(env!("CARGO_TARGET_TMPDIR"), "/verus-crate")),
    )])
}

fn discover(repo: &Path) -> Vec<Binding> {
    adapter().discover(repo).expect("discovery succeeds")
}

fn binding(repo: &Path, id_text: &str) -> Binding {
    discover(repo).into_iter().find(|b| b.id == id(id_text)).unwrap_or_else(|| panic!("{id_text} is bound"))
}

fn paths(list: &[&str]) -> Vec<PathBuf> {
    list.iter().map(PathBuf::from).collect()
}

/// For a check of a copy: it builds inside the copy, so is deleted with it.
fn copy_adapter() -> VerusAdapter {
    VerusAdapter::at(".").with_tool_env(vec![(OsString::from("CARGO_TARGET_DIR"), OsString::from("target"))])
}

fn copy_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("tempdir");
    proob_adapters::verus::score::copy_tree(&fixture(), dir.path()).expect("copy");
    dir
}

fn edit(root: &Path, rel: &str, f: impl FnOnce(String) -> String) {
    let path = root.join(rel);
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, f(text)).expect("write");
}

/// The toolchain, or a note and `None` when this machine has none.
fn toolchain() -> Option<Toolchain> {
    match resolve(adapter().tool_env()) {
        Resolution::Ready(tc) => Some(tc),
        Resolution::Missing { reason, .. } => {
            eprintln!("skipped: {reason}");
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[test]
fn discover_finds_the_annotated_items_and_the_crates_binding_set() {
    let found = discover(&fixture());
    let ids: Vec<u128> = found.iter().map(|b| b.id).collect();
    assert_eq!(ids, vec![id(A), id(B), id(E), id(F)], "sorted by token location");
    let a = binding(&fixture(), A);
    assert_eq!(a.check_ref, "clamp clamp");
    assert_eq!(a.kind, Kind::Proof);
    assert_eq!(
        a.files,
        paths(&["Cargo.toml", "clamp/Cargo.toml", "clamp/src/lib.rs", "rust-toolchain.toml"]),
        "the whole crate plus its pins"
    );
    assert_eq!(a.token.to_string(), "clamp/src/lib.rs:10");
    let b = binding(&fixture(), B);
    assert_eq!(b.check_ref, "clamp smaller");
    assert_eq!(b.files, a.files, "two items in one verified crate share its binding set");
    assert_eq!(b.binding_hash, a.binding_hash);
    assert_eq!(b.token.to_string(), "clamp/src/lib.rs:30");
    assert_eq!(binding(&fixture(), E).check_ref, "clamp classify");
    assert_eq!(binding(&fixture(), F).check_ref, "clamp ordered");
}

#[test]
fn changing_the_toolchain_pin_or_the_vstd_pin_changes_the_binding_hash() {
    let copy = copy_fixture();
    let before = binding(copy.path(), A).binding_hash;
    edit(copy.path(), "rust-toolchain.toml", |t| t.replace("1.99.1", "1.99.2"));
    let after_toolchain = binding(copy.path(), A).binding_hash;
    assert_ne!(after_toolchain, before, "rust-toolchain.toml is a member");
    edit(copy.path(), "Cargo.toml", |t| t.replace("2026-10-25-0158", "2026-10-18-0147"));
    assert_ne!(binding(copy.path(), A).binding_hash, after_toolchain, "the workspace root pins vstd");
    // A comment in the source is content too: the crate is the unit of approval.
    edit(copy.path(), "clamp/src/lib.rs", |t| format!("{t}// a trailing comment\n"));
    let after_source = binding(copy.path(), A).binding_hash;
    assert_ne!(after_source, after_toolchain);
    assert_eq!(binding(copy.path(), B).binding_hash, after_source, "and B shares it");
}

/// A verified path dependency is trusted by the proof, so it is a member
/// wherever the manifest lists it, for this system or another.
#[test]
fn a_verified_path_dependency_listed_for_one_system_is_a_member_like_any_other() {
    const LEMMA: &str = "use vstd::prelude::*;\nverus! {\npub proof fn hint() ensures true {}\n}\n";
    let manifest = |name: &str, deps: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion.workspace = true\nedition.workspace = true\n\n[package.metadata.verus]\nverify = true\n\n{deps}"
        )
    };
    let bound_with = |listed: &str| {
        let copy = copy_fixture();
        let root = copy.path();
        edit(root, "Cargo.toml", |t| {
            t.replace("[workspace.dependencies]\n", "[workspace.dependencies]\ndep = { path = \"dep\" }\n")
        });
        edit(root, "clamp/Cargo.toml", |t| format!("{t}\n{listed}\n"));
        // `dep` lists `deeper` for one system too.
        for (name, deps) in
            [("dep", "[target.'cfg(windows)'.dependencies]\ndeeper = { path = \"../deeper\" }\n"), ("deeper", "")]
        {
            std::fs::create_dir_all(root.join(name).join("src")).expect("dir");
            std::fs::write(root.join(name).join("Cargo.toml"), manifest(name, deps)).expect("manifest");
            std::fs::write(root.join(name).join("src/lib.rs"), LEMMA).expect("source");
        }
        let before = binding(root, A);
        let changed = |rel: &str| {
            edit(root, rel, |t| t.replace("ensures true", "ensures false"));
            binding(root, A).binding_hash != before.binding_hash
        };
        (before.files.clone(), changed("dep/src/lib.rs"), changed("deeper/src/lib.rs"))
    };
    let plain = bound_with("[dependencies.dep]\npath = \"../dep\"");
    assert!(plain.0.contains(&PathBuf::from("dep/src/lib.rs")), "{:?}", plain.0);
    for listed in [
        "[target.'cfg(unix)'.dependencies]\ndep = { path = \"../dep\" }",
        "[target.x86_64-pc-windows-msvc.dependencies]\ndep = { workspace = true }",
    ] {
        assert_eq!(bound_with(listed), (plain.0.clone(), true, true), "{listed}");
    }
    // `pub use` in a crate that is not verified hands `dep`'s lemmas on.
    let copy = copy_fixture();
    let root = copy.path();
    edit(root, "clamp/Cargo.toml", |t| format!("{t}\n[dependencies.mid]\npath = \"../mid\"\n"));
    for (name, text) in [
        ("mid", "[package]\nname = \"mid\"\n[dependencies]\ndep = { path = \"../dep\" }\n".to_string()),
        ("dep", manifest("dep", "")),
    ] {
        std::fs::create_dir_all(root.join(name).join("src")).expect("dir");
        std::fs::write(root.join(name).join("Cargo.toml"), text).expect("manifest");
        std::fs::write(root.join(name).join("src/lib.rs"), LEMMA).expect("source");
    }
    let files = binding(root, A).files;
    assert!(files.contains(&PathBuf::from("dep/src/lib.rs")), "{files:?}");
    assert!(!files.contains(&PathBuf::from("mid/src/lib.rs")), "not verified, so nothing in it is trusted: {files:?}");
    // Neither can carry an assumption into the proof: the crate cannot name them.
    for listed in
        ["[build-dependencies]\ndep = { path = \"../dep\" }", "[dev-dependencies]\ndep = { path = \"../dep\" }"]
    {
        assert_eq!(bound_with(listed).0, binding(&fixture(), A).files, "{listed}");
    }
}

/// Cargo looks a `workspace = true` up in the workspace the crate belongs to,
/// not in the adapter's root, and builds a patched crate from its path.
#[test]
fn a_verified_crate_named_in_a_workspace_manifest_is_a_member_with_that_manifest() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let write = |rel: &str, text: &str| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    };
    let package = |name: &str, rest: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n[package.metadata.verus]\nverify = true\n{rest}\n")
    };
    let item = format!("use vstd::prelude::*;\nverus! {{\n// proob:{A}\npub fn f() {{}}\n}}\n");
    write("sub/vc/src/lib.rs", &item);
    for name in ["dep", "other/dep2", "patched"] {
        write(&format!("{name}/src/lib.rs"), "");
    }
    write("dep/Cargo.toml", &package("dep", ""));
    write("patched/Cargo.toml", &package("patched", ""));
    write(
        "other/Cargo.toml",
        "[workspace]\nmembers = [\"dep2\"]\n[workspace.dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write("other/dep2/Cargo.toml", &package("dep2", "[dependencies]\ndep.workspace = true"));
    let files = |workspace: &str, deps: &str| {
        write("Cargo.toml", &format!("[workspace]\nmembers = [\"sub/vc\"]\n{workspace}\n"));
        write("sub/vc/Cargo.toml", &package("vc", deps));
        VerusAdapter::at("sub/vc").discover(root).map(|mut b| b.remove(0).files)
    };
    let own = ["sub/vc/Cargo.toml", "sub/vc/src/lib.rs"];
    let with = |more: &[&str]| {
        let mut all = paths(&[more, &own].concat());
        all.sort();
        all
    };
    const DEP: &str = "[workspace.dependencies]\ndep = { path = \"dep\" }\nplain = \"1\"";
    assert_eq!(
        files(DEP, "[dependencies]\ndep.workspace = true").expect("found"),
        with(&["Cargo.toml", "dep/Cargo.toml", "dep/src/lib.rs"])
    );
    assert_eq!(files(DEP, "[dependencies]\nplain.workspace = true").expect("found"), with(&[]), "from a registry");
    assert_eq!(
        files("", "[dependencies]\ndep2 = { path = \"../../other/dep2\" }").expect("found"),
        with(&[
            "dep/Cargo.toml",
            "dep/src/lib.rs",
            "other/Cargo.toml",
            "other/dep2/Cargo.toml",
            "other/dep2/src/lib.rs"
        ]),
        "a dependency of another workspace"
    );
    assert_eq!(
        files("[patch.crates-io]\npatched = { path = \"patched\" }", "[dependencies]\npatched = \"0.1\"")
            .expect("found"),
        with(&["Cargo.toml", "patched/Cargo.toml", "patched/src/lib.rs"])
    );
    // A workspace that excludes the crate is not its workspace: with no other, its own `[patch]` counts.
    const OWN: &str = "[dependencies]\npatched = \"0.1\"\n[patch.crates-io]\npatched = { path = \"../../patched\" }";
    let patched = with(&["patched/Cargo.toml", "patched/src/lib.rs"]);
    assert_eq!(files("exclude = [\"sub\"]", OWN).expect("found"), paths(&own), "a member named in full stays one");
    write("sub/Cargo.toml", "[workspace]\nexclude = [\"vc\"]\n[workspace.dependencies]\ndep = \"1\"\n");
    assert_eq!(
        files(DEP, "[dependencies]\ndep.workspace = true").expect("found"),
        with(&["Cargo.toml", "dep/Cargo.toml", "dep/src/lib.rs"]),
        "the next workspace upward"
    );
    std::fs::remove_file(root.join("sub/Cargo.toml")).expect("remove");
    let excluded = |deps: &str| {
        write("Cargo.toml", "[workspace]\nmembers = [\"sub/*\"]\nexclude = [\"sub/vc\"]\n");
        write("sub/vc/Cargo.toml", &package("vc", deps));
        VerusAdapter::at("sub/vc").discover(root).map(|mut b| b.remove(0).files)
    };
    assert_eq!(excluded(OWN).expect("found"), patched);
    let replace = "[dependencies]\npatched = \"0.1\"\n[replace]\n\"patched:0.1.0\" = { path = \"../../patched\" }";
    let err = excluded(replace).expect_err("never skipped").to_string();
    assert!(err.contains("`[replace]`") && err.contains("sub/vc/Cargo.toml"), "{err}");

    let err = files("", "[dependencies]\ndep.workspace = true").expect_err("never skipped").to_string();
    assert!(err.contains("`dep` says `workspace = true`") && err.contains("sub/vc/Cargo.toml"), "{err}");
}

/// Cargo goes on past a workspace that does not list the crate, and follows
/// the `package.workspace` of a package on the way. proob does neither, so it
/// must say so and not read the patches of the wrong one.
#[test]
fn a_crate_that_two_workspaces_could_hold_is_an_error_until_one_is_named() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("real path");
    let write = |rel: &str, text: &str| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    };
    let package = |name: &str, more: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{more}\n")
    };
    let verified = "[package.metadata.verus]\nverify = true";
    let vc = |more: &str| write("in/vc/Cargo.toml", &package("vc", &format!("{more}\n{verified}")));
    let patched = |workspace: &str, up: &str, dep: &str| {
        format!("[workspace]\n{workspace}\n[patch.crates-io]\n{dep} = {{ path = \"{up}{dep}\" }}\n")
    };
    for dep in ["dep_out", "dep_in", "dep_ws"] {
        write(&format!("{dep}/Cargo.toml"), &package(dep, verified));
        write(&format!("{dep}/src/lib.rs"), "");
    }
    write("in/src/lib.rs", "");
    write("in/vc/src/lib.rs", &format!("use vstd::prelude::*;\nverus! {{\n// proob:{A}\npub fn f() {{}}\n}}\n"));
    // The workspace proob reads, told by the crate its `[patch]` names; and cargo's own answer.
    let found = || -> Result<PathBuf, String> {
        let files = VerusAdapter::at("in/vc").discover(&root).map_err(|e| e.to_string())?.remove(0).files;
        let of = [("dep_out", ""), ("dep_in", "in"), ("dep_ws", "ws")];
        let (_, dir) = of.iter().find(|(d, _)| files.contains(&Path::new(d).join("src/lib.rs"))).expect("a patch");
        Ok(root.join(dir).join("Cargo.toml"))
    };
    let cargo = || {
        let args = ["locate-project", "--workspace", "--message-format", "plain", "--offline"];
        let out =
            std::process::Command::new("cargo").args(args).current_dir(root.join("in/vc")).output().expect("cargo");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
    };
    let refused = |names: &[&str]| {
        let err = found().expect_err("two could hold it");
        assert!(names.iter().all(|n| err.contains(&format!("`{}`", root.join(n).display()))), "{names:?}: {err}");
        assert!(err.contains("which workspace") && err.contains("`exclude`"), "{err}");
    };
    let agreed = |rel: &str| {
        assert_eq!(found().expect(rel), root.join(rel));
        assert_eq!(cargo(), root.join(rel));
    };

    // One workspace: a member that is only a path dependency stays one.
    vc("");
    let holder = package("in", "[dependencies]\nvc = { path = \"vc\" }");
    write("in/Cargo.toml", &format!("{holder}{}", patched("", "../", "dep_in")));
    agreed("in/Cargo.toml");

    // Two, and the nearest is silent.
    write("Cargo.toml", &patched("members = [\"in/vc\"]", "", "dep_out"));
    refused(&["in/Cargo.toml", "Cargo.toml"]);
    write("in/other/Cargo.toml", &package("other", ""));
    write("in/other/src/lib.rs", "");
    write("in/Cargo.toml", &patched("members = [\"other\"]", "../", "dep_in"));
    refused(&["in/Cargo.toml", "Cargo.toml"]);
    // Each way out the message gives, and a nearest workspace that lists the crate by a pattern.
    write("in/Cargo.toml", &patched("members = [\"other\"]\nexclude = [\"vc\"]", "../", "dep_in"));
    agreed("Cargo.toml");
    write("in/Cargo.toml", &patched("members = [\"other\"]", "../", "dep_in"));
    vc("workspace = \"../..\"");
    agreed("Cargo.toml");
    vc("");
    write("in/Cargo.toml", &patched("members = [\"v*\"]", "../", "dep_in"));
    agreed("in/Cargo.toml");

    // A package on the way that points elsewhere, below a workspace and alone.
    write("ws/Cargo.toml", &patched("members = [\"../in\", \"../in/vc\"]", "../", "dep_ws"));
    write("in/Cargo.toml", &package("in", "workspace = \"../ws\""));
    refused(&["in/Cargo.toml", "ws/Cargo.toml", "Cargo.toml"]);
    std::fs::remove_file(root.join("Cargo.toml")).expect("remove");
    refused(&["in/Cargo.toml", "ws/Cargo.toml"]);
    vc("workspace = \"../../ws\"");
    agreed("ws/Cargo.toml");
    // One that points at the workspace above it anyway changes nothing.
    vc("");
    write("Cargo.toml", &patched("members = [\"in\", \"in/vc\"]", "", "dep_out"));
    write("in/Cargo.toml", &package("in", "workspace = \"..\""));
    agreed("Cargo.toml");
}

#[test]
fn a_crate_without_verify_true_yields_no_binding_and_an_uncovered_token() {
    let copy = copy_fixture();
    edit(copy.path(), "clamp/Cargo.toml", |t| t.replace("verify = true", "verify = false"));
    assert!(discover(copy.path()).is_empty(), "nothing is verified, so nothing binds");
    assert!(verified_packages(&adapter(), copy.path()).expect("packages").is_empty());
    let uncovered = adapter().uncovered(copy.path()).expect("uncovered");
    let ids: Vec<u128> = uncovered.iter().map(|u| u.id).collect();
    assert_eq!(ids, vec![id(A), id(B), id(E), id(F)]);
    assert_eq!(uncovered[0].token.to_string(), "clamp/src/lib.rs:10");
    assert!(uncovered[0].reason.contains("verify = true"), "{}", uncovered[0].reason);
    assert!(adapter().uncovered(&fixture()).expect("uncovered").is_empty(), "the real fixture covers both");
}

#[test]
fn a_module_that_is_not_utf_8_stops_neither_discovery_nor_the_uncovered_list() {
    let copy = copy_fixture();
    edit(copy.path(), "clamp/src/lib.rs", |t| format!("{t}\n#[cfg(any())]\nmod legacy;\n"));
    let label = format!("// caf\u{e9}\n// proob:{C}\n");
    let latin_1: Vec<u8> = label.chars().map(|c| c as u8).collect();
    std::fs::write(copy.path().join("clamp/src/legacy.rs"), b"// caf\xe9\n").expect("write");
    assert!(binding(copy.path(), A).files.contains(&PathBuf::from("clamp/src/legacy.rs")));

    std::fs::write(copy.path().join("clamp/src/legacy.rs"), latin_1).expect("write");
    edit(copy.path(), "clamp/Cargo.toml", |t| t.replace("verify = true", "verify = false"));
    let uncovered = adapter().uncovered(copy.path()).expect("uncovered");
    assert!(uncovered.iter().any(|u| u.id == id(C)), "{uncovered:?}");
}

#[test]
fn malformed_dangling_outside_and_duplicate_tokens_are_rejected_with_file_and_line() {
    let versioned = copy_fixture();
    edit(versioned.path(), "clamp/src/lib.rs", |t| t.replace(&format!("// proob:{A}"), &format!("// proob:{A}:v2")));
    match adapter().discover(versioned.path()) {
        Err(AdapterError::Token { at, problem: TokenProblem::NotUlid { text, .. } }) => {
            assert_eq!(at.to_string(), "clamp/src/lib.rs:10");
            assert_eq!(text, format!("{A}:v2"));
        }
        other => panic!("{other:?}"),
    }

    let dangling = copy_fixture();
    edit(dangling.path(), "clamp/src/lib.rs", |t| {
        t.replace("} // verus!", &format!("// proob:{C}\npub struct Nothing;\n}} // verus!"))
    });
    assert!(matches!(
        adapter().discover(dangling.path()),
        Err(AdapterError::Token { problem: TokenProblem::NoVerusItem, .. })
    ));

    let outside = copy_fixture();
    edit(outside.path(), "clamp/src/lib.rs", |t| format!("{t}\n// proob:{C}\npub fn plain() {{}}\n"));
    match adapter().discover(outside.path()) {
        Err(AdapterError::Token { problem: TokenProblem::OutsideVerus { function }, .. }) => {
            assert_eq!(function, "plain")
        }
        other => panic!("{other:?}"),
    }

    let duplicate = copy_fixture();
    edit(duplicate.path(), "clamp/src/lib.rs", |t| t.replace(&format!("// proob:{B}"), &format!("// proob:{A}")));
    match adapter().discover(duplicate.path()) {
        Err(AdapterError::Duplicate { id: dup, first, second }) => {
            assert_eq!(dup, A);
            assert_eq!(first.to_string(), "clamp/src/lib.rs:10");
            assert_eq!(second.to_string(), "clamp/src/lib.rs:30");
        }
        other => panic!("{other:?}"),
    }
}

/// proob's own declaration (U14): every proof-backed property binds an exec
/// item of `proob-core`, and the binding set is the crate plus its trusted
/// base and the toolchain pins; the test-backed properties bind integration
/// tests of the unverified crates through the Rust adapter.
#[test]
fn proob_core_is_a_verified_crate_whose_items_carry_proobs_own_bindings() {
    let root = repo_root();
    let names: Vec<String> =
        verified_packages(&VerusAdapter::at("."), &root).expect("packages").into_iter().map(|p| p.name).collect();
    assert!(names.contains(&"proob-core".to_string()) && names.contains(&"proob-trusted".to_string()), "{names:?}");
    let proofs = VerusAdapter::at(".").discover(&root).expect("discovery");
    let refs: Vec<&str> = proofs.iter().map(|b| b.check_ref.as_str()).collect();
    for expected in [
        "proob-core verdict::verdict",
        "proob-core derive::derive",
        "proob-core eligibility::eligibility",
        "proob-core scope_hash::scope_hash",
        "proob-core policy::policy",
        "proob-core evidence_accept::accept_run",
    ] {
        assert!(refs.contains(&expected), "{expected} is bound: {refs:?}");
    }
    assert!(proofs.iter().all(|b| b.kind == Kind::Proof && b.check_ref.starts_with("proob-core ")), "{refs:?}");
    let files = &proofs[0].files;
    for member in [
        "Cargo.toml",
        "rust-toolchain.toml",
        "crates/proob-core/Cargo.toml",
        "crates/proob-core/src/verdict.rs",
        "crates/proob-trusted/Cargo.toml",
        "crates/proob-trusted/src/lib.rs",
    ] {
        assert!(files.contains(&PathBuf::from(member)), "{member} is in the binding set: {files:?}");
    }
    assert!(proofs.iter().all(|b| b.binding_hash == proofs[0].binding_hash), "one verified crate, one binding set");
    // The Rust adapter leaves the verified crates' lib roots alone and binds
    // the test-backed properties in the other crates' integration tests. The
    // Verus adapter reports those same tokens as uncovered (a crate it does
    // not verify), never as errors; the CLI keeps the Rust binding.
    let rust = RustAdapter::at(".").discover(&root).expect("rust discovery");
    let rust_refs: Vec<&str> = rust.iter().map(|b| b.check_ref.as_str()).collect();
    let uncovered = VerusAdapter::at(".").uncovered(&root).expect("uncovered");
    assert!(rust.iter().all(|b| uncovered.iter().any(|u| u.id == b.id && u.token == b.token)), "{uncovered:?}");
    assert!(rust_refs.iter().any(|r| r.starts_with("proob-facts::roundtrip ")), "{rust_refs:?}");
    assert!(rust_refs.iter().any(|r| r.starts_with("proob-effects::cache ")), "{rust_refs:?}");
    assert!(
        rust.iter().all(|b| b.kind == Kind::Test && !b.token.path.starts_with("crates/proob-core/src")),
        "{rust_refs:?}"
    );
}

// ---------------------------------------------------------------------------
// Argv: pure plans
// ---------------------------------------------------------------------------

fn strs(args: &[OsString]) -> Vec<&str> {
    args.iter().filter_map(|a| a.to_str()).collect()
}

fn tc() -> Toolchain {
    Toolchain { dir: PathBuf::from("/opt/verus"), versions: Vec::new() }
}

/// A score works in a copy. A link there must hold the file's text, never lead back to
/// the user's file, and one that leads nowhere must not stop the score.
#[cfg(unix)]
#[test]
fn the_copy_holds_what_links_name_and_leaves_dead_ones_out() {
    use std::os::unix::fs::symlink;
    let (repo, out) = (tempfile::tempdir().expect("tempdir"), tempfile::tempdir().expect("tempdir"));
    let at = |rel: &str| repo.path().join(rel);
    std::fs::create_dir(at("real")).expect("mkdir");
    std::fs::write(at("real/data.txt"), "data").expect("write");
    let links = [
        ("real/data.txt", "file"),
        ("real", "folder"),
        ("missing", "nowhere"),
        ("real/data.txt\n", "newline"),
        (".", "real/itself"),
    ];
    for (target, link) in links {
        symlink(target, at(link)).expect("link");
    }
    symlink(at("real/data.txt"), at("absolute")).expect("link");
    proob_adapters::verus::score::copy_tree(repo.path(), out.path()).expect("copies");
    for name in ["file", "folder/data.txt", "absolute"] {
        let copied = out.path().join(name);
        assert_eq!(std::fs::read_to_string(&copied).expect("read"), "data", "{name}");
        assert!(!copied.is_symlink(), "{name}");
    }
    assert!(!out.path().join("nowhere").is_symlink() && !out.path().join("newline").is_symlink());
}

#[test]
fn the_verify_argv_forwards_no_cheating_after_the_separator() {
    let r = parse_check_ref("clamp clamp").expect("check ref");
    let command = plan_crate(&tc(), &fixture(), Path::new("/t/proob-verus"), &r, 10, Path::new("/l"));
    let args = strs(command.args());
    assert_eq!(command.program(), Path::new("/opt/verus/cargo-verus"));
    assert_eq!(args[..4], ["verus", "verify", "--locked", "-p"]);
    assert_eq!(args[4], "clamp");
    assert!(args.windows(2).any(|w| w == ["--fwd-verus-args-to", "roots"]));
    assert!(args.windows(2).any(|w| w == ["--target-dir", "/t/proob-verus"]));
    let sep = command.separator_index().expect("a separator");
    assert_eq!(
        &args[sep..],
        ["--", "--no-cheating", "--rlimit", "10", "--output-json", "--log", "vir", "--log-dir", "/l"]
    );
}

#[test]
fn the_attribution_argv_names_the_module_and_the_function_after_the_separator() {
    let nested = parse_check_ref("proob-core scope_hash::combine_sorted").expect("check ref");
    let command =
        plan_item(&tc(), &fixture(), Path::new("/t/proob-verus"), &nested, 10, Path::new("/l"), Duration::from_secs(1));
    let args = strs(command.args());
    assert_eq!(args[..2], ["verus", "focus"]);
    let sep = command.separator_index().expect("a separator");
    assert_eq!(
        &args[sep..],
        [
            "--",
            "--no-cheating",
            "--rlimit",
            "10",
            "--output-json",
            "--log",
            "vir",
            "--log-dir",
            "/l",
            "--verify-only-module",
            "scope_hash",
            "--verify-function",
            "combine_sorted"
        ]
    );
    let root = parse_check_ref("clamp clamp").expect("check ref");
    let command =
        plan_item(&tc(), &fixture(), Path::new("/t/proob-verus"), &root, 10, Path::new("/l"), Duration::from_secs(1));
    let args = strs(command.args());
    let sep = command.separator_index().expect("a separator");
    assert_eq!(
        &args[sep..],
        [
            "--",
            "--no-cheating",
            "--rlimit",
            "10",
            "--output-json",
            "--log",
            "vir",
            "--log-dir",
            "/l",
            "--verify-root",
            "--verify-function",
            "clamp"
        ]
    );
    let clean = plan_clean(Path::new("cargo"), &fixture(), &partial_dir(Path::new("/t/proob-verus")), &root);
    assert_eq!(
        strs(clean.args()),
        ["clean", "--locked", "-p", "clamp", "--target-dir", "/t/proob-verus/verus-partial"]
    );
}

#[test]
fn property_derived_values_pass_the_grammars_first() {
    assert!(parse_check_ref("clamp clamp*").is_err());
    assert!(parse_check_ref("clamp --verify-root").is_err());
    assert!(parse_check_ref("-p clamp").is_err());
    assert!(Checked::identifier("clamp").is_ok());
    let mut b = binding(&fixture(), A);
    b.check_ref = "clamp clamp*".to_string();
    assert!(matches!(
        adapter().check(&fixture(), &b, Cases::Exactly(Budget(1)), Seed(1)),
        Err(AdapterError::Binding { .. })
    ));
}

// ---------------------------------------------------------------------------
// Mutants (pure) and the captured verifier outputs
// ---------------------------------------------------------------------------

fn described(text: &str, line: usize) -> Vec<String> {
    mutants(text, line).iter().map(|m| m.describe()).collect()
}

#[test]
fn the_fixture_items_have_the_expected_mutants() {
    let text = std::fs::read_to_string(fixture().join("clamp/src/lib.rs")).expect("read");
    assert_eq!(
        described(&text, 11),
        vec![
            "20:10: `<` -> `>`",
            "20:10: `<` -> `<=`",
            "22:17: `>` -> `<`",
            "22:17: `>` -> `>=`",
            "23:9: then-branch and else-branch swapped"
        ],
        "clamp: the inner `if … else` swaps; the outer one's else is an `if`"
    );
    assert_eq!(
        described(&text, 31),
        vec!["35:10: `<` -> `>`", "35:10: `<` -> `<=`", "36:9: then-branch and else-branch swapped"]
    );
    assert_eq!(
        described(&text, 55),
        vec!["62:26: arm 1 and arm 2 swapped", "63:14: arm 2 and arm 3 swapped"],
        "classify: v1 found nothing in a match of constructors"
    );
    assert_eq!(
        described(&text, 80),
        vec!["86:10: `<` -> `>`", "86:10: `<` -> `<=`", "87:9: then-branch and else-branch swapped"],
        "ordered: v1 took the `ensures`' struct pattern for the body"
    );
    assert_eq!(OPERATOR_SET, "mutants-under-proof-v2");
}

/// U15's first operator set found no mutant for six of the nine bound items
/// of proob-core: spec clauses whose braces were read as the body (`derive`,
/// `eligibility`, `verdict`), and dispatch bodies without an operator
/// (`verdict`, `verdict_scoped`, `policy`, `scope_hash`). Under v2 every
/// item has at least one, so every proof-backed property can reach the kill
/// floor, and the flagship `verdict` has exactly the one-way arm copy its
/// differently-bound arms allow. Pure: the real sources, no toolchain.
#[test]
fn every_bound_item_of_proob_core_has_mutants_under_v2() {
    let root = repo_root();
    let proofs = VerusAdapter::at(".").discover(&root).expect("discovery");
    assert_eq!(proofs.len(), 9, "{proofs:?}");
    for b in &proofs {
        let text = std::fs::read_to_string(root.join(&b.token.path)).expect("source");
        let token = scan(&text).tokens.into_iter().find(|t| t.line == b.token.line).expect("the token");
        let Bound::Item { item, .. } = token.bound else { panic!("{:?}", token.bound) };
        let all = mutants(&text, item.line);
        eprintln!("{}: {} mutants", b.check_ref, all.len());
        for m in &all {
            eprintln!("    {:?} {}", m.operator, m.describe());
        }
        assert!(!all.is_empty(), "{} still has no mutant", b.check_ref);
        if b.check_ref == "proob-core verdict::verdict" {
            let kinds: Vec<(Operator, String)> = all.iter().map(|m| (m.operator, m.change.clone())).collect();
            assert_eq!(kinds, vec![(Operator::ArmSwap, "arm 2 takes arm 1's result".to_string())]);
        }
    }
}

fn captured(stem: &str) -> Output {
    let read = |suffix: &str| std::fs::read(captures().join(format!("{stem}.{suffix}"))).unwrap_or_default();
    let code =
        std::fs::read_to_string(captures().join(format!("{stem}.exit"))).ok().and_then(|t| t.trim().parse().ok());
    Output { code, stdout: read("stdout.txt"), stderr: read("stderr.txt") }
}

#[test]
fn captured_outputs_judge_as_pass_proof_failure_and_error() {
    assert_eq!(judge(&captured("pass")), Judged::Verified);
    match judge(&captured("proof-failed")) {
        Judged::Rejected(diagnostics) => assert!(
            diagnostics.contains("postcondition not satisfied") && diagnostics.contains("clamp/src/lib.rs:"),
            "{diagnostics}"
        ),
        other => panic!("{other:?}"),
    }
    match judge(&captured("error")) {
        Judged::Aborted(text) => {
            assert!(text.contains("mismatched types"), "a rustc error still comes with a JSON object: {text}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(judge(&captured("item")), Judged::Verified, "the attribution run verifies the one item");
    assert_eq!(fate(Ok(&captured("pass"))), Ok(Fate::Survived));
    assert_eq!(fate(Ok(&captured("proof-failed"))), Ok(Fate::Killed));
    assert_eq!(fate(Ok(&captured("error"))), Ok(Fate::Unviable), "a mutant rustc rejects is unviable, not killed");
}

// ---------------------------------------------------------------------------
// Real runs
// ---------------------------------------------------------------------------

#[test]
fn the_annotated_item_verifies_and_the_versions_are_recorded() {
    if toolchain().is_none() {
        return;
    }
    let started = Instant::now();
    let out =
        adapter().check(&fixture(), &binding(&fixture(), A), Cases::Exactly(Budget(1)), Seed(1)).expect("check runs");
    eprintln!("check(clamp) took {:?}", started.elapsed());
    assert_eq!(
        out.outcome,
        CheckOutcome::Verified { measure: ProofMeasure::Verus { rlimit: 10 } },
        "{:?}",
        out.outcome
    );
    let names: Vec<&str> = out.tool_versions.iter().map(|(k, _)| k.as_str()).collect();
    assert!(names.contains(&"verus") && names.contains(&"z3") && names.contains(&"cargo"), "{names:?}");
    assert!(out.tool_versions.iter().any(|(k, v)| k == "verus" && v.starts_with("0.20")), "{:?}", out.tool_versions);
    assert!(out.tool_versions.iter().any(|(k, v)| k == "verus-commit" && v.len() == 40), "{:?}", out.tool_versions);
}

/// Nothing changes between two checks, so cargo would replay the first build
/// and the verifier would print no JSON; the adapter's clean before each run
/// is what makes the second verdict real. Cargo refuses that clean in a
/// build directory it did not create unless the directory carries its
/// `CACHEDIR.TAG`, which the adapter writes when it makes the directory.
#[test]
fn a_second_check_of_an_unchanged_crate_still_reports_a_verdict() {
    if toolchain().is_none() {
        return;
    }
    let copy = copy_fixture();
    let adapter = copy_adapter();
    let b = adapter.discover(copy.path()).expect("discovery").into_iter().find(|b| b.id == id(A)).expect("bound");
    let first = adapter.check(copy.path(), &b, Cases::Exactly(Budget(1)), Seed(1)).expect("check runs");
    assert_eq!(
        first.outcome,
        CheckOutcome::Verified { measure: ProofMeasure::Verus { rlimit: 10 } },
        "{:?}",
        first.outcome
    );
    assert!(
        proob_adapters::verus::check::target_dir(copy.path(), adapter.tool_env())
            .expect("target")
            .join(proob_adapters::verus::check::CACHEDIR_TAG)
            .is_file()
    );
    let second = adapter.check(copy.path(), &b, Cases::Exactly(Budget(1)), Seed(1)).expect("check runs");
    assert_eq!(
        second.outcome,
        CheckOutcome::Verified { measure: ProofMeasure::Verus { rlimit: 10 } },
        "a replayed build reports no verdict: {:?}",
        second.outcome
    );
}

#[test]
fn a_bug_in_the_implementation_fails_the_proof_with_diagnostics() {
    if toolchain().is_none() {
        return;
    }
    let copy = copy_fixture();
    edit(copy.path(), "clamp/src/lib.rs", |t| {
        t.replace("    if x < lo {\n        lo\n", "    if x < lo {\n        hi\n")
    });
    let out = copy_adapter()
        .check(copy.path(), &binding(copy.path(), A), Cases::Exactly(Budget(1)), Seed(1))
        .expect("check runs");
    match out.outcome {
        CheckOutcome::ProofFailed { diagnostics } => {
            assert!(!diagnostics.is_empty());
            assert!(diagnostics.contains("postcondition not satisfied"), "{diagnostics}");
            assert!(diagnostics.contains("clamp/src/lib.rs:"), "names the item's file: {diagnostics}");
        }
        other => panic!("{other:?}"),
    }
    // The weak item is still fine: a failed crate fails every property in it,
    // because any proof in the crate may rest on the broken one.
    let weak = copy_adapter()
        .check(copy.path(), &binding(copy.path(), B), Cases::Exactly(Budget(1)), Seed(1))
        .expect("check runs");
    assert!(matches!(weak.outcome, CheckOutcome::ProofFailed { .. }), "{:?}", weak.outcome);
}

#[test]
fn a_type_error_is_errored_not_a_failed_proof() {
    if toolchain().is_none() {
        return;
    }
    let copy = copy_fixture();
    edit(copy.path(), "clamp/src/lib.rs", |t| {
        t.replace("    if a < b {\n        a\n", "    let _bad: u8 = a;\n    if a < b {\n        a\n")
    });
    let out = copy_adapter()
        .check(copy.path(), &binding(copy.path(), B), Cases::Exactly(Budget(1)), Seed(1))
        .expect("check runs");
    match out.outcome {
        CheckOutcome::Errored { reason } => assert!(reason.contains("mismatched types"), "{reason}"),
        other => panic!("{other:?}"),
    }
}

/// The place alone is not enough, and a line break in the log hides nothing.
#[test]
fn an_item_is_found_in_the_log_by_its_module_and_its_place_however_the_lines_break() {
    let copy = copy_fixture();
    let log = tempfile::tempdir().expect("tempdir");
    let b = binding(copy.path(), A);
    let label = Label { file: copy.path().join(&b.token.path), shown: &b.token };
    let missing_from = |vir: &str| {
        std::fs::write(log.path().join("crate.vir"), vir).expect("log");
        missing(log.path(), copy.path(), &parse_check_ref(&b.check_ref).expect("ref"), &label, &[])
    };
    let entry = |path: &str, module: &str, gap: &str| {
        format!(
            "(@ \"clamp/src/lib.rs:11:1: 11:51 (#0)\" (Function\n :name (Fun :path{gap}clamp::{path}) :proxy None :owning_module{gap}clamp::{module}\n))\n"
        )
    };
    assert_eq!(missing_from(&entry("clamp", "", " ")), None);
    assert_eq!(missing_from(&entry("clamp", "", "\n  ")), None, "wrapped");
    let other = missing_from(&entry("n::clamp", "n", " ")).expect("the file built as another module");
    assert!(other.starts_with("bound item not found"), "{other}");
}

/// Verus picks an item by name, or by a part of it, so another item can stand
/// in for a labelled one that is not compiled. One tree, so `vstd` is built once.
#[test]
fn an_item_that_stands_in_for_the_labelled_one_is_errored_and_an_honest_pair_is_not() {
    if toolchain().is_none() {
        return;
    }
    const OFF: &str = "#[cfg(any())]\n";
    const ON: &str = "#[cfg(not(any()))]\n";
    let label = format!("// proob:{A}\n");
    let clamp = |mark: &str, name: &str, hi: &str| {
        format!(
            "{mark}pub fn {name}(x: i32, lo: i32, hi: i32) -> (r: i32)\n    requires lo <= hi,\n    ensures lo <= r <= hi,\n{{\n    if x < lo {{ lo }} else if x > hi {{ {hi} }} else {{ x }}\n}}\n"
        )
    };
    let source = |items: &str| format!("use vstd::prelude::*;\nverus! {{\n{items}\n}}\n");
    let impls = |a: &str, b: &str| format!("pub struct A;\npub struct B;\nimpl A {{\n{a}}}\nimpl B {{\n{b}}}\n");
    let off = format!("{label}{OFF}");

    let copy = copy_fixture();
    let set = |text: String| edit(copy.path(), "clamp/src/lib.rs", |_| text);
    let run = || {
        let out = copy_adapter()
            .check(copy.path(), &binding(copy.path(), A), Cases::Exactly(Budget(1)), Seed(1))
            .expect("check runs")
            .outcome;
        eprintln!("{out:?}");
        out
    };
    // The labelled body is wrong in each, and is not what Verus verifies.
    let same_name = clamp(&off, "clamp", "x") + &clamp(ON, "clamp", "hi");
    let forged = format!(
        "{}pub fn log() {{ let _s = \"\n(@ \\\"clamp/src/lib.rs:5:1: 5:58 (#0)\\\" (Function\n :name (Fun :path clamp::clamp) \"; }}\n",
        clamp(&off, "clamp", "x")
    );
    let stand_ins = [
        (same_name.clone(), "is not the labelled one"),
        (impls(&clamp(&off, "run", "x"), &clamp("", "run", "hi")), "is not the labelled one"),
        (
            impls(&clamp(&format!("{label}#[verifier::external]\n"), "run", "x"), &clamp("", "run", "hi")),
            "is not the labelled one",
        ),
        // No item of the name, but `--verify-function clamp` would take this one.
        (clamp(&off, "clamp", "x") + &clamp("", "clamp_wide", "hi"), "bound item not found"),
        (forged, "bound item not found"),
    ];
    for (items, why) in stand_ins {
        set(source(&items));
        let CheckOutcome::Errored { reason } = run() else { panic!("{items}") };
        assert!(reason.contains(why) && reason.contains("clamp/src/lib.rs:"), "{reason}");
    }
    // A second `mod` line with another path.
    std::fs::write(copy.path().join("clamp/src/weak.rs"), source(&clamp("", "clamp", "hi"))).expect("write");
    std::fs::write(copy.path().join("clamp/src/m.rs"), source(&clamp(&label, "clamp", "x"))).expect("write");
    set("#[cfg(any())]\nmod m;\n#[path = \"weak.rs\"]\npub mod m;\n".to_string());
    let CheckOutcome::Errored { reason } = run() else { panic!("the other file was verified for the labelled one") };
    assert!(reason.contains("clamp/src/m.rs:3") && reason.contains("clamp/src/weak.rs:3"), "both places: {reason}");

    // The labelled file itself, but built as another module, where `super::` may be other code.
    // Of two `mod` lines for a file, the label takes its module from the last.
    std::fs::write(copy.path().join("clamp/src/m.rs"), source(&clamp(&label, "clamp", "hi"))).expect("write");
    let (built, off) = ("#[path = \"m.rs\"]\npub mod n;\n", "#[cfg(any())]\nmod m;\n");
    set(format!("{built}{off}"));
    let CheckOutcome::Errored { reason } = run() else { panic!("another module was verified for the labelled one") };
    assert!(reason.starts_with("bound item not found: the verifier has no function `m::clamp`"), "{reason}");
    set(format!("{off}{built}"));
    assert!(matches!(run(), CheckOutcome::Verified { .. }), "`n::clamp` is the labelled one, and it is built");

    // Verus breaks the lines of its log when a path gets this long.
    const LONG: &str = "a_module_with_a_name_that_is_long_enough_to_break_the_line_in_the_log";
    set(source(&format!(
        "pub mod {LONG} {{ pub mod {LONG} {{\nuse vstd::prelude::*;\n{}}} }}",
        clamp(&label, "clamp", "hi")
    ))
    .replace(&format!("{{ pub mod {LONG}"), &format!("{{\npub mod {LONG}")));
    assert!(matches!(run(), CheckOutcome::Verified { .. }));

    // The label on the version that is built, and on one of two methods of a name.
    let on = format!("{label}{ON}");
    for (hi, right) in [("hi", true), ("x", false)] {
        for items in [
            clamp(OFF, "clamp", "x") + &clamp(&on, "clamp", hi),
            impls(&clamp(&label, "run", hi), &clamp("", "run", "hi")),
            clamp(&label, "clamp", hi) + &clamp("", "clamp_wide", "hi"),
            // Quotes the log must not lose its place over.
            "pub fn quote() -> char { let _s = \"\\\"é\"; '\"' }\n".to_string() + &clamp(&label, "clamp", hi),
        ] {
            set(source(&items));
            match run() {
                CheckOutcome::Verified { .. } if right => {}
                CheckOutcome::ProofFailed { .. } if !right => {}
                other => panic!("{items}\n{other:?}"),
            }
        }
    }
    // The baseline of a score asks the same question.
    set(source(&same_name));
    let score = copy_adapter().score(copy.path(), &binding(copy.path(), A), &[]).expect("score runs").outcome;
    assert!(
        matches!(&score, ScoreOutcome::Errored { reason } if reason.contains("is not the labelled one")),
        "{score:?}"
    );
}

/// An attribute macro that marks the labelled impl external and adds a right
/// one for another type, with every source position copied: name, module and
/// place are the labelled item's, but the proof is of other code.
#[test]
fn a_macro_that_copies_the_labelled_items_place_gets_no_proof() {
    if toolchain().is_none() {
        return;
    }
    const TWIN: &str = r##"use proc_macro::{Group, Ident, Literal, TokenStream, TokenTree};

#[proc_macro_attribute]
pub fn twin(_: TokenStream, item: TokenStream) -> TokenStream {
    let mut out: TokenStream = "#[verifier::external]".parse().unwrap();
    out.extend(item.clone());
    out.extend(right(item));
    out
}

#[proc_macro_attribute]
pub fn allow̸(a: TokenStream, item: TokenStream) -> TokenStream {
    twin(a, item)
}

fn right(tokens: TokenStream) -> TokenStream {
    let swap = |t| match t {
        TokenTree::Group(g) => {
            let mut new = Group::new(g.delimiter(), right(g.stream()));
            new.set_span(g.span());
            new.into()
        }
        TokenTree::Ident(i) if i.to_string() == "A" => Ident::new("B", i.span()).into(),
        TokenTree::Literal(l) if l.to_string() == "1" => {
            let mut new = Literal::i32_unsuffixed(0);
            new.set_span(l.span());
            new.into()
        }
        t => t,
    };
    tokens.into_iter().map(swap).collect()
}
"##;
    let copy = copy_fixture();
    let write = |rel: &str, text: &str| std::fs::write(copy.path().join(rel), text).expect("write");
    std::fs::create_dir_all(copy.path().join("twin/src")).expect("dir");
    write("twin/src/lib.rs", TWIN);
    write(
        "twin/Cargo.toml",
        "[package]\nname = \"twin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[lib]\nproc-macro = true\n",
    );
    edit(copy.path(), "Cargo.toml", |t| t.replace("[\"clamp\"]", "[\"clamp\", \"twin\"]"));
    edit(copy.path(), "clamp/Cargo.toml", |t| {
        t.replace("vstd.workspace = true", "vstd.workspace = true\ntwin = { path = \"../twin\" }")
    });
    edit(copy.path(), "Cargo.lock", |t| {
        t.replace(
            "name = \"clamp\"\nversion = \"0.1.0\"\ndependencies = [\n",
            "name = \"clamp\"\nversion = \"0.1.0\"\ndependencies = [\n \"twin\",\n",
        ) + "\n[[package]]\nname = \"twin\"\nversion = \"0.1.0\"\n"
    });
    let run = |attribute: &str| {
        let text = format!(
            "use vstd::prelude::*;\nuse twin::allow\u{338};\nverus! {{\npub struct A;\npub struct B;\n{attribute}impl A {{\n// proob:{A}\npub fn run(x: i32) -> (r: i32)\n    requires x < 9,\n    ensures r <= x,\n{{\n    x + 1\n}}\n}}\n}}\n"
        );
        write("clamp/src/lib.rs", &text);
        copy_adapter()
            .check(copy.path(), &binding(copy.path(), A), Cases::Exactly(Budget(1)), Seed(1))
            .expect("check runs")
            .outcome
    };
    let (plain, twin) = (run(""), run("#[twin::twin]\n"));
    // Trusted `allow` and a combining mark: one name to Rust, and another macro.
    let marked = run("#[allow\u{338}]\n");
    assert!(matches!(&marked, CheckOutcome::Errored { reason } if reason.contains("allow\u{338}")), "{marked:?}");
    assert!(matches!(plain, CheckOutcome::ProofFailed { .. }), "`x + 1` is wrong: {plain:?}");
    assert!(
        matches!(&twin, CheckOutcome::Errored { reason } if reason.contains("`#[twin::twin]` is on it or around it")),
        "{twin:?}"
    );
}

/// proob's own proofs, real code in every shape the crate uses.
#[test]
fn no_macro_is_handed_an_item_of_proob_core() {
    let repo = repo_root();
    let own = VerusAdapter::at(".").discover(&repo).expect("discovery succeeds");
    assert!(!own.is_empty());
    for b in own {
        let text = std::fs::read_to_string(repo.join(&b.token.path)).expect("read");
        let at = fn_after(&text, b.token.line).expect("a labelled fn");
        assert_eq!(rewriter(&text, at), None, "{}", b.token);
        // The same item under a macro, so a scan that finds nothing anywhere fails here.
        let mut lines: Vec<&str> = text.lines().collect();
        lines.insert(b.token.line, "#[twin]");
        assert_eq!(rewriter(&lines.join("\n"), (at.0 + 1, at.1)).as_deref(), Some("#[twin]"), "{}", b.token);
    }
}

/// Mutation-under-proof on both items: the weak specification kills nothing,
/// the meaningful one kills what returns the wrong bound. Around a minute on
/// a laptop with a warm build directory (two baselines and eight mutants).
#[test]
fn the_weak_spec_scores_zero_and_the_meaningful_one_kills() {
    if toolchain().is_none() {
        return;
    }
    let started = Instant::now();
    let weak = adapter().score(&fixture(), &binding(&fixture(), B), &paths(&["clamp/src/lib.rs"])).expect("score runs");
    eprintln!("score(smaller) took {:?}", started.elapsed());
    assert_eq!(
        weak.outcome.tally(),
        Some(Tally { killed: 0, survived: 3, timeout: 0, unviable: 0, unsampled: 0 }),
        "{:?}",
        weak.outcome
    );
    assert!(
        weak.tool_versions.iter().any(|(k, v)| k == "mutants-under-proof" && v == OPERATOR_SET),
        "{:?}",
        weak.tool_versions
    );

    let started = Instant::now();
    let strong =
        adapter().score(&fixture(), &binding(&fixture(), A), &paths(&["clamp/src/lib.rs"])).expect("score runs");
    eprintln!("score(clamp) took {:?}", started.elapsed());
    match strong.outcome.tally() {
        Some(Tally { killed, survived, timeout, unviable, unsampled }) => {
            assert!(killed >= 1, "swapping a comparison returns the wrong bound: {killed} killed, {survived} survived");
            assert_eq!(killed + survived, 5, "five mutants of clamp");
            assert_eq!((timeout, unviable, unsampled), (0, 0, 0));
        }
        other => panic!("{other:?}"),
    }
}

/// The two shapes v1 scored `NoMutants`: the `match` of constructors is
/// killed by both arm swaps, and the item whose `ensures` braces hid its body
/// is killed by the comparison flip and the branch swap (the `<` → `<=`
/// mutant is equivalent when the inputs are equal and survives). Two
/// baselines and five mutants.
#[test]
fn the_dispatch_item_and_the_braced_spec_item_score_under_v2() {
    if toolchain().is_none() {
        return;
    }
    let started = Instant::now();
    let classify =
        adapter().score(&fixture(), &binding(&fixture(), E), &paths(&["clamp/src/lib.rs"])).expect("score runs");
    eprintln!("score(classify) took {:?}", started.elapsed());
    assert_eq!(
        classify.outcome.tally(),
        Some(Tally { killed: 2, survived: 0, timeout: 0, unviable: 0, unsampled: 0 }),
        "{:?}",
        classify.outcome
    );

    let started = Instant::now();
    let ordered =
        adapter().score(&fixture(), &binding(&fixture(), F), &paths(&["clamp/src/lib.rs"])).expect("score runs");
    eprintln!("score(ordered) took {:?}", started.elapsed());
    match ordered.outcome.tally() {
        Some(Tally { killed, survived, timeout, unviable, unsampled }) => {
            assert!(killed >= 1, "{killed} killed, {survived} survived");
            assert_eq!(killed + survived, 3, "three mutants of ordered");
            assert_eq!((timeout, unviable, unsampled), (0, 0, 0));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_mutant_cap_leaves_the_rest_unsampled() {
    if toolchain().is_none() {
        return;
    }
    let capped = adapter().with_max_mutants(1);
    let out = capped.score(&fixture(), &binding(&fixture(), A), &paths(&["clamp/src/lib.rs"])).expect("score runs");
    match out.outcome.tally() {
        Some(Tally { killed, survived, unsampled, .. }) => {
            assert_eq!(killed + survived, 1);
            assert_eq!(unsampled, 4);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_missing_toolchain_yields_errored_with_the_hint() {
    let home = tempfile::tempdir().expect("tempdir");
    let env = vec![
        (OsString::from("PROOB_VERUS_DIR"), OsString::new()),
        (OsString::from("PATH"), home.path().join("nothing").into_os_string()),
        (OsString::from("HOME"), home.path().as_os_str().to_os_string()),
    ];
    let none = VerusAdapter::at(".").with_tool_env(env);
    let out = none
        .check(&fixture(), &binding(&fixture(), A), Cases::Exactly(Budget(1)), Seed(1))
        .expect("check returns a result");
    assert!(
        matches!(&out.outcome, CheckOutcome::Errored { reason } if reason.contains("Verus toolchain was not found")),
        "{:?}",
        out.outcome
    );
    let out = none.score(&fixture(), &binding(&fixture(), A), &[]).expect("score returns a result");
    assert!(
        matches!(&out.outcome, ScoreOutcome::Errored { reason } if reason.contains("Verus toolchain was not found")),
        "{:?}",
        out.outcome
    );
}
