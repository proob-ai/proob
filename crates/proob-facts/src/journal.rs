//! One recorded run: JSON lines, one event per line, in one strict order,
//! each event also written as the TLA+ record TLC compares it as. Nothing is
//! dropped or guessed: a line TLA+ cannot hold exactly is an error naming it.
use crate::trace::TraceFile;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;
use std::fmt;

/// The largest integer TLC holds; its negation is the smallest it can parse.
const MAX_INT: i64 = i32::MAX as i64;
/// JSON nested deeper than this is refused, before it exhausts the stack here or in TLC.
const MAX_DEPTH: usize = 64;
/// How a character TLC's parser cannot be trusted with starts in a converted string.
const ESCAPE: &str = "\\u{";
/// The words TLA+ reserves (Specifying Systems, section 15.1): none is an identifier.
const RESERVED: [&str; 38] = [
    "ASSUME",
    "ASSUMPTION",
    "AXIOM",
    "CASE",
    "CHOOSE",
    "CONSTANT",
    "CONSTANTS",
    "DOMAIN",
    "ELSE",
    "ENABLED",
    "EXCEPT",
    "EXTENDS",
    "IF",
    "IN",
    "INSTANCE",
    "LET",
    "LOCAL",
    "MODULE",
    "OTHER",
    "SF_",
    "SUBSET",
    "THEN",
    "THEOREM",
    "UNCHANGED",
    "UNION",
    "VARIABLE",
    "VARIABLES",
    "WF_",
    "WITH",
    "LAMBDA",
    "LEMMA",
    "PROOF",
    "PROVE",
    "QED",
    "RECURSIVE",
    "TRUE",
    "FALSE",
    "BOOLEAN",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// 1-based line of the file.
    pub line: usize,
    /// The value of the declared order field.
    pub order: i64,
    pub kind: String,
    /// The line as recorded.
    pub text: String,
    /// The event as a TLA+ record.
    pub tla: String,
}

/// The events of a journal, or the first line that cannot be used and why.
pub fn read(text: &str, trace: &TraceFile) -> Result<Vec<Event>, String> {
    let mut events: Vec<Event> = Vec::new();
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let at = |message: String| format!("line {}: {message}", n + 1);
        let event = event(line, n + 1, trace).map_err(at)?;
        if let Some(last) = events.last().filter(|last| last.order >= event.order) {
            return Err(at(format!(
                "`{}` is {}, not greater than the {} on line {}: the events of a recording must be in one strict order",
                trace.source.order, event.order, last.order, last.line
            )));
        }
        events.push(event);
    }
    match events.as_slice() {
        [] => Err("has no events, so there is nothing to check".to_string()),
        all if all.iter().all(|e| trace.events.ignore.contains(&e.kind)) => {
            Err("has only events of kinds in `ignore`, so nothing would be checked".to_string())
        }
        _ => Ok(events),
    }
}

fn event(line: &str, n: usize, trace: &TraceFile) -> Result<Event, String> {
    let fields: Fields<'_> = serde_json::from_str(line).map_err(|e| format!("not a JSON object: {e}"))?;
    let field = |name: &str| {
        let found = fields.0.iter().find(|(k, _)| k == name).map(|(_, v)| v.get());
        found.ok_or_else(|| format!("has no `{name}` field"))
    };
    let kind: String = serde_json::from_str(field("kind")?).map_err(|_| "`kind` is not a string".to_string())?;
    if !trace.events.mapped.contains_key(&kind) && !trace.events.ignore.contains(&kind) {
        return Err(format!(
            "event kind {kind:?} is not in `[events]`: map it to an operator, or list it in `ignore` if it changes nothing"
        ));
    }
    let order = &trace.source.order;
    let order = field(order)?.parse().map_err(|_| format!("`{order}` is not an integer"))?;
    Ok(Event { line: n, order, kind, text: line.trim().to_string(), tla: record(&fields, 0)? })
}

/// A JSON object's fields in order, each value as its source text; a repeated key is an error.
struct Fields<'a>(Vec<(String, &'a RawValue)>);

impl<'de: 'a, 'a> Deserialize<'de> for Fields<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Vec<(String, &'de RawValue)>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out: Self::Value = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, &'de RawValue>()? {
                    if out.iter().any(|(k, _)| *k == key) {
                        return Err(serde::de::Error::custom(format!("the key {key:?} is there twice")));
                    }
                    out.push((key, value));
                }
                Ok(out)
            }
        }
        d.deserialize_map(V).map(Fields)
    }
}

/// `[a |-> 1, b |-> "x"]`; a `null` leaves its field out, and TLC writes a record without fields `<<>>`.
fn record(fields: &Fields<'_>, depth: usize) -> Result<String, String> {
    if let Some((key, _)) = fields.0.iter().find(|(key, _)| !identifier(key)) {
        return Err(format!("the key {key:?} is not a TLA+ identifier, so no mapping could read it"));
    }
    let parts =
        fields.0.iter().filter(|(_, v)| v.get() != "null").map(|(key, v)| {
            Ok(format!("{key} |-> {}", value(v.get(), depth + 1).map_err(|e| format!("`{key}`: {e}"))?))
        });
    let parts = parts.collect::<Result<Vec<_>, String>>()?;
    Ok(if parts.is_empty() { "<<>>".to_string() } else { format!("[{}]", parts.join(", ")) })
}

