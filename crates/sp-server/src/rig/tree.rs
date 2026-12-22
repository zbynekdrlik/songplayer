//! #405: the contract's config as ONE tree of fields. The config
//! ([`Node::config`]), its JSON Schema ([`Node::schema`]) and the reading of
//! a `PUT` ([`Node::read`]) all walk this tree, so what the schema says is
//! what the service takes. Pure.
//!
//! Untrusted JSON is read through `Box<RawValue>` members into typed values,
//! never into `serde_json::Value` (`rust-workspace.md`). An error names the
//! field (`audio_outputs.out-1.gain_db must be …`), never the value sent.

use std::fmt;

use serde::de::{MapAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;

/// JSON whose objects keep their order (the order dcontroller's form shows).
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Bool(bool),
    /// A whole number is written as one (`-6`, not `-6.0`).
    Number(f64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn text(s: &str) -> Self {
        Self::Text(s.to_string())
    }
}

/// The whole numbers an `f64` holds exactly.
const WHOLE_LIMIT: f64 = 9.0e15;

impl Serialize for Json {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Bool(b) => s.serialize_bool(*b),
            Self::Number(n) if n.fract() == 0.0 && n.abs() < WHOLE_LIMIT => {
                s.serialize_i64(*n as i64)
            }
            Self::Number(n) => s.serialize_f64(*n),
            Self::Text(t) => s.serialize_str(t),
            Self::List(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Self::Object(members) => {
                let mut map = s.serialize_map(Some(members.len()))?;
                for (key, value) in members {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

/// A field's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Number(f64),
    Text(String),
}

impl Value {
    fn json(&self) -> Json {
        match self {
            Self::Bool(b) => Json::Bool(*b),
            Self::Number(n) => Json::Number(*n),
            Self::Text(t) => Json::text(t),
        }
    }

    /// As the settings table and the log line write it.
    pub fn stored(&self) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Number(n) => n.to_string(),
            Self::Text(t) => t.clone(),
        }
    }
}

/// What a field takes.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Bool,
    Number {
        min: f64,
        max: f64,
        whole: bool,
        unit: &'static str,
    },
    /// One of these words.
    Choice(Vec<&'static str>),
    /// The service's own text: a `PUT` sends it back as it was read.
    ReadOnly,
}

/// Where a field is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A setting of its own.
    Setting(&'static str),
    /// An audio output's switch / gain, by the output's id.
    OutputEnabled(String),
    OutputGain(String),
    /// Nowhere: the field is read only.
    Nowhere,
}

/// One value the config carries.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub title: String,
    pub hint: &'static str,
    pub kind: Kind,
    pub value: Value,
    pub target: Target,
}

/// The config, or a part of it.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Group {
        title: String,
        hint: &'static str,
        members: Vec<(String, Node)>,
    },
    Field(Field),
}

/// A field a `PUT` changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// `audio_outputs.out-1.gain_db`.
    pub path: String,
    pub target: Target,
    pub before: Value,
    pub after: Value,
}

impl Node {
    /// The config's JSON.
    pub fn config(&self) -> Json {
        match self {
            Self::Field(f) => f.value.json(),
            Self::Group { members, .. } => Json::Object(
                members
                    .iter()
                    .map(|(key, node)| (key.clone(), node.config()))
                    .collect(),
            ),
        }
    }

    /// Its JSON Schema. A group with no member (no audio output) is
    /// `readOnly`: dcontroller would offer it as a field of raw JSON.
    pub fn schema(&self) -> Json {
        let mut out: Vec<(String, Json)> = Vec::new();
        let mut put = |key: &str, value: Json| out.push((key.to_string(), value));
        match self {
            Self::Group {
                title,
                hint,
                members,
            } => {
                put("title", Json::text(title));
                if !hint.is_empty() {
                    put("description", Json::text(hint));
                }
                put("type", Json::text("object"));
                if members.is_empty() {
                    put("readOnly", Json::Bool(true));
                }
                put(
                    "properties",
                    Json::Object(
                        members
                            .iter()
                            .map(|(key, node)| (key.clone(), node.schema()))
                            .collect(),
                    ),
                );
                put(
                    "required",
                    Json::List(members.iter().map(|(key, _)| Json::text(key)).collect()),
                );
                put("additionalProperties", Json::Bool(false));
            }
            Self::Field(f) => {
                put("title", Json::text(&f.title));
                if !f.hint.is_empty() {
                    put("description", Json::text(f.hint));
                }
                match &f.kind {
                    Kind::Bool => put("type", Json::text("boolean")),
                    Kind::Number {
                        min,
                        max,
                        whole,
                        unit,
                    } => {
                        let word = if *whole { "integer" } else { "number" };
                        put("type", Json::text(word));
                        put("minimum", Json::Number(*min));
                        put("maximum", Json::Number(*max));
                        put("unit", Json::text(unit));
                    }
                    Kind::Choice(words) => {
                        put("type", Json::text("string"));
                        let words = words.iter().map(|w| Json::text(w)).collect();
                        put("enum", Json::List(words));
                    }
                    Kind::ReadOnly => {
                        put("type", Json::text("string"));
                        put("readOnly", Json::Bool(true));
                    }
                }
            }
        }
        Json::Object(out)
    }

