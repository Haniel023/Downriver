//! Takes picture and sound out of the formats that Windows can't read reliably: broadcast
//! streams (MPEG-TS, .ts) and bare AAC sound.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use super::adts::{self, Header, Splitter};

const PACKET: usize = 188;
/// The times in a broadcast stream count 90,000 per second and start over after 33 bits.
const WRAP: i64 = 1 << 33;
const MAX_UNIT: usize = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Sound,
}

/// One frame. Times are in units of 100 ns.
#[derive(Debug)]
pub struct Unit {
    pub kind: Kind,
    pub shown: i64,
    pub decoded: i64,
    pub data: Vec<u8>,
}

struct Stream {
    pid: u16,
    kind: Kind,
    buffer: Vec<u8>,
    /// The last time seen, before undoing the wrap.
    last: Option<i64>,
}

pub struct Broadcast {
    input: BufReader<File>,
    map: Option<u16>,
    streams: Vec<Stream>,
    ready: VecDeque<Unit>,
    sound: Splitter,
    sound_clock: i64,
    header: Option<Header>,
    ended: bool,
}

impl Broadcast {
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            input: BufReader::with_capacity(PACKET * 1024, File::open(path)?),
            map: None,
            streams: Vec::new(),
            ready: VecDeque::new(),
            sound: Splitter::default(),
            sound_clock: 0,
            header: None,
            ended: false,
        })
    }

    pub fn next(&mut self) -> io::Result<Option<Unit>> {
        while self.ready.is_empty() && !self.ended {
            let mut packet = [0; PACKET];
            match self.input.read_exact(&mut packet) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    self.ended = true;
                    for i in 0..self.streams.len() {
                        self.finish_unit(i);
                    }
                    break;
                }
                Err(e) => return Err(e),
            }
            // Skip bytes until packets line up again.
            while packet[0] != 0x47 {
                let skip = packet.iter().position(|b| *b == 0x47).unwrap_or(PACKET);
                packet.copy_within(skip.., 0);
                if self.input.read_exact(&mut packet[PACKET - skip..]).is_err() {
                    break;
                }
            }
            self.packet(&packet);
        }
        Ok(self.ready.pop_front())
    }

    /// Reads ahead to find out what the sound is like. Use a separate copy for this.
    pub fn sound_header(&mut self) -> io::Result<Option<Header>> {
        for _ in 0..2000 {
            if self.header.is_some() || self.next()?.is_none() {
                break;
            }
        }
        Ok(self.header)
    }

    fn packet(&mut self, p: &[u8; PACKET]) {
        let starts = p[1] & 0x40 != 0;
        let pid = u16::from_be_bytes([p[1] & 0x1f, p[2]]);
        let from = match (p[3] >> 4) & 3 {
            1 => 4,
            3 => 5 + p[4] as usize,
            _ => return,
        };
        let Some(payload) = p.get(from..) else { return };
        if pid == 0 && starts {
            self.map = table(payload)
                .and_then(|t| t.as_chunks::<4>().0.iter().find(|c| c[..2] != [0, 0]))
                .map(|c| u16::from_be_bytes([c[2] & 0x1f, c[3]]));
        } else if Some(pid) == self.map && starts && self.streams.is_empty() {
            self.streams = table(payload).and_then(streams).unwrap_or_default();
        } else if let Some(i) = self.streams.iter().position(|s| s.pid == pid) {
            if starts {
                self.finish_unit(i);
            }
            let buffer = &mut self.streams[i].buffer;
            // Without a start, we came in halfway and have no time for this data.
            if (starts || !buffer.is_empty()) && buffer.len() < MAX_UNIT {
                buffer.extend_from_slice(payload);
            }
        }
    }

    fn finish_unit(&mut self, i: usize) {
        let stream = &mut self.streams[i];
        let raw = std::mem::take(&mut stream.buffer);
        let Some((shown, decoded, data)) = unpack(&raw) else {
            return;
        };
        let unwrap = |time: i64| {
            let near = stream.last.unwrap_or(time);
            let turns = (near - time + WRAP / 2).div_euclid(WRAP);
            time + turns * WRAP
        };
        let (shown, decoded) = (unwrap(shown), unwrap(decoded));
        stream.last = Some(decoded);
        let (shown, decoded) = (shown * 1000 / 9, decoded * 1000 / 9);
        match stream.kind {
            Kind::Picture => self.ready.push_back(Unit {
                kind: Kind::Picture,
                shown,
                decoded,
                data: data.to_vec(),
            }),
            Kind::Sound => {
                // The given time belongs to the first frame that starts in this block.
                let mut time = match self.sound.is_empty() {
                    true => shown,
                    false => self.sound_clock,
                };
                for (header, data) in self.sound.push(data) {
                    self.header.get_or_insert(header);
                    self.ready.push_back(sound(time, data));
                    time += length(&header);
                }
                self.sound_clock = time;
            }
        }
    }
}

