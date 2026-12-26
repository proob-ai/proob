//! A trace check's file, `<name>.trace.toml`: which spec, which mapping module,
//! which journals, and which event kind means which operator. The slice that
//! exists reads JSON lines only, so a key for anything else (`hidden`,
//! `final`, `instance`, `query`) is an unknown field, refused by name.
use crate::error::ParseError;
use serde::Deserialize;
use std::collections::BTreeMap;

pub const SUFFIX: &str = ".trace.toml";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceFile {
    /// The spec module, relative to the adapter root, as `cfg` and `mapping` are.
    pub spec: String,
    /// The constants of the trace run.
    pub cfg: String,
    /// The module, beside the spec, that holds the operators `events` names.
    pub mapping: String,
    /// Globs relative to the journal directory.
    pub journals: Vec<String>,
    /// The journal the check must reject, relative to this file.
    pub known_bad: String,
    pub source: Source,
    pub events: Events,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub format: Format,
    /// The field whose integer strictly increases from event to event.
    pub order: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Jsonl,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Events {
    /// Kinds consumed with every spec variable unchanged.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// Every other key: event kind to mapping operator.
    #[serde(flatten)]
    pub mapped: BTreeMap<String, String>,
}

pub fn parse_trace(text: &str) -> Result<TraceFile, ParseError> {
    let file: TraceFile = toml::from_str(text).map_err(|e| ParseError::Schema(e.to_string()))?;
    let invalid = |field, message| Err(ParseError::Invalid { field, message });
    if file.journals.is_empty() {
        return invalid("journals", "is empty: name at least one glob, or no recording is checked");
    }
    if file.events.mapped.is_empty() {
        return invalid("events", "maps no event kind to an operator, so nothing would be checked");
    }
    match file.events.ignore.iter().find(|k| file.events.mapped.contains_key(*k)) {
        Some(kind) => Err(ParseError::Schema(format!("`events`: {kind:?} is both mapped and in `ignore`"))),
        None => Ok(file),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "spec = \"Q.tla\"\ncfg = \"Q.cfg\"\nmapping = \"M.tla\"\njournals = [\"*.jsonl\"]\nknown_bad = \"bad.jsonl\"\n[source]\nformat = \"jsonl\"\norder = \"seq\"\n[events]\nclaim = \"ClaimEv\"\nignore = [\"ping\"]\n";

    fn refused(from: &str, to: &str) -> String {
        assert!(FILE.contains(from), "{from}");
        parse_trace(&FILE.replace(from, to)).expect_err("refused").to_string()
    }

    #[test]
    fn event_kinds_map_to_operators_beside_ignore() {
        let file = parse_trace(FILE).expect("parses");
        assert_eq!(file.events.ignore, ["ping"]);
        assert_eq!(file.events.mapped, BTreeMap::from([("claim".to_string(), "ClaimEv".to_string())]));
    }

    #[test]
    fn what_would_check_nothing_or_is_not_built_is_refused_by_name() {
        assert!(refused("known_bad = \"bad.jsonl\"\n", "").contains("missing field `known_bad`"));
        assert!(refused("[\"*.jsonl\"]", "[]").contains("`journals`: is empty"));
        assert!(refused("claim = \"ClaimEv\"\n", "").contains("maps no event kind to an operator"));
        assert!(refused("[\"ping\"]", "[\"claim\"]").contains("\"claim\" is both mapped and in `ignore`"));
        assert!(refused("\"jsonl\"\n", "\"sqlite\"\n").contains("unknown variant `sqlite`"));
        assert!(refused("[source]", "hidden = [\"Tick\"]\n[source]").contains("unknown field `hidden`"));
        assert!(refused("[events]", "instance = \"run\"\n[events]").contains("unknown field `instance`"));
    }
}
