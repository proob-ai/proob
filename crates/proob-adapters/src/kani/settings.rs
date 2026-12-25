//! What `cargo kani` reads from the manifest. Before it parses its arguments
//! it runs `cargo locate-project` and turns three tables of that one manifest,
//! the one at the adapter root, into arguments of its own (`kani-driver`,
//! `args_toml.rs`, Kani 0.68.0). A setting there can switch off a check the
//! verdict rests on, and no argument of proob's takes it back: a `-Z` feature
//! and `cbmc-args` only add up, and `no-unwinding-checks` has no opposite.
//!
//! So a run is refused unless every key is one listed here as harmless. The
//! list is short on purpose: a key it does not know, such as one a later Kani
//! adds, is refused.
use crate::AdapterError;
use crate::rust::manifest::read_manifest;
use std::path::Path;
use toml::{Table, Value};

/// The tables Kani reads, as `args_toml.rs` names them.
const TABLES: [&[&str]; 3] = [&["workspace", "metadata", "kani"], &["package", "metadata", "kani"], &["kani"]];

/// Solvers Kani knows by name. `bin=<program>` runs any program, so it is not here.
const SOLVERS: [&str; 6] = ["bitwuzla", "cadical", "cvc5", "kissat", "minisat", "z3"];

/// Features that add checks (`uninit-checks`, `valid-value-checks`), make a
/// library a harness calls available, or only let another key be used. Not
/// here: `stubbing` and `function-contracts` prove a replacement of the code,
/// `loop-contracts` trusts invariants Kani does not fully check, `c-ffi` and
/// `restrict-vtable` change what a call reaches, `lean` does not run CBMC.
const FEATURES: [&str; 9] = [
    "async-lib",
    "concrete-playback",
    "float-lib",
    "ghost-state",
    "mem-predicates",
    "quantifiers",
    "uninit-checks",
    "unstable-options",
    "valid-value-checks",
];

/// Why a run under the manifest of `root` could prove less than its harness
/// says, if it could.
pub fn refusal(root: &Path) -> Result<Option<String>, AdapterError> {
    let found = weakening(&read_manifest(&root.join("Cargo.toml"))?);
    Ok((!found.is_empty()).then(|| {
        format!(
            "the Cargo.toml at the kani adapter's root changes how Kani checks, so a pass could mean less than the harness says: {}. Remove what is named here (cargo features go in `features` on the kani adapter in proob/config.toml)",
            found.join(", ")
        )
    }))
}

/// Pure: each setting not known to be harmless, as `` `key` in [table] ``.
fn weakening(manifest: &Table) -> Vec<String> {
    TABLES
        .iter()
        .filter_map(|path| Some((path.join("."), path.iter().try_fold(manifest, |t, key| t.get(*key)?.as_table())?)))
        .flat_map(|(name, table)| table.iter().flat_map(move |(key, value)| in_kani_table(&name, key, value)))
        .collect()
}

fn in_kani_table(name: &str, key: &str, value: &Value) -> Vec<String> {
    let harmless: fn(&str, &Value) -> bool = match key {
        "flags" => harmless_flag,
        "unstable" => harmless_feature,
        _ => return vec![format!("`{key}` in [{name}]")],
    };
    match value.as_table() {
        Some(entries) => {
            entries.iter().filter(|(k, v)| !harmless(k, v)).map(|(k, _)| format!("`{k}` in [{name}.{key}]")).collect()
        }
        None => vec![format!("`{key}` in [{name}]")],
    }
}

/// The value counts too: Kani passes a string on as an argument of its own,
/// so `tests = "--no-unwinding-checks"` is two flags.
fn harmless_flag(key: &str, value: &Value) -> bool {
    match (key, value) {
        // More checks; one harness runs, so nothing is left out; proob passes `--tests` itself.
        ("extra-pointer-checks" | "fail-fast" | "tests", Value::Boolean(on)) => *on,
        // Too small a bound fails the unwinding check, and a timeout is errored.
        ("default-unwind" | "harness-timeout", Value::String(v)) => v.chars().all(|c| c.is_ascii_alphanumeric()),
        ("solver", Value::String(v)) => SOLVERS.contains(&v.as_str()),
        _ => false,
    }
}

/// Kani skips a feature set to `false`.
fn harmless_feature(key: &str, value: &Value) -> bool {
    value.as_bool() == Some(false) || FEATURES.contains(&key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(manifest: &str) -> Vec<String> {
        weakening(&manifest.parse().expect("TOML"))
    }

    #[test]
    fn a_setting_that_can_weaken_a_check_is_named_with_its_table() {
        let rows = [
            (
                "[package.metadata.kani.flags]\nno-unwinding-checks = true",
                "`no-unwinding-checks` in [package.metadata.kani.flags]",
            ),
            (
                "[workspace.metadata.kani]\nflags = { default-checks = false }",
                "`default-checks` in [workspace.metadata.kani.flags]",
            ),
            ("[kani.flags]\ncbmc-args = [\"--unwind\", \"1\"]", "`cbmc-args` in [kani.flags]"),
            ("[kani.unstable]\nstubbing = true", "`stubbing` in [kani.unstable]"),
            ("[kani.unstable]\nfunction-contracts = true", "`function-contracts` in [kani.unstable]"),
            ("[kani.flags]\na-later-flag = true", "`a-later-flag` in [kani.flags]"),
            ("[kani.later]\nx = 1", "`later` in [kani]"),
            ("[kani]\nflags = []", "`flags` in [kani]"),
            // A harmless key whose value smuggles in another flag or a program.
            ("[kani.flags]\ntests = \"--no-unwinding-checks\"", "`tests` in [kani.flags]"),
            ("[kani.flags]\nfail-fast = [\"--no-unwinding-checks\"]", "`fail-fast` in [kani.flags]"),
            ("[kani.flags]\ndefault-unwind = \"--no-unwinding-checks\"", "`default-unwind` in [kani.flags]"),
            ("[kani.flags]\nsolver = \"bin=true\"", "`solver` in [kani.flags]"),
        ];
        for (manifest, name) in rows {
            assert_eq!(found(manifest), [name], "{manifest}");
        }
        let two =
            "[package.metadata.kani.flags]\nno-default-checks = true\n[workspace.metadata.kani.unstable]\nc-ffi = true";
        assert_eq!(found(two).len(), 2, "every one is named");
    }

    #[test]
    fn harmless_settings_and_other_tables_are_let_through() {
        let manifest = "[package]\nname = \"p\"\n[package.metadata.docs]\nno-unwinding-checks = true\n[package.metadata.kani.flags]\ndefault-unwind = \"4\"\nsolver = \"kissat\"\nharness-timeout = \"5m\"\nextra-pointer-checks = true\n[package.metadata.kani.unstable]\nunstable-options = true\nstubbing = false\nvalid-value-checks = true\n";
        assert_eq!(found(manifest), Vec::<String>::new());
        assert_eq!(found("[workspace]\nmembers = []\n"), Vec::<String>::new());
    }
}
