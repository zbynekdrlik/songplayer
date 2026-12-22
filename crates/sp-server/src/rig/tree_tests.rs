//! #405: the field tree: its JSON, its schema, and the reading of a `PUT`.

use super::*;

fn field(kind: Kind, value: Value, key: &'static str) -> Node {
    Node::Field(Field {
        title: format!("t {key}"),
        hint: "",
        kind,
        value,
        target: Target::Setting(key),
    })
}

fn group(members: Vec<(&str, Node)>) -> Node {
    Node::Group {
        title: "g".to_string(),
        hint: "h",
        members: members
            .into_iter()
            .map(|(k, n)| (k.to_string(), n))
            .collect(),
    }
}

fn sample() -> Node {
    let number = |min, max, whole, unit| Kind::Number {
        min,
        max,
        whole,
        unit,
    };
    group(vec![
        ("z", field(Kind::Bool, Value::Bool(true), "z")),
        (
            "a",
            group(vec![
                (
                    "gain",
                    field(
                        number(-60.0, 12.0, false, "dB"),
                        Value::Number(-6.0),
                        "gain",
                    ),
                ),
                (
                    "ms",
                    field(number(1.0, 10.0, true, "ms"), Value::Number(3.0), "ms"),
                ),
                (
                    "word",
                    field(
                        Kind::Choice(vec!["fade", "cut"]),
                        Value::Text("cut".to_string()),
                        "word",
                    ),
                ),
                (
                    "name",
                    field(Kind::ReadOnly, Value::Text("x".to_string()), "name"),
                ),
            ]),
        ),
    ])
}

const SENT: &str = r#"{"z":true,"a":{"gain":-6,"ms":3,"word":"cut","name":"x"}}"#;

fn json(value: &Json) -> String {
    serde_json::to_string(value).unwrap()
}

/// `SENT` with one text replaced (it must be there).
fn sent(from: &str, to: &str) -> String {
    assert!(SENT.contains(from), "{from}");
    SENT.replace(from, to)
}

#[test]
fn the_config_keeps_its_order_and_writes_a_whole_number_as_one() {
    assert_eq!(json(&sample().config()), SENT);
    let half = field(Kind::Bool, Value::Number(-4.5), "x");
    assert_eq!(json(&half.config()), "-4.5");
    assert_eq!(json(&Json::Number(9.0e15)), "9000000000000000.0");
}

#[test]
fn the_schema_names_type_range_unit_and_words() {
    assert_eq!(
        json(&sample().schema()),
        concat!(
            r#"{"title":"g","description":"h","type":"object","properties":{"#,
            r#""z":{"title":"t z","type":"boolean"},"#,
            r#""a":{"title":"g","description":"h","type":"object","properties":{"#,
            r#""gain":{"title":"t gain","type":"number","minimum":-60,"maximum":12,"unit":"dB"},"#,
            r#""ms":{"title":"t ms","type":"integer","minimum":1,"maximum":10,"unit":"ms"},"#,
            r#""word":{"title":"t word","type":"string","enum":["fade","cut"]},"#,
            r#""name":{"title":"t name","type":"string","readOnly":true}"#,
            r#"},"required":["gain","ms","word","name"],"additionalProperties":false}"#,
            r#"},"required":["z","a"],"additionalProperties":false}"#,
        )
    );
}

