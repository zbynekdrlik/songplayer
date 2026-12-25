use super::*;

/// ScreenStream 4.5.5's own description (`SdpBuilder.kt`).
pub const SCREENSTREAM: &str = "v=0\r\n\
o=- 7 7 IN IP4 127.0.0.1\r\n\
s=ScreenStream\r\n\
i=ScreenStream\r\n\
c=IN IP4 0.0.0.0\r\n\
t=0 0\r\n\
a=type:broadcast\r\n\
a=control:*\r\n\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=fmtp:96 packetization-mode=1; level-asymmetry-allowed=1; profile-level-id=42E01F; sprop-parameter-sets=Z0LgHw==,aM4=\r\n\
a=control:trackID=0\r\n\
m=audio 0 RTP/AVP 97\r\n\
a=rtpmap:97 OPUS/48000/2\r\n\
a=fmtp:97 stereo=1; sprop-stereo=1; maxplaybackrate=48000; sprop-maxcapturerate=48000\r\n\
a=ptime:20\r\n\
a=control:trackID=1\r\n";

fn with(from: &str, to: &str) -> Result<Offer, Refused> {
    assert!(SCREENSTREAM.contains(from), "{from}");
    read(SCREENSTREAM.replace(from, to).as_bytes())
}

#[test]
fn the_apps_own_description_is_taken() {
    let offer = read(SCREENSTREAM.as_bytes()).unwrap();
    assert_eq!(offer.video.control, "trackID=0");
    assert_eq!(offer.video.payload_type, 96);
    let audio = offer.audio.unwrap();
    assert_eq!(
        (audio.control.as_str(), audio.payload_type),
        ("trackID=1", 97)
    );
}

#[test]
fn a_mono_sound_and_no_sound_are_taken() {
    assert!(
        with("OPUS/48000/2", "opus/48000/1")
            .unwrap()
            .audio
            .is_some()
    );
    let at = SCREENSTREAM.find("m=audio").unwrap();
    assert_eq!(read(&SCREENSTREAM.as_bytes()[..at]).unwrap().audio, None);
}

#[test]
fn what_cannot_be_played_is_refused_by_name() {
    assert_eq!(with("H264/90000", "H265/90000"), Err(Refused::PictureCodec));
    assert_eq!(with("H264/90000", "AV1/90000"), Err(Refused::PictureCodec));
    assert_eq!(with("rtpmap:96", "rtpmap:98"), Err(Refused::PictureCodec));
    assert_eq!(
        with("packetization-mode=1", "packetization-mode=2"),
        Err(Refused::PictureCodec)
    );
    assert_eq!(
        with("OPUS/48000/2", "mpeg4-generic/48000/2"),
        Err(Refused::SoundCodec)
    );
    assert_eq!(with("m=video", "m=text"), Err(Refused::NoPicture));
    assert_eq!(read(b"hello"), Err(Refused::Unreadable));
}

/// The texts stand on a status line: plain ASCII, one line.
#[test]
fn every_refusal_fits_a_status_line() {
    for r in [
        Refused::Unreadable,
        Refused::NoPicture,
        Refused::PictureCodec,
        Refused::SoundCodec,
    ] {
        assert!(!r.text().is_empty());
        assert!(r.text().bytes().all(|b| (0x20..0x7f).contains(&b)));
    }
    assert!(Refused::PictureCodec.text().contains("H.264"));
    assert!(Refused::SoundCodec.text().contains("Opus"));
}
