//! Reads a cast's media source and sends it on.
//!
//! The picture stays as it came (H.264 access units), the sound (AAC, AC-3
//! or LPCM) becomes 16-bit PCM by Windows' own decoder. Both carry stamps of
//! the sender's one clock, which the share places them by.
//!
//! The source delivers only once it has a RUNNING presentation clock; without
//! one it reads nothing and says nothing. It does not hold samples back until
//! the clock reaches them.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::Duration;

use windows::Win32::Media::MediaFoundation::{
    IMFClockConsumer, IMFMediaType, IMFSample, IMFSourceReader, MF_LOW_LATENCY,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ANY_STREAM,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MFAudioFormat_PCM, MFCreateAttributes,
    MFCreateMediaType, MFCreatePresentationClock, MFCreateSourceReaderFromMediaSource,
    MFCreateSystemTimeSource, MFMediaType_Audio, MFMediaType_Video, MFVideoFormat_H264,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{Interface, Result as WinResult};

use crate::link::Link;
use crate::receiver::Source;
use crate::wire::{Cast, Out, Stream};

/// Messages waiting for the socket: about two seconds of a cast. More means
/// SongPlayer does not take it, and the cast ends.
const QUEUE: usize = 256;
/// How long the sending thread waits for the next message before it reads
/// the server's answers.
const TICK: Duration = Duration::from_millis(100);
/// Two channels of 16 bits.
const BITS: u32 = 16;

/// Send the cast to `server` until it ends; an error ends it from this side.
pub fn serve(source: Source, name: String, server: &str) -> Result<(), String> {
    let link = Link::open(server)?;
    let (tx, rx) = sync_channel(QUEUE);
    let sending = std::thread::spawn(move || forward(link, &rx));
    let read = read(source, name, &tx);
    drop(tx);
    let sent = sending
        .join()
        .unwrap_or_else(|_| Err("the sending thread failed".into()));
    // The socket's reason first: the reader then only saw its queue close.
    sent.and(read)
}

fn forward(mut link: Link, rx: &Receiver<Out>) -> Result<(), String> {
    loop {
        match rx.recv_timeout(TICK) {
            Ok(out) => link.send(out)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                link.close();
                return Ok(());
            }
        }
        link.poll()?;
    }
}

fn read(source: Source, name: String, tx: &SyncSender<Out>) -> Result<(), String> {
    let mf = |e: windows::core::Error| format!("reading the cast failed: {e}");
    let (reader, video, audio) = open(&source).map_err(mf)?;
    let mut cast = Cast::new(Stream {
        name,
        width: video.width,
        height: video.height,
        audio_rate: audio.map(|a| a.rate),
    });
    println!(
        "cast {}x{}, sound {:?}",
        video.width,
        video.height,
        audio.map(|a| a.rate)
    );
    loop {
        let (mut stream, mut flags, mut ts, mut sample) = (0, 0, 0, None);
        // SAFETY: the out parameters are locals that live over the call.
        unsafe {
            reader.ReadSample(
                MF_SOURCE_READER_ANY_STREAM.0 as u32,
                0,
                Some(&mut stream),
                Some(&mut flags),
                Some(&mut ts),
                Some(&mut sample),
            )
        }
        .map_err(mf)?;
        if let Some(bytes) = sample.map(|s| bytes_of(&s)).transpose().map_err(mf)? {
            let ts_us = ts / 10;
            let out = if stream == video.index {
                cast.video(ts_us, &bytes)
            } else if audio.is_some_and(|a| a.index == stream) {
                cast.audio(ts_us, &bytes).into_iter().collect()
            } else {
                Vec::new()
            };
            for message in out {
                match tx.try_send(message) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        return Err("SongPlayer does not take the cast fast enough".into());
                    }
                    Err(TrySendError::Disconnected(_)) => return Ok(()),
                }
            }
        }
        let flag = |f: i32| flags & f as u32 != 0;
        if flag(MF_SOURCE_READERF_ERROR.0) {
            return Err("the cast's stream broke off".into());
        }
        if flag(MF_SOURCE_READERF_ENDOFSTREAM.0) {
            return Ok(());
        }
    }
}

#[derive(Clone, Copy)]
struct Video {
    index: u32,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy)]
struct Audio {
    index: u32,
    rate: u32,
}

/// The reader over the source, its picture compressed, its sound PCM.
fn open(source: &Source) -> WinResult<(IMFSourceReader, Video, Option<Audio>)> {
    // SAFETY: plain COM calls on objects this function owns; this thread
    // joins the multithreaded apartment first.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(windows::core::Error::empty)?;
        attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;
        let reader = MFCreateSourceReaderFromMediaSource(&source.0, &attributes)?;
        let clock = MFCreatePresentationClock()?;
        clock.SetTimeSource(&MFCreateSystemTimeSource()?)?;
        source
            .0
            .cast::<IMFClockConsumer>()?
            .SetPresentationClock(&clock)?;
        clock.Start(0)?;
        let (mut video, mut audio) = (None, None);
        for index in 0.. {
            let Ok(native) = reader.GetNativeMediaType(index, 0) else {
                break;
            };
            let major = native.GetMajorType()?;
            if major == MFMediaType_Video && native.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_H264 {
                let size = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
                video = Some(Video {
                    index,
                    width: (size >> 32) as u32,
                    height: size as u32,
                });
            } else if major == MFMediaType_Audio {
                audio = sound(&reader, index);
                reader.SetStreamSelection(index, audio.is_some())?;
            } else {
                reader.SetStreamSelection(index, false)?;
            }
        }
        let video = video.ok_or_else(windows::core::Error::empty)?;
        Ok((reader, video, audio))
    }
}

/// Have a sound stream decoded to stereo 16-bit PCM; a stream that gives
/// something else is said and left out.
///
/// # Safety
/// The thread is in a COM apartment.
unsafe fn sound(reader: &IMFSourceReader, index: u32) -> Option<Audio> {
    let pcm = || -> WinResult<IMFMediaType> {
        // SAFETY: plain COM calls on objects this function owns.
        unsafe {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, BITS)?;
            reader.SetCurrentMediaType(index, None, &t)?;
            reader.GetCurrentMediaType(index)
        }
    };
    let read = || -> WinResult<(u32, u32, u32)> {
        let t = pcm()?;
        // SAFETY: as above.
        unsafe {
            Ok((
                t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?,
                t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?,
                t.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)?,
            ))
        }
    };
    match read() {
        Ok((rate, 2, BITS)) => Some(Audio { index, rate }),
        other => {
            eprintln!("sp-cast: the cast's sound is left out: {other:?}");
            None
        }
    }
}

fn bytes_of(sample: &IMFSample) -> WinResult<Vec<u8>> {
    // SAFETY: the buffer stays locked while its `len` bytes are copied.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut len))?;
        let bytes = std::slice::from_raw_parts(data, len as usize).to_vec();
        buffer.Unlock()?;
        Ok(bytes)
    }
}