/// dcontroller draws an object with no member as a field of raw JSON unless
/// the schema says it is read only.
#[test]
fn a_group_with_no_member_is_read_only() {
    let schema = json(&group(vec![]).schema());
    assert!(schema.contains(r#""readOnly":true"#), "{schema}");
}

#[test]
fn an_unchanged_config_changes_nothing_however_its_numbers_are_written() {
    let tree = sample();
    assert_eq!(tree.read(SENT.as_bytes()), Ok(vec![]));
    let other = sent("-6", "-6.0").replace(":3", ":3.0");
    assert_eq!(tree.read(other.as_bytes()), Ok(vec![]));
}

#[test]
fn every_change_is_named_with_before_and_after_in_the_configs_order() {
    let body = r#"{"a":{"name":"x","word":"fade","ms":10,"gain":-60},"z":false}"#;
    let changes = sample().read(body.as_bytes()).unwrap();
    let shown: Vec<(&str, String, String)> = changes
        .iter()
        .map(|c| (c.path.as_str(), c.before.stored(), c.after.stored()))
        .collect();
    let s = |t: &str| t.to_string();
    assert_eq!(
        shown,
        [
            ("z", s("true"), s("false")),
            ("a.gain", s("-6"), s("-60")),
            ("a.ms", s("3"), s("10")),
            ("a.word", s("cut"), s("fade")),
        ]
    );
    assert_eq!(changes[1].target, Target::Setting("gain"));
}

#[test]
fn every_refusal_starts_with_its_field_and_never_echoes_a_value() {
    let gain = "a.gain must be a number from -60 to 12 dB";
    let ms = "a.ms must be a whole number from 1 to 10 ms";
    let word = "a.word must be one of fade, cut";
    let name = "a.name is read only: it is changed in MediaPlayer's Nastavenia";
    let on = "z must be true or false";
    for (body, why) in [
        (sent("-6", "-60.1"), gain),
        (sent("-6", "12.1"), gain),
        (sent("-6", "\"-6\""), gain),
        (sent("-6", "null"), gain),
        (sent("-6", "1e999"), gain),
        (sent(":3", ":0"), ms),
        (sent(":3", ":11"), ms),
        (sent(":3", ":2.5"), ms),
        (sent("\"cut\"", "\"obs\""), word),
        (sent("\"cut\"", "\"\""), word),
        (sent("\"cut\"", "1"), word),
        (sent("\"x\"", "\"y\""), name),
        (sent("true", "\"true\""), on),
        (sent("true", "1"), on),
        (sent("\"z\":true,", ""), "z is missing"),
        (sent("\"ms\":3,", ""), "a.ms is missing"),
        (
            sent("\"ms\":3", "\"ms\":3,\"b c\":1"),
            "a.b?c is no field of this config",
        ),
        (
            sent("\"z\"", "\"api_key\":\"s\",\"z\""),
            "api_key is no field of this config",
        ),
        (
            "{\"z\":true,\"a\":[]}".to_string(),
            "a must be a JSON object",
        ),
        (sent(":3", ":3,\"ms\":3"), "a.ms is given twice"),
        (
            sent("\"z\":true", "\"z\":true,\"z\":false"),
            "z is given twice",
        ),
        ("[]".to_string(), "config must be a JSON object"),
        ("{".to_string(), "config is not JSON"),
        (String::new(), "config is not JSON"),
    ] {
        assert_eq!(
            sample().read(body.as_bytes()),
            Err(why.to_string()),
            "{body}"
        );
    }
}

/// serde_json's `raw_value` key makes `Value` parse a nested string anew
/// (`rust-workspace.md`): here it is refused, never parsed anew. An unknown
/// key is shown cut.
#[test]
fn the_raw_value_key_and_an_endless_key_are_refused() {
    let body = r#"{"$serde_json::private::RawValue":"{\"z\":true}"}"#;
    let why = sample().read(body.as_bytes()).unwrap_err();
    assert_eq!(why, "config is not JSON");
    let long = format!(r#"{{"{}":1}}"#, "k".repeat(500));
    let why = sample().read(long.as_bytes()).unwrap_err();
    assert_eq!(
        why,
        format!("{} is no field of this config", "k".repeat(40))
    );
}

#[test]
fn a_minus_zero_is_zero() {
    let zero = field(
        Kind::Number {
            min: -1.0,
            max: 1.0,
            whole: false,
            unit: "dB",
        },
        Value::Number(1.0),
        "x",
    );
    let changes = zero.read(b"-0.0").unwrap();
    assert_eq!(changes[0].after.stored(), "0");
}

/// A stored number sent back as it was read is no change, however long it
/// is (serde_json's own number parse is off by a last digit on some).
#[test]
fn a_long_number_sent_back_is_no_change() {
    let mut off = 0;
    for i in 1..2_000 {
        let x = -f64::from(i).sqrt();
        let node = field(
            Kind::Number {
                min: -60.0,
                max: 12.0,
                whole: false,
                unit: "dB",
            },
            Value::Number(x),
            "x",
        );
        let text = json(&node.config());
        assert_eq!(node.read(text.as_bytes()), Ok(vec![]), "{text}");
        off += u32::from(serde_json::from_str::<f64>(&text).unwrap() != x);
    }
    assert!(off > 0, "serde_json's parse would have failed this");
}

/// serde says what it wanted: the parser's own words, for whoever reads the
/// error while changing it.
#[test]
fn a_value_that_is_no_object_is_refused_as_one() {
    let error = serde_json::from_str::<Members>("7").err().unwrap();
    assert!(
        error.to_string().contains("expected a JSON object"),
        "{error}"
    );
}
