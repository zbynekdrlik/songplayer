//! What a phone's SDP offers (RFC 8866), and whether SongPlayer takes it:
//! H.264 at 90 kHz (packetization mode 0 or 1), and Opus or no sound.

use sdp_types::{Media, Session};

/// One stream of the offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    /// Its `a=control`: the end of the address its SETUP names.
    pub control: String,
    pub payload_type: u8,
}

/// An offer SongPlayer takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub video: Track,
    pub audio: Option<Track>,
}

/// Why an offer is not taken; the phone shows the text (ASCII, English: it
/// stands on the answer's first line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Unreadable,
    NoPicture,
    PictureCodec,
    SoundCodec,
}

impl Refused {
    pub fn text(self) -> &'static str {
        match self {
            Refused::Unreadable => "The description cannot be read",
            Refused::NoPicture => "No picture is offered",
            Refused::PictureCodec => "Only H.264 pictures: choose H.264 in the app",
            Refused::SoundCodec => "Only Opus sound: choose Opus in the app",
        }
    }
}

/// `body` as an offer.
pub fn read(body: &[u8]) -> Result<Offer, Refused> {
    let sdp = Session::parse(body).map_err(|_| Refused::Unreadable)?;
    let of = |kind: &str| sdp.medias.iter().find(|m| m.media == kind);
    let video = of("video").ok_or(Refused::NoPicture)?;
    let audio = of("audio");
    Ok(Offer {
        video: track(video, "H264/90000")
            .filter(|_| !interleaved_mode(video))
            .ok_or(Refused::PictureCodec)?,
        audio: audio
            .map(|a| track(a, "OPUS/48000").ok_or(Refused::SoundCodec))
            .transpose()?,
    })
}

fn attributes<'a>(m: &'a Media, name: &'a str) -> impl Iterator<Item = &'a str> {
    m.attributes
        .iter()
        .filter(move |a| a.attribute.eq_ignore_ascii_case(name))
        .filter_map(|a| a.value.as_deref())
}

/// `m`'s first payload type, if its map says `codec` (`NAME/rate`).
fn track(m: &Media, codec: &str) -> Option<Track> {
    let payload_type: u8 = m.fmt.split_ascii_whitespace().next()?.parse().ok()?;
    let is_codec = |map: &str| {
        let (pt, name) = map.split_once(' ')?;
        // the sound's map goes on with its channels: `opus/48000/2`
        let name = name.trim().get(..codec.len())?;
        (pt.parse() == Ok(payload_type)).then(|| name.eq_ignore_ascii_case(codec))
    };
    attributes(m, "rtpmap")
        .find_map(is_codec)
        .filter(|same| *same)?;
    Some(Track {
        control: attributes(m, "control").next()?.trim().to_string(),
        payload_type,
    })
}

/// Packetization mode 2 (RFC 6184 §5.4) sends units out of order in packets
/// the depacketizer does not take.
fn interleaved_mode(m: &Media) -> bool {
    attributes(m, "fmtp").any(|f| {
        f.split([';', ' '])
            .any(|p| p.trim().eq_ignore_ascii_case("packetization-mode=2"))
    })
}

#[cfg(test)]
#[path = "offer_tests.rs"]
pub(crate) mod tests;
