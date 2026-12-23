//! #405: the contract's config from the stored settings, and what a `PUT`
//! writes.

use super::*;

pub(crate) const TWO_OUTPUTS: &str = r#"[{"id":"out-2","name":"lv1","type":"vban","enabled":false,"rate":48000,"delay_ms":7,"gain_db":-20.5,"vban":{"host":"lv1.lan","port":6980,"stream_name":"sp-program","format":"int24"}},{"id":"out-4","name":"Dante","type":"dante","enabled":true,"rate":"network","delay_ms":0,"dante":{"device":"songplayer-snv","ip":"10.77.7.107"}}]"#;

pub(crate) fn stored(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn json(stored: &HashMap<String, String>) -> String {
    serde_json::to_string(&tree(stored).config()).unwrap()
}

#[test]
fn an_empty_store_shows_every_default() {
    assert_eq!(
        json(&stored(&[])),
        concat!(
            r#"{"audio_outputs":{},"program_ndi_gain_db":0,"presentation_gain_db":0,"#,
            r#""audio_fx_profile":"snv","program_transition":{"kind":"fade","ms":300},"#,
            r#""gpu_clocks_hold":false}"#
        )
    );
}

#[test]
fn the_config_shows_what_songplayer_plays() {
    let all = stored(&[
        ("audio_outputs_stamp", TWO_OUTPUTS),
        ("program_ndi_gain_db", "-6"),
        ("presentation_gain_db", "99"),
        ("audio_fx_profile", " PP "),
        ("program_transition", "cut"),
        ("program_transition_ms", "20000"),
        ("gpu_clocks_hold", "true"),
    ]);
    assert_eq!(
        json(&all),
        concat!(
            r#"{"audio_outputs":{"#,
            r#""out-2":{"name":"lv1","enabled":false,"gain_db":-20.5},"#,
            r#""out-4":{"name":"Dante","enabled":true,"gain_db":0}},"#,
            r#""program_ndi_gain_db":-6,"presentation_gain_db":12,"audio_fx_profile":"pp","#,
            r#""program_transition":{"kind":"cut","ms":10000},"gpu_clocks_hold":true}"#
        )
    );
}

/// An output's group is titled by its name: the form shows that, not the id.
#[test]
fn an_outputs_schema_is_titled_by_its_name() {
    let schema = tree(&stored(&[("audio_outputs_stamp", TWO_OUTPUTS)])).schema();
    let text = serde_json::to_string(&schema).unwrap();
    assert!(
        text.contains(r#""out-4":{"title":"Dante","type":"object""#),
        "{text}"
    );
}

/// Every number and word at the schema's edge is taken by the settings'
/// own checks too, and the ones just past it by neither.
#[tokio::test]
async fn the_schema_and_the_settings_checks_agree_at_every_edge() {
    let pool = crate::db::create_memory_pool().await.unwrap();
    crate::db::run_migrations(&pool).await.unwrap();
    let Node::Group { members, .. } = tree(&stored(&[])) else {
        panic!("the config is a group");
    };
    let mut seen = 0;
    for (key, node) in members {
        let Node::Field(f) = node else { continue };
        let Target::Setting(setting) = f.target else {
            panic!("{key} is a setting")
        };
        assert_eq!(setting, key);
        let taken = |value: String| {
            let map = stored(&[(setting, &value)]);
            let pool = pool.clone();
            async move { crate::api::settings::prepare(&pool, &map).await.is_ok() }
        };
        match f.kind {
            Kind::Number { min, max, .. } => {
                assert!(
                    taken(min.to_string()).await && taken(max.to_string()).await,
                    "{key}"
                );
                assert!(!taken((min - 0.1).to_string()).await, "{key}");
                assert!(!taken((max + 0.1).to_string()).await, "{key}");
                seen += 1;
            }
            Kind::Choice(words) => {
                for word in words {
                    assert!(taken(word.to_string()).await, "{key} {word}");
                }
                assert!(!taken("other".to_string()).await, "{key}");
                seen += 1;
            }
            _ => {}
        }
    }
    assert_eq!(seen, 3, "both gains and the profile");
}

fn changes(stored: &HashMap<String, String>, from: &str, to: &str) -> Vec<Change> {
    let body = json(stored);
    assert!(body.contains(from), "{body}");
    tree(stored)
        .read(body.replace(from, to).as_bytes())
        .unwrap()
}

#[test]
fn a_change_of_an_output_writes_the_whole_list_with_only_that_changed() {
    let all = stored(&[("audio_outputs_stamp", TWO_OUTPUTS)]);
    let on = changes(
        &all,
        r#""enabled":false,"gain_db":-20.5"#,
        r#""enabled":true,"gain_db":0"#,
    );
    let out = writes(&all, &on).unwrap();
    assert_eq!(out.len(), 1);
    let expected = TWO_OUTPUTS
        .replace(r#""enabled":false"#, r#""enabled":true"#)
        .replace(r#""gain_db":-20.5,"#, "");
    assert_eq!(out["audio_outputs_stamp"], expected);
}

#[test]
fn every_other_change_writes_its_own_setting_alone() {
    let all = stored(&[("audio_outputs_stamp", TWO_OUTPUTS)]);
    let of = |from: &str, to: &str| writes(&all, &changes(&all, from, to)).unwrap();
    for (from, to, key, value) in [
        (
            r#""program_ndi_gain_db":0"#,
            r#""program_ndi_gain_db":-4.5"#,
            "program_ndi_gain_db",
            "-4.5",
        ),
        (
            r#""presentation_gain_db":0"#,
            r#""presentation_gain_db":3"#,
            "presentation_gain_db",
            "3",
        ),
        ("snv", "pp", "audio_fx_profile", "pp"),
        ("fade", "cut", "program_transition", "cut"),
        ("300", "500", "program_transition_ms", "500"),
        (
            r#""gpu_clocks_hold":false"#,
            r#""gpu_clocks_hold":true"#,
            "gpu_clocks_hold",
            "true",
        ),
    ] {
        assert_eq!(of(from, to), stored(&[(key, value)]), "{key}");
    }
}

/// A write replaces the whole list: an entry this version cannot read would
/// be lost with it.
#[test]
fn an_unreadable_stored_output_blocks_a_change_of_the_outputs_only() {
    let list = TWO_OUTPUTS.replace("]", r#",{"id":"out-9","type":"new"}]"#);
    let all = stored(&[("audio_outputs_stamp", &list)]);
    let why = writes(&all, &changes(&all, "-20.5", "1")).unwrap_err();
    assert!(
        why.starts_with(
            "audio_outputs cannot be changed here while a stored output is unreadable: entry 3"
        ),
        "{why}"
    );
    assert!(writes(&all, &changes(&all, "fade", "cut")).is_ok());
}

/// A list stored before the rule (two senders of one stream) is refused as
/// the settings PATCH refuses it, named by the output's id.
#[test]
fn a_list_the_settings_would_refuse_is_refused_with_its_field() {
    let vban = r#""type":"vban","vban":{"host":"h","port":6980}"#;
    let list =
        format!(r#"[{{"id":"out-1","name":"a",{vban}}},{{"id":"out-2","name":"b",{vban}}}]"#);
    let all = stored(&[("audio_outputs_stamp", &list)]);
    let asked = changes(
        &all,
        r#""name":"a","enabled":true"#,
        r#""name":"a","enabled":false"#,
    );
    assert_eq!(
        writes(&all, &asked).unwrap_err(),
        "audio_outputs.out-2.vban is already used by an earlier VBAN entry (the same host, port and stream name)"
    );
}

#[test]
fn the_etag_follows_the_config_and_a_match_must_name_it() {
    let one = etag("{}");
    assert_eq!(one, etag("{}"));
    assert_ne!(one, etag("{ }"));
    assert_eq!(one.len(), 34, "{one}");
    assert!(one.starts_with('"') && one.ends_with('"'));
    assert!(matches(Some(&one), &one));
    assert!(matches(Some(&format!("\"a\", {one}")), &one));
    for no in [None, Some(""), Some("*"), Some("\"a\"")] {
        assert!(!matches(no, &one), "{no:?}");
    }
    assert!(!matches(Some(&format!("W/{one}")), &one));
}

#[test]
fn no_secret_is_ever_read() {
    for key in KEYS {
        assert!(!sp_core::config::is_secret_setting(key), "{key}");
    }
}
