//! AAC sound as broadcast formats carry it, where every frame has its own header (ADTS).

const RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];
/// Sound samples in one frame.
pub const FRAME: i64 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub rate: u32,
    pub channels: u32,
    /// The same facts the way MP4 files store them.
    pub config: [u8; 2],
    header_len: usize,
    frame_len: usize,
}

impl Header {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let h: &[u8; 7] = data.first_chunk()?;
        if h[0] != 0xff || h[1] & 0xf6 != 0xf0 {
            return None;
        }
        let object = (h[2] >> 6) + 1;
        let rate_index = (h[2] >> 2) & 15;
        let channel_index = (h[2] & 1) << 2 | h[3] >> 6;
        let header_len = if h[1] & 1 == 1 { 7 } else { 9 };
        let frame_len = (h[3] as usize & 3) << 11 | (h[4] as usize) << 3 | h[5] as usize >> 5;
        (frame_len > header_len).then_some(Self {
            rate: *RATES.get(rate_index as usize)?,
            channels: match channel_index {
                0 => 2,
                7 => 8,
                n => n as u32,
            },
            config: [
                object << 3 | rate_index >> 1,
                (rate_index & 1) << 7 | channel_index << 3,
            ],
            header_len,
            frame_len,
        })
    }
}

/// Cuts sound into frames without headers. Frames may span the blocks it is given.
#[derive(Default)]
pub struct Splitter {
    data: Vec<u8>,
}

impl Splitter {
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn push(&mut self, block: &[u8]) -> Vec<(Header, Vec<u8>)> {
        self.data.extend_from_slice(block);
        let mut frames = Vec::new();
        let mut at = 0;
        while self.data.len() - at >= 7 {
            match Header::parse(&self.data[at..]) {
                Some(h) if self.data.len() - at < h.frame_len => break,
                Some(h) => {
                    let frame = &self.data[at + h.header_len..at + h.frame_len];
                    frames.push((h, frame.to_vec()));
                    at += h.frame_len;
                }
                // Damaged; look for the next frame.
                None => at += 1,
            }
        }
        self.data.drain(..at);
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_headers_and_splits_frames() {
        // AAC-LC, 44.1 kHz, mono, 10 bytes in all.
        let frame = [0xff, 0xf1, 0x50, 0x40, 0x01, 0x5f, 0xfc, 1, 2, 3];
        let h = Header::parse(&frame).unwrap();
        assert_eq!((h.rate, h.channels, h.config), (44100, 1, [0x12, 0x08]));
        let mut s = Splitter::default();
        let two = [&[9, 9][..], &frame, &frame].concat();
        assert_eq!(s.push(&two[..15]), [(h, vec![1, 2, 3])]);
        assert_eq!(s.push(&two[15..]), [(h, vec![1, 2, 3])]);
        assert!(s.is_empty());
    }
}
