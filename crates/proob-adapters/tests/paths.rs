//! One repository, every adapter: the names, the binding sets, and the hashes
//! discovery reports are the same bytes on every operating system and for
//! either line ending. They go into evidence, so a Windows machine and a Linux
//! gate must agree on them; the values below are therefore written out.
use proob_adapters::kani::KaniAdapter;
use proob_adapters::python::PythonAdapter;
use proob_adapters::rust::RustAdapter;
use proob_adapters::tla::TlaAdapter;
use proob_adapters::verus::VerusAdapter;
use proob_adapters::{Adapter, Binding};
use std::path::Path;

const FILES: [(&str, &str); 14] = [
    ("svc/pytest.ini", "[pytest]\n"),
    ("svc/tests/conftest.py", "import sys\n"),
    ("svc/tests/unit/test_x.py", "# proob:01K8V5NQ4A0F3R7Y2M9D6P1XPA\ndef test_x():\n    pass\n"),
    ("svc/Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
    ("svc/.config/nextest.toml", "[profile.default]\n"),
    ("svc/crates/a/Cargo.toml", "[package]\nname = \"a\"\n"),
    ("svc/crates/a/src/lib.rs", "#[cfg(kani)]\nmod proofs;\n"),
    ("svc/crates/a/src/proofs.rs", "// proob:01K8V5NQ4A0F3R7Y2M9D6P1XKA\n#[kani::proof]\nfn k() {}\n"),
    ("svc/crates/a/tests/props.rs", "// proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA\n#[test]\nfn t() {}\n"),
    ("svc/crates/v/Cargo.toml", "[package]\nname = \"v\"\n[package.metadata.verus]\nverify = true\n"),
    ("svc/crates/v/src/lib.rs", "mod m;\n"),
    ("svc/crates/v/src/m.rs", "verus! {\n// proob:01K8V5NQ4A0F3R7Y2M9D6P1XVA\nproof fn p() {}\n}\n"),
    ("svc/spec/M.tla", "---- MODULE M ----\n\\* proob:01K8V5NQ4A0F3R7Y2M9D6P1XTA\nInv == TRUE\n====\n"),
    ("svc/spec/M.cfg", "INVARIANT Inv\n"),
];

fn repo(line_ending: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    for (path, text) in FILES {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text.replace('\n', line_ending)).expect("write");
    }
    dir
}

/// Every text a record or a message takes from a binding.
fn text_of(b: &Binding) -> String {
    let files: Vec<_> = b.files.iter().map(|f| f.display().to_string()).collect();
    let hash: String = b.binding_hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("{} @ {} [{}] {hash}", b.check_ref, b.token, files.join(" "))
}

fn discovered(adapter: &dyn Adapter, repo: &Path) -> Vec<String> {
    adapter.discover(repo).expect("discovery succeeds").iter().map(text_of).collect()
}

fn same_everywhere(adapter: &dyn Adapter, expected: &str) {
    for line_ending in ["\n", "\r\n"] {
        assert_eq!(discovered(adapter, repo(line_ending).path()), [expected], "line ending {line_ending:?}");
    }
}

#[test]
fn python() {
    same_everywhere(
        &PythonAdapter::at("svc"),
        "tests/unit/test_x.py::test_x @ svc/tests/unit/test_x.py:1 [svc/pytest.ini svc/tests/conftest.py svc/tests/unit/test_x.py] \
         40973268c1c97d9aa6742e33a36ae4fd3325fc27953128e137db34408691f07b",
    );
}

#[test]
fn rust() {
    same_everywhere(
        &RustAdapter::at("svc"),
        "a::props t @ svc/crates/a/tests/props.rs:1 [svc/.config/nextest.toml svc/crates/a/tests/props.rs] \
         f87a881954523162c3881c4b25ec054100c37922773b5b4add61e3ee605e8174",
    );
}

#[test]
fn kani() {
    same_everywhere(
        &KaniAdapter::at("svc"),
        "a proofs::k @ svc/crates/a/src/proofs.rs:1 [svc/Cargo.toml svc/crates/a/Cargo.toml svc/crates/a/src/proofs.rs] \
         f1990711534c9e3fd1666a2ee8866cef5757af95c9d0176ff4eb637caff3b22c",
    );
}

#[test]
fn verus() {
    same_everywhere(
        &VerusAdapter::at("svc"),
        "v m::p @ svc/crates/v/src/m.rs:2 [svc/Cargo.toml svc/crates/v/Cargo.toml svc/crates/v/src/lib.rs svc/crates/v/src/m.rs] \
         0b9669bcdaca1a31501db83b61f115258557d1eadcd87a9fb1fde9b1cd6277be",
    );
}

#[test]
fn tla() {
    same_everywhere(
        &TlaAdapter::at("svc"),
        "spec/M.tla Inv @ svc/spec/M.tla:2 [svc/spec/M.cfg svc/spec/M.tla] \
         5aa272d778f8ea65e7f4235052d4f783e9597a7ba9fc1afae6f319263c57a091",
    );
}

/// Off Windows `\` is part of a file's name: another file, refused as an argument.
#[cfg(unix)]
#[test]
fn a_backslash_in_a_unix_file_name_is_kept() {
    let odd = Path::new("tests\\test_x.py");
    assert_eq!(proob_adapters::slashed(odd), odd);
    assert!(proob_adapters::argv::Checked::path(odd).is_err());
}
