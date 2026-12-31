//! Combines the downloaded tracks into one MP4, without re-encoding them.

use std::io::Read;
use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;

use super::unsupported;
use crate::Error;

/// One continuous stretch of a track.
#[derive(Clone, Debug)]
pub struct Part {
    pub path: PathBuf,
    /// Where it starts in the finished video, in seconds.
    pub start: f64,
}

/// Returns the finished file, still inside `dir`, and the extension it should get.
pub fn combine(
    tracks: &[Vec<Part>],
    dir: &Path,
    cancel: &CancellationToken,
) -> Result<(PathBuf, &'static str), Error> {
    let mut typed = tracks.to_vec();
    let mut kind = "";
    for part in typed.iter_mut().flatten().rev() {
        (part.path, kind) = name_by_content(&part.path)?;
    }
    let out = dir.join("video.mp4");
    match remux(&typed, &out, cancel) {
        Ok(()) => Ok((out, "mp4")),
        Err(Error::Cancelled) => Err(Error::Cancelled),
        // Windows doesn't know every format. A video that came as one file plays as it is.
        Err(_) if typed.len() == 1 && typed[0].len() == 1 && matches!(kind, "ts" | "mp4") => {
            Ok((typed[0][0].path.clone(), kind))
        }
        Err(e) => Err(e),
    }
}

/// Windows picks its reader by the extension, which playlists often get wrong.
fn name_by_content(path: &Path) -> Result<(PathBuf, &'static str), Error> {
    for kind in ["ts", "mp4", "aac"] {
        // Named by an earlier attempt.
        let named = path.with_extension(kind);
        if named.exists() {
            return Ok((named, kind));
        }
    }
    let mut start = [0; 12];
    std::fs::File::open(path)?.read_exact(&mut start)?;
    let kind = match &start {
        [0x47, ..] => "ts",
        [_, _, _, _, b'f', b't', b'y', b'p', ..] | [_, _, _, _, b's', b't', b'y', b'p', ..] => {
            "mp4"
        }
        [b'I', b'D', b'3', ..] | [0xff, 0xf0..=0xff, ..] => "aac",
        _ => {
            return Err(unsupported(
                "This video is in a format Downriver doesn't know.",
            ));
        }
    };
    let named = path.with_extension(kind);
    std::fs::rename(path, &named)?;
    Ok((named, kind))
}

#[cfg(not(windows))]
fn remux(_: &[Vec<Part>], _: &Path, _: &CancellationToken) -> Result<(), Error> {
    Err(unsupported("Combining videos needs Windows."))
}

#[cfg(windows)]
use media_foundation::remux;

#[cfg(windows)]
mod media_foundation {
    use std::collections::VecDeque;
    use std::path::Path;

    use tokio_util::sync::CancellationToken;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows::core::{GUID, HSTRING, Result, w};

    use super::super::adts::Header;
    use super::super::ts::{self, Kind, Unit};
    use super::{Part, unsupported};
    use crate::Error;

    const ANY: u32 = MF_SOURCE_READER_ANY_STREAM.0 as u32;
    const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;

