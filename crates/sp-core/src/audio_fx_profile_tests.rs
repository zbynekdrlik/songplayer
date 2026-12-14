//! #355: the profile setting, the playlist id, the matcher, the texts.

use super::{
    FxProfile, FxProfileStatus, LocalPlaylist, SETTING_AUDIO_FX_PROFILE, checked, match_playlist,
    missing_sk, profile, profile_to_send, received_sk, valid_playlist_id, youtube_playlist_id,
};

#[test]
fn the_profile_reads_snv_unless_it_says_pp() {
    assert_eq!(SETTING_AUDIO_FX_PROFILE, "audio_fx_profile");
    assert_eq!(profile(None), FxProfile::Snv);
    assert_eq!(profile(Some("")), FxProfile::Snv);
    assert_eq!(profile(Some("snv")), FxProfile::Snv);
    assert_eq!(profile(Some("pp")), FxProfile::Pp);
    assert_eq!(profile(Some(" PP ")), FxProfile::Pp);
    assert_eq!(profile(Some("ppx")), FxProfile::Snv);
    assert_eq!(profile(Some("joint")), FxProfile::Snv);
    assert_eq!(FxProfile::default(), FxProfile::Snv);
}

#[test]
fn the_patch_takes_only_snv_pp_or_blank() {
    assert_eq!(
        checked(SETTING_AUDIO_FX_PROFILE, " PP "),
        Ok("pp".to_string())
    );
    assert_eq!(
        checked(SETTING_AUDIO_FX_PROFILE, "Snv"),
        Ok("snv".to_string())
    );
    assert_eq!(checked(SETTING_AUDIO_FX_PROFILE, ""), Ok(String::new()));
    assert_eq!(
        checked(SETTING_AUDIO_FX_PROFILE, "joint"),
        Err("audio_fx_profile must be snv or pp".to_string())
    );
    assert_eq!(checked("other", " X "), Ok(" X ".to_string()));
}

#[test]
fn a_save_sends_the_profile_only_when_it_changed() {
    assert_eq!(profile_to_send(None, FxProfile::Snv), None);
    assert_eq!(profile_to_send(None, FxProfile::Pp), Some("pp".to_string()));
    assert_eq!(profile_to_send(Some("pp"), FxProfile::Pp), None);
    assert_eq!(
        profile_to_send(Some("pp"), FxProfile::Snv),
        Some("snv".to_string())
    );
}

#[test]
fn the_wire_names_and_labels() {
    assert_eq!(FxProfile::Snv.as_str(), "snv");
    assert_eq!(FxProfile::Pp.as_str(), "pp");
    assert_eq!(serde_json::to_string(&FxProfile::Pp).unwrap(), "\"pp\"");
    assert_eq!(
        serde_json::from_str::<FxProfile>("\"snv\"").unwrap(),
        FxProfile::Snv
    );
    assert_eq!(FxProfile::ALL, [FxProfile::Snv, FxProfile::Pp]);
    assert_eq!(FxProfile::Snv.label_sk(), "SNV (vlastné nastavenie)");
    assert_eq!(
        FxProfile::Pp.label_sk(),
        "Spoločná akcia s PP (nastavenie z PP)"
    );
}

#[test]
fn the_playlist_id_is_the_list_value_of_the_url() {
    let snv = "https://www.youtube.com/playlist?list=PLFdHTR758BvdEXF1tZ_3g8glRuev6EC6U";
    assert_eq!(
        youtube_playlist_id(snv).as_deref(),
        Some("PLFdHTR758BvdEXF1tZ_3g8glRuev6EC6U")
    );
    assert_eq!(
        youtube_playlist_id("https://youtube.com/watch?v=abc&list=PL-x_1&index=2").as_deref(),
        Some("PL-x_1")
    );
    assert_eq!(
        youtube_playlist_id("https://youtube.com/playlist?list=PLab#frag").as_deref(),
        Some("PLab")
    );
    assert_eq!(youtube_playlist_id("https://youtube.com/playlist"), None);
    assert_eq!(youtube_playlist_id("https://youtube.com/watch?v=abc"), None);
    assert_eq!(youtube_playlist_id("https://y/p?list=P"), None, "too short");
    assert_eq!(youtube_playlist_id("https://y/p?list=PL x"), None);
    assert_eq!(youtube_playlist_id("https://y/p?xlist=PLab"), None);
    assert_eq!(youtube_playlist_id(""), None);
    assert!(valid_playlist_id(&"a".repeat(64)));
    assert!(!valid_playlist_id(&"a".repeat(65)));
    assert!(valid_playlist_id("ab"));
    assert!(!valid_playlist_id("a"));
    assert!(!valid_playlist_id("PL.x"));
}

fn local(id: i64, yt: Option<&str>, name: &str) -> LocalPlaylist {
    LocalPlaylist {
        id,
        youtube_playlist_id: yt.map(str::to_string),
        name: name.to_string(),
    }
}

#[test]
fn a_pushed_playlist_matches_by_its_id_first_then_by_name() {
    let mine = [
        local(1, Some("PLfast"), "ytfast"),
        local(2, Some("PLslow"), "ytslow"),
        local(3, None, "ytlive"),
    ];
    // The id wins over a different name.
    assert_eq!(match_playlist(Some("PLslow"), "pp slow", &mine), Some(2));
    // No such id: the exact name.
    assert_eq!(match_playlist(Some("PLother"), "ytfast", &mine), Some(1));
    // No id pushed: the exact name.
    assert_eq!(match_playlist(None, "ytlive", &mine), Some(3));
    // A name only nearly the same matches nothing.
    assert_eq!(match_playlist(None, "YTLIVE", &mine), None);
    assert_eq!(match_playlist(Some("PLx"), "nothing", &mine), None);
}

