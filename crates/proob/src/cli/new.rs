//! `proob new`: an empty rule file under a fresh id, for a person to fill in.
//!
//! The file holds every required key and no value but the id and a severity;
//! `proob validate` refuses it until the rest is filled in.
use crate::cli::error::CliError;
use crate::cli::workspace::Workspace;
use proob_facts::paths::PROPERTIES_DIR;
use proob_facts::ulid;
use serde::Serialize;
use std::hash::{BuildHasher, RandomState};
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Serialize)]
pub struct Outcome {
    pub id: String,
    pub path: String,
}

/// A ULID: the time in milliseconds (48 bits), then 80 random bits.
fn ulid_of(millis: u64, random: u128) -> String {
    ulid::encode((u128::from(millis) << 80) | (random & ((1 << 80) - 1)))
}

fn fresh_id() -> String {
    let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    // std's hasher is keyed by the system's randomness; an id must be unique, not secret.
    let bits = || u128::from(RandomState::new().hash_one(std::process::id()));
    ulid_of(millis, (bits() << 64) | bits())
}

fn template(id: &str) -> String {
    format!(
        "id = \"{id}\"\n\
         # A few words, as a reviewer would name it.\n\
         title = \"\"\n\
         # One sentence: what must always hold, or never happen.\n\
         statement = \"\"\n\
         # The files the rule is about, as globs from the repository root, such as \"src/orders/**\".\n\
         scope = []\n\
         # low, medium, high or critical\n\
         severity = \"medium\"\n\
         # Why it matters: what goes wrong when it is broken.\n\
         rationale = \"\"\n"
    )
}

pub fn run(ws: &Workspace) -> Result<Outcome, CliError> {
    ws.require_proob_dir()?;
    ws.property_paths()?; // refuses a symbolic link in place of the directory
    let id = fresh_id();
    let path = format!("{PROPERTIES_DIR}/{id}.toml");
    let failed = |e| CliError::failed(format!("cannot write {path}: {e}"));
    std::fs::create_dir_all(ws.root.join(PROPERTIES_DIR)).map_err(failed)?;
    let mut file = std::fs::File::create_new(ws.root.join(&path)).map_err(failed)?;
    file.write_all(template(&id).as_bytes()).map_err(failed)?;
    Ok(Outcome { id, path })
}

pub fn text(o: &Outcome) -> String {
    let id = &o.id;
    format!(
        "written: {}\n\
         next: fill it in, then put its label on the line directly above the test that checks it:\n\
         \x20 // proob:{id}   (Rust, Go)\n\
         \x20 # proob:{id}    (Python)\n\
         then: proob validate, and proob run check {id}\n",
        o.path
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_carries_its_time_and_only_80_random_bits() {
        assert_eq!(ulid_of(1_469_918_176_385, 0), "01ARYZ6S410000000000000000");
        assert_eq!(ulid_of(0, u128::MAX), "0000000000ZZZZZZZZZZZZZZZZ");
        assert_ne!(fresh_id(), fresh_id());
    }
}