    pub fn remux(
        tracks: &[Vec<Part>],
        out: &Path,
        cancel: &CancellationToken,
    ) -> std::result::Result<(), Error> {
        // The N editions of Windows come without Media Foundation, and calling it would crash.
        // SAFETY: these are Windows' own libraries, loaded from its system folder.
        let missing = [w!("mfplat.dll"), w!("mfreadwrite.dll")]
            .into_iter()
            .any(|name| unsafe {
                LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32).is_err()
            });
        if missing {
            return Err(unsupported(
                "This edition of Windows can't combine videos. Add Microsoft's Media Feature Pack, then try again.",
            ));
        }
        // SAFETY: every object is created and released inside `write`, between starting and
        // stopping COM and Media Foundation on this thread.
        let result = unsafe {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let result = MFStartup(MF_VERSION, MFSTARTUP_LITE).and_then(|()| {
                let result = write(tracks, out, cancel);
                let _ = MFShutdown();
                result
            });
            if com {
                CoUninitialize();
            }
            result
        };
        match result {
            Ok(true) => Ok(()),
            Ok(false) => Err(Error::Cancelled),
            Err(e) if e.code().0 as u32 == 0x8007_0070 => {
                Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into())
            }
            Err(e) => {
                eprintln!("Combining failed: {e}");
                Err(unsupported(
                    "Windows couldn't combine this video's picture and sound.",
                ))
            }
        }
    }

    /// Returns false if it was cancelled.
    unsafe fn write(tracks: &[Vec<Part>], out: &Path, cancel: &CancellationToken) -> Result<bool> {
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes.expect("created above");
            // Otherwise the writer waits for one track while we are still reading the other.
            attributes.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(out), None, &attributes)?;

            // Pictures can be decoded before they are shown, and the writer silently drops any
            // whose decoding would start below zero. Delaying all tracks keeps them in step.
            let mut lead = 0;
            for part in tracks.iter().flatten() {
                lead = lead.max(picture_lead(&part.path)?);
            }

            let separate = tracks.len() > 1;
            let mut sources = Vec::new();
            for (i, parts) in tracks.iter().enumerate() {
                let wanted = match (separate, i) {
                    (false, _) => &[MFMediaType_Video, MFMediaType_Audio][..],
                    (true, 0) => &[MFMediaType_Video],
                    (true, _) => &[MFMediaType_Audio],
                };
                let mut source = Source {
                    parts: parts.iter().cloned().collect(),
                    wanted,
                    current: None,
                    outputs: Vec::new(),
                    lead,
                    reached: 0,
                };
                source.next_part(Some(&writer))?;
                sources.push(source);
            }
            writer.BeginWriting()?;
            // Keeps picture and sound close together in the file, so it plays smoothly.
            while let Some(source) = sources
                .iter_mut()
                .filter(|s| s.current.is_some())
                .min_by_key(|s| s.reached)
            {
                if cancel.is_cancelled() {
                    return Ok(false);
                }
                source.step(&writer)?;
            }
            writer.Finalize()?;
            Ok(true)
        }
    }

    struct Source<'a> {
        parts: VecDeque<Part>,
        wanted: &'a [GUID],
        current: Option<Open>,
        /// The writer's stream for each wanted kind this track has.
        outputs: Vec<(GUID, u32)>,
        lead: i64,
        /// Time of the last sample, in units of 100 ns.
        reached: i64,
    }

    struct Open {
        feed: Feed,
        /// The writer's streams this part goes to.
        streams: Vec<u32>,
        /// Read before every stream had shown where it starts.
        waiting: VecDeque<(u32, IMFSample)>,
        /// Added to each time, once known.
        shift: Option<i64>,
        start: i64,
    }

    /// Where samples come from.
    enum Feed {
        Windows {
            reader: IMFSourceReader,
            /// The reader's streams, and the writer's streams they go to.
            streams: Vec<(u32, u32)>,
            ended: usize,
        },
        Ours {
            units: Units,
            /// How long one frame of sound lasts.
            length: i64,
            /// The latest picture waits here until the next one tells how long it lasts.
            held: Option<(IMFSample, i64)>,
            picture: Option<u32>,
            sound: Option<u32>,
        },
    }

    enum Units {
        Broadcast(ts::Broadcast),
        Sound(ts::BareSound),
    }

    impl Units {
        /// Returns nothing for formats that Windows reads well.
        fn open(path: &Path) -> std::io::Result<Option<Self>> {
            Ok(match path.extension().and_then(|e| e.to_str()) {
                Some("ts") => Some(Self::Broadcast(ts::Broadcast::open(path)?)),
                Some("aac") => Some(Self::Sound(ts::BareSound::open(path)?)),
                _ => None,
            })
        }

        fn next(&mut self) -> std::io::Result<Option<Unit>> {
            match self {
                Self::Broadcast(b) => b.next(),
                Self::Sound(s) => s.next(),
            }
        }
    }

    impl Source<'_> {
        unsafe fn next_part(&mut self, new: Option<&IMFSinkWriter>) -> Result<()> {
            self.current = None;
            let Some(part) = self.parts.pop_front() else {
                return Ok(());
            };
            let path = part.path.as_path();
            unsafe {
                let (feed, streams) = match Units::open(path)? {
                    Some(units) => self.open_ours(path, units, new)?,
                    None => self.open_windows(path, new)?,
                };
                if streams.is_empty() {
                    return Err(MF_E_INVALIDMEDIATYPE.into());
                }
                self.current = Some(Open {
                    feed,
                    streams,
                    waiting: VecDeque::new(),
                    shift: None,
                    start: (part.start * 1e7) as i64 + self.lead,
                });
            }
            Ok(())
        }

        /// The writer's stream for this kind. The first part sets the streams up, and later
        /// parts must fit them.
        unsafe fn output(
            &mut self,
            new: Option<&IMFSinkWriter>,
            major: GUID,
            kind: &IMFMediaType,
        ) -> Result<Option<u32>> {
            let Some(writer) = new else {
                return Ok(self.outputs.iter().find(|o| o.0 == major).map(|o| o.1));
            };
            unsafe {
                let output = writer.AddStream(kind)?;
                writer.SetInputMediaType(output, kind, None)?;
                self.outputs.push((major, output));
                Ok(Some(output))
            }
        }

        unsafe fn open_windows(
            &mut self,
            path: &Path,
            new: Option<&IMFSinkWriter>,
        ) -> Result<(Feed, Vec<u32>)> {
            unsafe {
                let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
                reader.SetStreamSelection(ALL, false)?;
                let mut streams = Vec::new();
                let mut seen = Vec::new();
                for index in 0.. {
                    let Ok(kind) = reader.GetNativeMediaType(index, 0) else {
                        break;
                    };
                    let major = kind.GetMajorType()?;
                    if !self.wanted.contains(&major) || seen.contains(&major) {
                        continue;
                    }
                    let Some(output) = self.output(new, major, &kind)? else {
                        continue;
                    };
                    seen.push(major);
                    reader.SetStreamSelection(index, true)?;
                    reader.SetCurrentMediaType(index, None, &kind)?;
                    streams.push((index, output));
                }
                let outputs = streams.iter().map(|s| s.1).collect();
                let feed = Feed::Windows {
                    reader,
                    streams,
                    ended: 0,
                };
                Ok((feed, outputs))
            }
        }

        unsafe fn open_ours(
            &mut self,
            path: &Path,
            units: Units,
            new: Option<&IMFSinkWriter>,
        ) -> Result<(Feed, Vec<u32>)> {
            let (mut picture, mut sound, mut length) = (None, None, 0);
            unsafe {
                if self.wanted.contains(&MFMediaType_Video)
                    && let Some(setup) = first(path, Kind::Picture, ts::h264_setup)?
                {
                    let kind = picture_type(path, &setup)?;
                    picture = self.output(new, MFMediaType_Video, &kind)?;
                }
                if self.wanted.contains(&MFMediaType_Audio)
                    && let Some(header) = sound_header(path)?
                {
                    length = ts::length(&header);
                    sound = self.output(new, MFMediaType_Audio, &aac_type(&header)?)?;
                }
            }
            let feed = Feed::Ours {
                units,
                length,
                held: None,
                picture,
                sound,
            };
            Ok((feed, picture.into_iter().chain(sound).collect()))
        }

        /// Moves some samples from the feed to the writer.
        unsafe fn step(&mut self, writer: &IMFSinkWriter) -> Result<()> {
            let open = self.current.as_mut().expect("has a part");
            unsafe {
                let finished = open.feed.read(&mut open.waiting)?;
                if open.shift.is_none() {
                    // Broadcast formats start counting at an arbitrary time. Shifting all
                    // streams together keeps the sound in step.
                    let started = |s: &u32| open.waiting.iter().any(|w| w.0 == *s);
                    let many = open.waiting.len() > 500;
                    if !finished && !many && !open.streams.iter().all(started) {
                        return Ok(());
                    }
                    let mut first = i64::MAX;
                    for (_, sample) in &open.waiting {
                        first = first.min(sample.GetSampleTime()?);
                    }
                    open.shift = Some(open.start.saturating_sub(first));
                }
                let shift = open.shift.expect("set above");
                while let Some((output, sample)) = open.waiting.pop_front() {
                    let time = sample.GetSampleTime()?.saturating_add(shift);
                    sample.SetSampleTime(time)?;
                    if let Ok(decode) = sample.GetUINT64(&MFSampleExtension_DecodeTimestamp) {
                        let decode = (decode as i64).saturating_add(shift);
                        sample.SetUINT64(&MFSampleExtension_DecodeTimestamp, decode as u64)?;
                    }
                    writer.WriteSample(output, &sample)?;
                    self.reached = time;
                }
                if finished {
                    self.next_part(None)?;
                }
            }
            Ok(())
        }
    }

    impl Feed {
        /// Adds what comes next to `samples`. Returns true at the end.
        unsafe fn read(&mut self, samples: &mut VecDeque<(u32, IMFSample)>) -> Result<bool> {
            unsafe {
                match self {
                    Self::Windows {
                        reader,
                        streams,
                        ended,
                    } => {
                        let (mut index, mut flags, mut sample) = (0, 0, None);
                        reader.ReadSample(
                            ANY,
                            0,
                            Some(&mut index),
                            Some(&mut flags),
                            None,
                            Some(&mut sample),
                        )?;
                        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                            return Err(MF_E_INVALID_STREAM_DATA.into());
                        }
                        if let Some(sample) = sample
                            && let Some(&(_, output)) = streams.iter().find(|s| s.0 == index)
                        {
                            samples.push_back((output, sample));
                        }
                        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                            *ended += 1;
                        }
                        Ok(*ended >= streams.len())
                    }
                    Self::Ours {
                        units,
                        length,
                        held,
                        picture,
                        sound,
                    } => {
                        let Some(unit) = units.next()? else {
                            if let (Some((last, _)), Some(output)) = (held.take(), *picture) {
                                last.SetSampleDuration(400_000)?;
                                samples.push_back((output, last));
                            }
                            return Ok(true);
                        };
                        let sample = new_sample(&unit.data)?;
                        sample.SetSampleTime(unit.shown)?;
                        match (unit.kind, *picture, *sound) {
                            (Kind::Sound, _, Some(output)) => {
                                sample.SetSampleDuration(*length)?;
                                samples.push_back((output, sample));
                            }
                            (Kind::Picture, Some(output), _) => {
                                let time = unit.decoded as u64;
                                sample.SetUINT64(&MFSampleExtension_DecodeTimestamp, time)?;
                                if ts::is_key(&unit.data) {
                                    sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
                                }
                                if let Some((last, since)) = held.replace((sample, unit.decoded)) {
                                    last.SetSampleDuration((unit.decoded - since).max(1))?;
                                    samples.push_back((output, last));
                                }
                            }
                            _ => {}
                        }
                        Ok(false)
                    }
                }
            }
        }
    }

    /// Looks through the start of a file until `find` recognises something.
    fn first<T>(path: &Path, kind: Kind, find: impl Fn(&[u8]) -> Option<T>) -> Result<Option<T>> {
        let Some(mut units) = Units::open(path)? else {
            return Ok(None);
        };
        for _ in 0..2000 {
            match units.next()? {
                Some(unit) if unit.kind == kind => {
                    if let Some(found) = find(&unit.data) {
                        return Ok(Some(found));
                    }
                }
                Some(_) => {}
                None => break,
            }
        }
        Ok(None)
    }

    /// How long before being shown the first picture is decoded.
    fn picture_lead(path: &Path) -> Result<i64> {
        let Some(mut units) = Units::open(path)? else {
            return Ok(0);
        };
        for _ in 0..2000 {
            match units.next()? {
                Some(u) if u.kind == Kind::Picture => return Ok(u.shown - u.decoded),
                Some(_) => {}
                None => break,
            }
        }
        Ok(0)
    }

    fn sound_header(path: &Path) -> Result<Option<Header>> {
        Ok(match Units::open(path)? {
            Some(Units::Broadcast(mut b)) => b.sound_header()?,
            Some(Units::Sound(mut s)) => s.sound_header()?,
            None => None,
        })
    }

    /// Windows reads the picture's size and speed correctly, but labels it as raw H.264 and
    /// leaves out half of the setup data.
    unsafe fn picture_type(path: &Path, setup: &[u8]) -> Result<IMFMediaType> {
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
            for index in 0.. {
                let kind = reader.GetNativeMediaType(index, 0)?;
                if kind.GetMajorType()? == MFMediaType_Video {
                    let described = MFCreateMediaType()?;
                    kind.CopyAllItems(&described)?;
                    described.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
                    described.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, setup)?;
                    return Ok(described);
                }
            }
        }
        Err(MF_E_INVALIDMEDIATYPE.into())
    }

    unsafe fn aac_type(header: &Header) -> Result<IMFMediaType> {
        /// AAC profile, level 2.
        const PROFILE: u32 = 0x29;
        unsafe {
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            kind.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            kind.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, PROFILE)?;
            kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, header.rate)?;
            kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, header.channels)?;
            kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            kind.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1)?;
            kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16_000)?;
            // The end of a HEAACWAVEINFO structure, then the format as MP4 files store it.
            let mut data = [0; 14];
            data[2] = PROFILE as u8;
            data[12..].copy_from_slice(&header.config);
            kind.SetBlob(&MF_MT_USER_DATA, &data)?;
            Ok(kind)
        }
    }

    unsafe fn new_sample(bytes: &[u8]) -> Result<IMFSample> {
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            Ok(sample)
        }
    }
}