#[test]
fn an_ambiguous_match_is_none_unless_the_name_decides() {
    let mine = [
        local(1, Some("PLsame"), "a"),
        local(2, Some("PLsame"), "b"),
        local(3, None, "dup"),
        local(4, None, "dup"),
    ];
    assert_eq!(match_playlist(Some("PLsame"), "b", &mine), Some(2));
    assert_eq!(match_playlist(Some("PLsame"), "c", &mine), None);
    // Two of the same id never fall through to a name elsewhere.
    let with_other = [
        local(1, Some("PLsame"), "a"),
        local(2, Some("PLsame"), "b"),
        local(5, None, "c"),
    ];
    assert_eq!(match_playlist(Some("PLsame"), "c", &with_other), None);
    assert_eq!(match_playlist(None, "dup", &mine), None);
}

#[test]
fn the_status_reads_in_slovak() {
    let never = FxProfileStatus::default();
    assert_eq!(received_sk(&never), "Nastavenie z PP ešte neprišlo.");
    assert_eq!(missing_sk(&never), "");
    let came = FxProfileStatus {
        active: FxProfile::Pp,
        pp_received_at_ms: Some(600_000),
        pp_from_node: Some("pp".to_string()),
        pp_presentation_gain_db: None,
        pp_copies: 5,
        pp_unmatched: vec!["yt90s".to_string(), "ytx".to_string()],
        without_pp_copy: vec!["ytlive".to_string()],
        // `-` and not `+`: a `+` would read 25 min.
        now_ms: 600_000 + 5 * 60_000,
        push: None,
    };
    assert_eq!(
        received_sk(&came),
        "Nastavenie z PP prišlo pred 5 min (uzol pp, playlistov: 5). Nespárované z PP: yt90s, ytx."
    );
    assert_eq!(
        missing_sk(&came),
        "Bez nastavenia z PP (hrajú nastavenie SNV): ytlive."
    );
    // A clock behind the stamp never reads negative.
    let ahead = FxProfileStatus {
        now_ms: 0,
        pp_unmatched: vec![],
        ..came
    };
    assert_eq!(
        received_sk(&ahead),
        "Nastavenie z PP prišlo pred menej ako minútu (uzol pp, playlistov: 5)."
    );
}

#[test]
fn the_status_wire_shape() {
    let status = FxProfileStatus {
        active: FxProfile::Pp,
        ..Default::default()
    };
    let v = serde_json::to_value(&status).unwrap();
    assert_eq!(v["active"], "pp");
    assert!(v["pp_received_at_ms"].is_null());
    assert_eq!(v["pp_copies"], 0);
    assert!(v["push"].is_null());
    // An older server's answer (no block fields) reads the default.
    let old: FxProfileStatus = serde_json::from_str("{}").unwrap();
    assert_eq!(old, FxProfileStatus::default());
}

#[test]
fn the_push_line_says_what_was_sent() {
    use super::{FxPushStatus, push_sk};
    let none = FxProfileStatus::default();
    assert_eq!(push_sk(&none), "");
    let ok = FxPushStatus {
        peer: "snv".to_string(),
        at_ms: 600_000,
        ok: true,
        sent: 6,
        matched: 5,
        unmatched: vec!["ytx".to_string()],
        error: None,
        paused: false,
    };
    let status = FxProfileStatus {
        now_ms: 600_000 + 2 * 60_000,
        push: Some(ok.clone()),
        ..Default::default()
    };
    assert_eq!(
        push_sk(&status),
        "Odoslané do snv pred 2 min: spárovaných 5 z 6. Nespárované: ytx."
    );
    let clean = FxProfileStatus {
        push: Some(FxPushStatus {
            unmatched: vec![],
            ..ok.clone()
        }),
        ..status.clone()
    };
    assert_eq!(
        push_sk(&clean),
        "Odoslané do snv pred 2 min: spárovaných 5 z 6."
    );
    let failed = FxProfileStatus {
        now_ms: -5,
        push: Some(FxPushStatus {
            ok: false,
            error: Some("paused there (HTTP 503)".to_string()),
            ..ok.clone()
        }),
        ..Default::default()
    };
    assert_eq!(
        push_sk(&failed),
        "Odoslanie do snv zlyhalo pred menej ako minútu: paused there (HTTP 503)."
    );
    let unknown = FxProfileStatus {
        push: Some(FxPushStatus {
            ok: false,
            error: None,
            ..ok
        }),
        ..Default::default()
    };
    assert_eq!(
        push_sk(&unknown),
        "Odoslanie do snv zlyhalo pred menej ako minútu: neznáma chyba."
    );
}

/// #389 review: the PP line names PP's global presentation gain when its
/// push carried one (the presentations from PP's copy play with it).
#[test]
fn the_pp_line_names_pps_presentation_gain() {
    let came = FxProfileStatus {
        pp_received_at_ms: Some(0),
        pp_from_node: Some("pp".to_string()),
        pp_copies: 2,
        pp_presentation_gain_db: Some(-6.5),
        pp_unmatched: vec!["ytx".to_string()],
        ..Default::default()
    };
    assert_eq!(
        received_sk(&came),
        "Nastavenie z PP prišlo pred menej ako minútu (uzol pp, playlistov: 2). \
         Hlasitosť prezentácií z PP: −6,5 dB (platí pri nastavení z PP). Nespárované z PP: ytx."
    );
    for none in [Some(0.0), None] {
        let plain = FxProfileStatus {
            pp_presentation_gain_db: none,
            pp_unmatched: vec![],
            ..came.clone()
        };
        assert_eq!(
            received_sk(&plain),
            "Nastavenie z PP prišlo pred menej ako minútu (uzol pp, playlistov: 2).",
            "{none:?}"
        );
    }
}
