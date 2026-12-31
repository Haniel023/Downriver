//! HLS playlists (.m3u8).

use reqwest::Url;

use super::{Load, Piece, Playlist, Quality, Track, Variant, join, unsupported};
use crate::Error;

pub fn parse(text: &str, base: &Url) -> Result<Playlist, Error> {
    if text.contains("#EXT-X-STREAM-INF") {
        master(text, base).map(Playlist::Choices)
    } else {
        media(text, base).map(Playlist::Single)
    }
}

/// The list of qualities, each with its own playlist.
fn master(text: &str, base: &Url) -> Result<Vec<Variant>, Error> {
    let mut variants = Vec::new();
    let mut audio: Vec<Rendition> = Vec::new();
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    while let Some(line) = lines.next() {
        if let Some(list) = line.strip_prefix("#EXT-X-MEDIA:") {
            if attribute(list, "TYPE") == Some("AUDIO") {
                audio.push(Rendition {
                    group: attribute(list, "GROUP-ID").unwrap_or_default().into(),
                    default: attribute(list, "DEFAULT") == Some("YES"),
                    // Without an address, the sound is part of the picture's playlist.
                    url: attribute(list, "URI").map(|u| join(base, u)).transpose()?,
                });
            }
        } else if let Some(list) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let Some(address) = lines.by_ref().find(|l| !l.starts_with('#')) else {
                break;
            };
            let number = |name| attribute(list, name).and_then(|v| v.parse::<u64>().ok());
            let height = attribute(list, "RESOLUTION")
                .and_then(|r| r.split_once('x'))
                .and_then(|(_, h)| h.parse().ok());
            variants.push((
                Variant {
                    quality: Quality {
                        height,
                        bandwidth: number("AVERAGE-BANDWIDTH")
                            .or(number("BANDWIDTH"))
                            .unwrap_or(0),
                    },
                    codecs: attribute(list, "CODECS").unwrap_or_default().into(),
                    video: Load::Playlist(join(base, address)?),
                    audio: None,
                },
                attribute(list, "AUDIO").unwrap_or_default().to_string(),
            ));
        }
    }
    let with_audio = |(mut variant, group): (Variant, String)| {
        let mut options = audio
            .iter()
            .filter(|a| a.group == group && !group.is_empty());
        let first = options.clone().next();
        variant.audio = options
            .find(|a| a.default)
            .or(first)
            .and_then(|a| a.url.clone())
            .map(Load::Playlist);
        variant
    };
    Ok(variants.into_iter().map(with_audio).collect())
}

struct Rendition {
    group: String,
    default: bool,
    url: Option<Url>,
}

/// The pieces of one quality.
pub fn media(text: &str, base: &Url) -> Result<Track, Error> {
    if !text.trim_start_matches('\u{feff}').starts_with("#EXTM3U") {
        return Err(unsupported("This link doesn't lead to a video playlist."));
    }
    let mut groups: Vec<Vec<Piece>> = vec![Vec::new()];
    let mut seconds = 0.0;
    let mut range = None;
    let mut last_end = 0;
    let mut map: Option<Piece> = None;
    let mut ended = false;
    for line in text.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            let number = info.split(',').next().unwrap_or_default();
            seconds = number.trim().parse().unwrap_or(0.0);
        } else if let Some(list) = line.strip_prefix("#EXT-X-KEY:") {
            if attribute(list, "METHOD") != Some("NONE") {
                return Err(protected());
            }
        } else if let Some(list) = line.strip_prefix("#EXT-X-MAP:") {
            let address = attribute(list, "URI").unwrap_or_default();
            let new = Piece {
                url: join(base, address)?,
                range: attribute(list, "BYTERANGE").and_then(|r| byte_range(r, 0)),
                seconds: 0.0,
            };
            if map.as_ref() != Some(&new) {
                map = Some(new);
                groups.push(Vec::new());
            }
        } else if let Some(r) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range = byte_range(r, last_end);
        } else if line == "#EXT-X-DISCONTINUITY" {
            // What follows was encoded separately, so it can't be joined byte by byte.
            groups.push(Vec::new());
        } else if line == "#EXT-X-ENDLIST" {
            ended = true;
        } else if !line.is_empty() && !line.starts_with('#') {
            let group = groups.last_mut().expect("never empty");
            if group.is_empty() {
                group.extend(map.clone());
            }
            last_end = range.map_or(0, |(_, end)| end);
            group.push(Piece {
                url: join(base, line)?,
                range: range.take(),
                seconds,
            });
        }
    }
    if !ended {
        return Err(live());
    }
    groups.retain(|g| !g.is_empty());
    Ok(Track { groups })
}