    /// A `PUT`'s whole config read against this one: every field it
    /// changes, in the config's order, or the first refusal. Every key must
    /// be there and no other.
    pub fn read(&self, body: &[u8]) -> Result<Vec<Change>, String> {
        let raw: Box<RawValue> =
            serde_json::from_slice(body).map_err(|_| "config is not JSON".to_string())?;
        let mut changes = Vec::new();
        self.walk(&raw, "", &mut changes)?;
        Ok(changes)
    }

    fn walk(&self, raw: &RawValue, path: &str, out: &mut Vec<Change>) -> Result<(), String> {
        let members = match self {
            Self::Field(f) => {
                let after = f.read(raw, path)?;
                if after != f.value {
                    out.push(Change {
                        path: path.to_string(),
                        target: f.target.clone(),
                        before: f.value.clone(),
                        after,
                    });
                }
                return Ok(());
            }
            Self::Group { members, .. } => members,
        };
        let Members(sent) = serde_json::from_str(raw.get()).map_err(|_| {
            let at = if path.is_empty() { "config" } else { path };
            format!("{at} must be a JSON object")
        })?;
        if let Some((key, _)) = sent
            .iter()
            .find(|(key, _)| !members.iter().any(|(known, _)| known == key))
        {
            return Err(format!(
                "{} is no field of this config",
                joined(path, &shown_key(key))
            ));
        }
        for (key, node) in members {
            let at = joined(path, key);
            let mut values = sent.iter().filter(|(k, _)| k == key).map(|(_, v)| v);
            let value = values.next().ok_or_else(|| format!("{at} is missing"))?;
            if values.next().is_some() {
                return Err(format!("{at} is given twice"));
            }
            node.walk(value, &at, out)?;
        }
        Ok(())
    }
}

impl Field {
    fn read(&self, raw: &RawValue, path: &str) -> Result<Value, String> {
        match &self.kind {
            Kind::Bool => serde_json::from_str(raw.get())
                .map(Value::Bool)
                .map_err(|_| format!("{path} must be true or false")),
            Kind::Number {
                min,
                max,
                whole,
                unit,
                // Rust's own parse: serde_json's is off by a last digit on a long
                // number, and an untouched field would read as a change.
            } => raw
                .get()
                .parse::<f64>()
                .ok()
                .filter(|n| (*min..=*max).contains(n) && !(*whole && n.fract() != 0.0))
                // `-0` is 0.
                .map(|n| Value::Number(n + 0.0))
                .ok_or_else(|| {
                    let word = if *whole { "a whole number" } else { "a number" };
                    format!("{path} must be {word} from {min} to {max} {unit}")
                }),
            Kind::Choice(words) => serde_json::from_str::<String>(raw.get())
                .ok()
                .filter(|text| words.contains(&text.as_str()))
                .map(Value::Text)
                .ok_or_else(|| format!("{path} must be one of {}", words.join(", "))),
            Kind::ReadOnly => serde_json::from_str::<String>(raw.get())
                .ok()
                .map(Value::Text)
                .filter(|text| *text == self.value)
                .ok_or_else(|| {
                    format!("{path} is read only: it is changed in MediaPlayer's Nastavenia")
                }),
        }
    }
}

/// A JSON object's members as sent, a repeated key included (a map would
/// keep the last one without a word).
struct Members(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Members {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Members;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = map.next_entry()? {
                    members.push(member);
                }
                Ok(Members(members))
            }
        }
        d.deserialize_map(Object)
    }
}

fn joined(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

/// A sent key as an error shows it: at most 40 characters, each outside
/// `a-z A-Z 0-9 _ -` as `?`.
fn shown_key(key: &str) -> String {
    key.chars()
        .take(40)
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' => c,
            _ => '?',
        })
        .collect()
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
