use super::*;

fn page(url: &str) -> WebPage {
    WebPage {
        url: url.to_string(),
        ..WebPage::default()
    }
}

#[test]
fn only_a_web_address_is_taken() {
    for ok in [
        "http://a.sk",
        "https://app.sli.do/event/x?y=1#z",
        "HTTPS://A.SK",
        "http://10.0.0.5:8080/",
    ] {
        assert_eq!(page(ok).checked(), Ok(page(ok)), "{ok}");
    }
    assert_eq!(
        page("  https://a.sk \n").checked(),
        Ok(page("https://a.sk"))
    );
    for (bad, why) in [
        ("", WebPageError::Scheme),
        ("a.sk", WebPageError::Scheme),
        ("file:///c:/x", WebPageError::Scheme),
        ("chrome://gpu", WebPageError::Scheme),
        ("javascript:alert(1)", WebPageError::Scheme),
        ("https://", WebPageError::Address),
        ("https:///x", WebPageError::Address),
        ("https://?x", WebPageError::Address),
        ("https://#x", WebPageError::Address),
        ("https://a.sk/a b", WebPageError::Address),
        ("https://a.sk/\u{7}", WebPageError::Address),
    ] {
        assert_eq!(page(bad).checked(), Err(why), "{bad:?}");
    }
    let long = |chars: usize| format!("https://{}", "a".repeat(chars - 8));
    assert!(page(&long(MAX_URL_CHARS)).checked().is_ok());
    assert_eq!(
        page(&long(MAX_URL_CHARS + 1)).checked(),
        Err(WebPageError::TooLong)
    );
}

#[test]
fn size_zoom_and_gain_have_limits() {
    let with = |change: &dyn Fn(&mut WebPage)| {
        let mut p = page("https://a.sk");
        change(&mut p);
        p.checked().map(|_| ())
    };
    for (w, h) in [(320, 180), (1920, 700), (1920, 1080), (2560, 1440)] {
        assert_eq!(with(&|p| (p.width, p.height) = (w, h)), Ok(()), "{w}x{h}");
    }
    for (w, h) in [
        (318, 180),
        (320, 178),
        (2562, 1440),
        (2560, 1442),
        (1919, 1080),
        (1920, 701),
    ] {
        let got = with(&|p| (p.width, p.height) = (w, h));
        assert_eq!(got, Err(WebPageError::Size), "{w}x{h}");
    }
    for zoom in [25, 500] {
        assert_eq!(with(&|p| p.zoom_percent = zoom), Ok(()));
    }
    for zoom in [24, 501] {
        assert_eq!(with(&|p| p.zoom_percent = zoom), Err(WebPageError::Zoom));
    }
    for gain in [-30.0, 12.0] {
        assert_eq!(with(&|p| p.gain_db = gain), Ok(()));
    }
    for gain in [-30.1, 12.1, f64::NAN, f64::INFINITY] {
        assert_eq!(with(&|p| p.gain_db = gain), Err(WebPageError::Gain));
    }
}