pub fn protected() -> Error {
    unsupported("This video is copy-protected or encrypted, so Downriver can't save it.")
}

pub fn live() -> Error {
    unsupported("This is a live stream. Downriver can only save videos that have ended.")
}

/// `length[@start]`, as start and end.
fn byte_range(text: &str, next: u64) -> Option<(u64, u64)> {
    let (length, start) = match text.split_once('@') {
        Some((l, s)) => (l, s.trim().parse().ok()?),
        None => (text, next),
    };
    Some((
        start,
        length.trim().parse::<u64>().ok()?.checked_add(start)?,
    ))
}

/// Finds a value in `NAME=value,NAME="quoted, value"`.
fn attribute<'a>(list: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = list;
    loop {
        let (key, value) = rest.split_once('=')?;
        let (value, after) = match value.strip_prefix('"') {
            Some(quoted) => {
                let (v, after) = quoted.split_once('"')?;
                (v, after.strip_prefix(',').unwrap_or(after))
            }
            None => value.split_once(',').unwrap_or((value, "")),
        };
        if key.trim() == name {
            return Some(value.trim());
        }
        rest = after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        "https://a.test/v/list.m3u8?key=1".parse().unwrap()
    }

    #[test]
    fn reads_qualities_and_separate_sound() {
        let text = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"x\",NAME=\"a, b\",URI=\"fr.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"x\",DEFAULT=YES,URI=\"en.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=900,CODECS=\"avc1.4d,mp4a.40.2\",RESOLUTION=1280x720,AUDIO=\"x\"\nhd.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=100,RESOLUTION=320x180\n/low.m3u8\n";
        let Playlist::Choices(v) = parse(text, &base()).unwrap() else {
            panic!()
        };
        assert_eq!(
            (v[0].quality.height, v[0].quality.bandwidth),
            (Some(720), 900)
        );
        assert_eq!(v[0].codecs, "avc1.4d,mp4a.40.2");
        assert!(matches!(&v[0].audio, Some(Load::Playlist(u)) if u.path() == "/v/en.m3u8"));
        assert!(matches!(&v[1].video, Load::Playlist(u) if u.path() == "/low.m3u8"));
        assert!(v[1].audio.is_none());
    }

    #[test]
    fn reads_pieces_ranges_and_breaks() {
        let text = "#EXTM3U\n#EXT-X-MAP:URI=\"i.mp4\",BYTERANGE=\"50@0\"\n#EXTINF:4,\n#EXT-X-BYTERANGE:100@50\nx.mp4\n\
            #EXTINF:2.5,\n#EXT-X-BYTERANGE:10\nx.mp4\n#EXT-X-DISCONTINUITY\n#EXTINF:1,\ny.mp4\n#EXT-X-ENDLIST";
        let track = media(text, &base()).unwrap();
        let ranges: Vec<_> = track.groups[0].iter().map(|p| p.range).collect();
        assert_eq!(ranges, [Some((0, 50)), Some((50, 150)), Some((150, 160))]);
        assert_eq!(track.groups.len(), 2);
        assert_eq!(
            track.groups[1][0].url.path(),
            "/v/i.mp4",
            "each part needs the header"
        );
        assert_eq!(track.seconds(), 7.5);
    }

    #[test]
    fn refuses_protected_live_and_local() {
        let refused = |body: &str| {
            media(&format!("#EXTM3U\n{body}"), &base())
                .unwrap_err()
                .to_string()
        };
        assert!(
            refused("#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:1,\na.ts\n#EXT-X-ENDLIST")
                .contains("protected")
        );
        assert!(refused("#EXTINF:1,\na.ts").contains("live"));
        assert!(refused("#EXTINF:1,\nfile:///c:/secret\n#EXT-X-ENDLIST").contains("address"));
        assert!(refused("#EXTINF:1,\nhttp://a.test/a.ts\n#EXT-X-ENDLIST").contains("address"));
    }
}