/// The TLA+ value of one JSON value's source text.
fn value(source: &str, depth: usize) -> Result<String, String> {
    let json = |e: serde_json::Error| e.to_string();
    if depth > MAX_DEPTH {
        return Err(format!("nested deeper than {MAX_DEPTH} levels"));
    }
    match source.as_bytes().first() {
        Some(b'{') => record(&serde_json::from_str(source).map_err(json)?, depth),
        Some(b'[') => {
            let items: Vec<&RawValue> = serde_json::from_str(source).map_err(json)?;
            let items = items.iter().map(|v| match v.get() {
                "null" => {
                    Err("a `null` in an array has no TLA+ value, and leaving it out would move the rest".to_string())
                }
                v => value(v, depth + 1),
            });
            Ok(format!("<<{}>>", items.collect::<Result<Vec<_>, String>>()?.join(", ")))
        }
        Some(b'"') => string(&serde_json::from_str::<String>(source).map_err(json)?),
        Some(b't') => Ok("TRUE".to_string()),
        Some(b'f') => Ok("FALSE".to_string()),
        // TLC has no real numbers: a float is a string of its source text.
        _ if source.contains(['.', 'e', 'E']) => string(source),
        _ => match source.parse::<i64>() {
            Ok(n) if (-MAX_INT..=MAX_INT).contains(&n) => Ok(n.to_string()),
            _ => Err(format!("{source} is outside the integers TLC can hold (up to {MAX_INT})")),
        },
    }
}

/// A TLA+ string literal. TLC reads its modules in the machine's encoding, and in
/// some of them two different letters become the same one, so every character
/// outside printable ASCII is written as the text `\u{e9}`.
pub fn string(s: &str) -> Result<String, String> {
    if s.contains(ESCAPE) {
        return Err(format!("a string contains the text `{ESCAPE}`, which proob uses for characters outside ASCII"));
    }
    let escaped = s.chars().map(|c| match c {
        '"' => "\\\"".to_string(),
        '\\' => "\\\\".to_string(),
        ' '..='~' => c.to_string(),
        c => format!("\\{}", c.escape_unicode()),
    });
    Ok(format!("\"{}\"", escaped.collect::<String>()))
}

/// Letters, digits and `_`, with a letter, not starting with a digit, and not a reserved word.
pub fn identifier(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && s.bytes().any(|b| b.is_ascii_alphabetic())
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && !s.starts_with("WF_")
        && !s.starts_with("SF_")
        && !RESERVED.contains(&s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace::parse_trace;

    fn trace() -> TraceFile {
        parse_trace("spec = \"Q.tla\"\ncfg = \"Q.cfg\"\nmapping = \"M.tla\"\njournals = [\"*\"]\nknown_bad = \"b\"\n[source]\nformat = \"jsonl\"\norder = \"seq\"\n[events]\nclaim = \"ClaimEv\"\nignore = [\"ping\"]\n")
            .expect("parses")
    }

    fn tla(fields: &str) -> Result<String, String> {
        read(&format!("{{\"seq\":1,\"kind\":\"claim\",{fields}}}\n"), &trace()).map(|e| e[0].tla.clone())
    }

    #[test]
    fn values_become_tla_values_and_a_float_keeps_its_source_text() {
        let line = r#""i":-3,"f":0.750,"e":1E3,"b":true,"n":null,"o":{"x":[1,"a"],"y":{}},"s":"q\" \\ é\n""#;
        assert_eq!(
            tla(line).expect("reads"),
            r#"[seq |-> 1, kind |-> "claim", i |-> -3, f |-> "0.750", e |-> "1E3", b |-> TRUE, o |-> [x |-> <<1, "a">>, y |-> <<>>], s |-> "q\" \\ \\u{e9}\\u{a}"]"#
        );
    }

    #[test]
    fn what_tla_cannot_hold_is_refused_by_name() {
        let refused = |fields: &str| tla(fields).expect_err("refused");
        assert!(refused("\"a-b\":1").contains("line 1: the key \"a-b\" is not a TLA+ identifier"));
        assert!(refused("\"a-b\":null").contains("\"a-b\""));
        assert!(refused("\"IF\":1").contains("\"IF\""));
        assert!(refused("\"o\":{\"t\":2147483648}").contains("`o`: `t`: 2147483648 is outside"));
        assert!(refused("\"t\":-9223372036854775808").contains("outside"));
        assert!(refused("\"l\":[null]").contains("`null` in an array"));
        assert!(refused("\"x\":1,\"x\":2").contains("\"x\" is there twice"));
        assert!(refused(r#""s":"\\u{e9}""#).contains("proob uses for characters"));
        let deep = format!("\"d\":{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert!(refused(&deep).contains("nested deeper"));
    }

    #[test]
    fn a_journal_that_shows_nothing_or_has_no_strict_order_is_refused() {
        let refused = |text: &str| read(text, &trace()).expect_err("refused");
        assert!(refused("").contains("has no events"));
        assert!(refused("\n\n").contains("has no events"));
        assert!(refused("{\"seq\":1,\"kind\":\"ping\"}\n").contains("only events of kinds in `ignore`"));
        assert!(
            refused("{\"seq\":1,\"kind\":\"drop\"}\n").contains("line 1: event kind \"drop\" is not in `[events]`")
        );
        let twice = "{\"seq\":2,\"kind\":\"claim\"}\n\n{\"seq\":2,\"kind\":\"claim\"}\n";
        assert!(refused(twice).starts_with("line 3: `seq` is 2, not greater than the 2 on line 1"));
        assert!(refused("{\"kind\":\"claim\"}").contains("has no `seq` field"));
        assert!(refused("{\"seq\":1.5,\"kind\":\"claim\"}").contains("`seq` is not an integer"));
        assert!(refused("{\"seq\":1}").contains("has no `kind` field"));
        assert!(refused("[1]").contains("line 1: not a JSON object"));
        assert!(refused("{\"seq\":1,\"kind\":\"claim\"").contains("line 1: not a JSON object"));
    }
}