#[test]
fn a_body_with_only_the_address_gets_the_defaults() {
    let read: WebPage = serde_json::from_str(r#"{"url":"https://a.sk"}"#).unwrap();
    assert_eq!(read, page("https://a.sk"));
    assert_eq!((read.width, read.height), (1920, 1080));
    assert_eq!((read.zoom_percent, read.gain_db), (100, 0.0));
    assert!(!read.keep_loaded);
    assert_eq!(read.css, "");
    assert!(serde_json::from_str::<WebPage>(r#"{"url":"https://a.sk","x":1}"#).is_err());
    assert!(serde_json::from_str::<WebPage>(r#"{"width":1920}"#).is_err());
}

#[test]
fn the_typed_fields_make_the_page_or_say_why_not() {
    let saved = WebPage {
        url: "https://a.sk".to_string(),
        width: 1280,
        height: 720,
        zoom_percent: 150,
        gain_db: -4.5,
        keep_loaded: true,
        css: "body { zoom: 115%; }".to_string(),
    };
    let typed = Typed::from(&saved);
    assert_eq!(typed.page(), Ok(saved.clone()));
    for gain in ["-4,5", " −4.5 "] {
        let typed = Typed {
            gain: gain.to_string(),
            ..typed.clone()
        };
        assert_eq!(typed.page(), Ok(saved.clone()), "{gain}");
    }
    let refused = |change: &dyn Fn(&mut Typed)| {
        let mut t = typed.clone();
        change(&mut t);
        t.page().unwrap_err()
    };
    assert_eq!(
        refused(&|t| t.url = "a.sk".into()),
        WebPageError::Scheme.text()
    );
    assert_eq!(refused(&|t| t.width = "".into()), WebPageError::Size.text());
    assert_eq!(
        refused(&|t| t.height = "x".into()),
        WebPageError::Size.text()
    );
    assert_eq!(
        refused(&|t| t.zoom = "1,5".into()),
        WebPageError::Zoom.text()
    );
    assert_eq!(refused(&|t| t.gain = "".into()), WebPageError::Gain.text());
}

#[test]
fn the_css_is_trimmed_and_has_a_length() {
    let of = |css: &str| {
        let page = WebPage {
            css: css.to_string(),
            ..page("https://a.sk")
        };
        page.checked().map(|p| p.css)
    };
    assert_eq!(of(" a {\n\tb: c }\n"), Ok("a {\n\tb: c }".to_string()));
    let longest = "ľ".repeat(MAX_CSS_CHARS);
    assert_eq!(of(&longest), Ok(longest.clone()));
    assert_eq!(of(&format!("{longest}b")), Err(WebPageError::Css));
    assert_eq!(of("a\0b"), Err(WebPageError::Css));
    assert_eq!(of("@Import url(x);"), Err(WebPageError::Css));
}

#[test]
fn the_texts_name_the_limits() {
    let has = |e: WebPageError, n: &[String]| n.iter().all(|n| e.text().contains(n.as_str()));
    assert!(has(WebPageError::TooLong, &[MAX_URL_CHARS.to_string()]));
    assert!(has(WebPageError::Css, &[MAX_CSS_CHARS.to_string()]));
    assert!(has(
        WebPageError::Size,
        &[MIN_WIDTH, MAX_WIDTH, MIN_HEIGHT, MAX_HEIGHT].map(|n| n.to_string())
    ));
    assert!(has(
        WebPageError::Zoom,
        &[MIN_ZOOM_PERCENT, MAX_ZOOM_PERCENT].map(|n| n.to_string())
    ));
    assert!(has(
        WebPageError::Gain,
        &[-GAIN_MIN_DB, GAIN_MAX_DB].map(|n| n.to_string())
    ));
}

#[test]
fn a_page_that_is_not_there_says_why() {
    let note = |state, reason| page_note(state, reason);
    assert_eq!(note("ready", None), None);
    assert_eq!(note("loading", None).unwrap(), "Stránka sa načítava…");
    assert_eq!(note("loading", Some("Sťahuje sa.")).unwrap(), "Sťahuje sa.");
    let failed = note("failed", Some("Server neodpovedá.")).unwrap();
    assert_eq!(failed, "Server neodpovedá. Skúsi sa znova.");
    let unknown = note("failed", None).unwrap();
    assert_eq!(unknown, "Stránka sa nenačítala. Skúsi sa znova.");
    assert!(note("crashed", None).unwrap().contains("spadla"));
    let closed = note("closed", Some("Otvorená je iná stránka."));
    assert_eq!(closed.unwrap(), "Otvorená je iná stránka.");
    assert_eq!(note("waiting", Some("Iná.")).unwrap(), "Iná.");
    assert!(note("lost", None).unwrap().contains("prerušilo"));
}

/// #415 phase 4: the wall at SNV is 2580 points wide, a page may be nearly
/// that; a new one stays the size most pages are laid out for.
#[test]
fn a_new_page_is_1080p_whatever_the_largest_is() {
    let new = WebPage::default();
    assert_eq!((new.width, new.height), (1920, 1080));
    let read: WebPage = serde_json::from_str(r#"{"url":"https://a.sk"}"#).unwrap();
    assert_eq!((read.width, read.height), (1920, 1080));
    assert_eq!((MAX_WIDTH, MAX_HEIGHT), (2560, 1440));
}