fn sound(time: i64, data: Vec<u8>) -> Unit {
    Unit {
        kind: Kind::Sound,
        shown: time,
        decoded: time,
        data,
    }
}

pub fn length(header: &Header) -> i64 {
    adts::FRAME * 10_000_000 / header.rate as i64
}

/// The useful part of a table that fits in one packet, as these small ones do.
fn table(payload: &[u8]) -> Option<&[u8]> {
    let t = payload.get(1 + *payload.first()? as usize..)?;
    let length = u16::from_be_bytes([t.get(1)? & 0x0f, *t.get(2)?]) as usize;
    // After an 8-byte header; before a 4-byte checksum.
    t.get(8..(3 + length).checked_sub(4)?)
}

fn streams(t: &[u8]) -> Option<Vec<Stream>> {
    let mut found: Vec<Stream> = Vec::new();
    let skip = |at: usize| Some(u16::from_be_bytes([t.get(at)? & 0x0f, *t.get(at + 1)?]) as usize);
    let mut at = 4 + skip(2)?;
    while at + 5 <= t.len() {
        let kind = match t[at] {
            0x1b => Some(Kind::Picture),
            0x0f => Some(Kind::Sound),
            _ => None,
        };
        if let Some(kind) = kind.filter(|k| found.iter().all(|s| s.kind != *k)) {
            found.push(Stream {
                pid: u16::from_be_bytes([t[at + 1] & 0x1f, t[at + 2]]),
                kind,
                buffer: Vec::new(),
                last: None,
            });
        }
        at += 5 + skip(at + 3)?;
    }
    Some(found)
}

/// Splits a packet into when it is shown, when it is decoded, and its data.
fn unpack(raw: &[u8]) -> Option<(i64, i64, &[u8])> {
    if raw.get(..3)? != [0, 0, 1] {
        return None;
    }
    let time = |at: usize| {
        let b = raw.get(at..at + 5)?;
        let part = |i: usize| b[i] as i64;
        Some(
            (part(0) >> 1 & 7) << 30
                | part(1) << 22
                | (part(2) >> 1) << 15
                | part(3) << 7
                | part(4) >> 1,
        )
    };
    let flags = raw.get(7)? >> 6;
    if flags & 2 == 0 {
        return None;
    }
    let shown = time(9)?;
    let decoded = if flags == 3 { time(14)? } else { shown };
    Some((shown, decoded, raw.get(9 + *raw.get(8)? as usize..)?))
}

/// AAC sound without any container. Its times follow from counting frames.
pub struct BareSound {
    input: File,
    splitter: Splitter,
    ready: VecDeque<Unit>,
    clock: i64,
    header: Option<Header>,
}

impl BareSound {
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            input: File::open(path)?,
            splitter: Splitter::default(),
            ready: VecDeque::new(),
            clock: 0,
            header: None,
        })
    }

    pub fn sound_header(&mut self) -> io::Result<Option<Header>> {
        self.next()?;
        Ok(self.header)
    }

    pub fn next(&mut self) -> io::Result<Option<Unit>> {
        while self.ready.is_empty() {
            let mut block = vec![0; 64 * 1024];
            let n = self.input.read(&mut block)?;
            if n == 0 {
                return Ok(None);
            }
            for (header, data) in self.splitter.push(&block[..n]) {
                self.header.get_or_insert(header);
                self.ready.push_back(sound(self.clock, data));
                self.clock += length(&header);
            }
        }
        Ok(self.ready.pop_front())
    }
}

/// The two blocks of H.264 data a player needs before the first picture.
pub fn h264_setup(data: &[u8]) -> Option<Vec<u8>> {
    let find = |wanted| blocks(data).find(|b| b[0] & 31 == wanted);
    let marked = |block: &[u8]| [&[0, 0, 0, 1], block].concat();
    Some([marked(find(7)?), marked(find(8)?)].concat())
}

/// Whether playback can start at this picture.
pub fn is_key(data: &[u8]) -> bool {
    blocks(data).any(|b| b[0] & 31 == 5)
}

fn blocks(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mark = |from: usize| {
        let rest = data.get(from..)?;
        rest.windows(3)
            .position(|w| w == [0, 0, 1])
            .map(|i| from + i)
    };
    let mut next = mark(0);
    std::iter::from_fn(move || {
        loop {
            let start = next? + 3;
            next = mark(start);
            let mut block = &data[start..next.unwrap_or(data.len())];
            while let [rest @ .., 0] = block {
                block = rest;
            }
            if !block.is_empty() {
                return Some(block);
            }
        }
    })
}
