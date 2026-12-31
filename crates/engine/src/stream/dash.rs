//! DASH manifests (.mpd).

use reqwest::Url;
use roxmltree::{Document, Node};

use super::{Load, MAX_PIECES, Piece, Quality, Track, Variant, hls, join, unsupported};
use crate::Error;

pub fn parse(text: &str, base: &Url) -> Result<Vec<Variant>, Error> {
    let broken = || unsupported("This video's list of pieces is damaged.");
    // DTDs are refused, so a manifest can't expand into gigabytes.
    let doc = Document::parse(text.trim_start_matches('\u{feff}')).map_err(|_| broken())?;
    let mpd = doc.root_element();
    if mpd.attribute("type") == Some("dynamic") {
        return Err(hls::live());
    }
    if doc
        .descendants()
        .any(|n| n.tag_name().name() == "ContentProtection")
    {
        return Err(hls::protected());
    }
    let periods: Vec<_> = children(mpd, "Period").collect();
    let [period] = periods[..] else {
        return Err(unsupported(
            "This video is made of several separate parts, which Downriver can't join yet.",
        ));
    };
    let seconds = period
        .attribute("duration")
        .or(mpd.attribute("mediaPresentationDuration"))
        .and_then(duration)
        .unwrap_or(0.0);
    let base = base_url(period, &base_url(mpd, base)?)?;

    let (mut videos, mut sounds) = (Vec::new(), Vec::new());
    for set in children(period, "AdaptationSet") {
        let set_base = base_url(set, &base)?;
        for r in children(set, "Representation") {
            let get = |name| r.attribute(name).or(set.attribute(name));
            let kind = get("contentType").or(get("mimeType")).unwrap_or_default();
            let entry = (
                Quality {
                    height: get("height").and_then(|h| h.parse().ok()),
                    bandwidth: get("bandwidth").and_then(|b| b.parse().ok()).unwrap_or(0),
                },
                format!(
                    "{} {}",
                    get("codecs").unwrap_or_default(),
                    get("mimeType").unwrap_or_default()
                ),
                [period, set, r],
                base_url(r, &set_base)?,
            );
            if kind.starts_with("video") {
                videos.push(entry);
            } else if kind.starts_with("audio") {
                sounds.push(entry);
            }
        }
    }
    let load = |(q, _, nodes, base): &(Quality, String, [Node; 3], Url)| {
        pieces(nodes, base, q.bandwidth, seconds)
    };
    // The best sound Windows can put in an MP4.
    let sound = sounds
        .iter()
        .max_by_key(|s| (s.1.contains("mp4a"), s.0.bandwidth));
    let mut variants = Vec::new();
    for video in &videos {
        variants.push(Variant {
            quality: Quality {
                height: video.0.height,
                bandwidth: video.0.bandwidth + sound.map_or(0, |s| s.0.bandwidth),
            },
            codecs: video.1.clone(),
            video: load(video)?,
            audio: sound.map(load).transpose()?,
        });
    }
    Ok(variants)
}

fn pieces(nodes: &[Node; 3], base: &Url, bandwidth: u64, seconds: f64) -> Result<Load, Error> {
    let id = nodes[2].attribute("id").unwrap_or_default();
    // Settings on the outer elements apply unless an inner one replaces them.
    let of = |tag: &'static str| {
        nodes
            .iter()
            .rev()
            .filter_map(move |n| children(*n, tag).next())
    };
    let attribute = |tag, name| of(tag).find_map(|n| n.attribute(name));
    let number = |tag, name| attribute(tag, name).and_then(|v| v.parse::<u64>().ok());

    let mut list = Vec::new();
    if let Some(media) = attribute("SegmentTemplate", "media") {
        const T: &str = "SegmentTemplate";
        let piece = |template: &str, number: u64, time: u64, seconds: f64| {
            Ok::<_, Error>(Piece {
                url: join(base, &fill(template, id, bandwidth, number, time))?,
                range: None,
                seconds,
            })
        };
        if let Some(init) = attribute(T, "initialization") {
            list.push(piece(init, 0, 0, 0.0)?);
        }
        let scale = number(T, "timescale").unwrap_or(1).max(1) as f64;
        let mut n = number(T, "startNumber").unwrap_or(1);
        let timeline = of(T).find_map(|t| children(t, "SegmentTimeline").next());
        if let Some(timeline) = timeline {
            let mut time = 0;
            let end = (seconds * scale) as u64 + number(T, "presentationTimeOffset").unwrap_or(0);
            for s in children(timeline, "S") {
                let get = |name| s.attribute(name).and_then(|v| v.parse::<i64>().ok());
                time = get("t").map_or(time, |t| t.max(0) as u64);
                let length = get("d").unwrap_or(0).max(1) as u64;
                let count = match get("r").unwrap_or(0) {
                    r if r >= 0 => r as u64 + 1,
                    // Repeats until the end.
                    _ => end.saturating_sub(time).div_ceil(length),
                };
                check_count(list.len() as u64 + count)?;
                for _ in 0..count {
                    list.push(piece(media, n, time, length as f64 / scale)?);
                    n += 1;
                    time += length;
                }
            }
        } else {
            let length = number(T, "duration").unwrap_or(0) as f64 / scale;
            if length <= 0.0 {
                return Err(unsupported("This video's list of pieces is damaged."));
            }
            // A sliver left over by rounding is not another piece.
            let count = (seconds / length - 0.001).ceil().max(1.0) as u64;
            check_count(count)?;
            for i in 0..count {
                list.push(piece(media, n + i, i * (length * scale) as u64, length)?);
            }
        }
    } else if let Some(segments) = of("SegmentList").next() {
        let scale = number("SegmentList", "timescale").unwrap_or(1).max(1) as f64;
        let length = number("SegmentList", "duration").unwrap_or(1) as f64 / scale;
        let range = |r: &str| {
            let (first, last) = r.split_once('-')?;
            Some((
                first.parse().ok()?,
                last.parse::<u64>().ok()?.checked_add(1)?,
            ))
        };
        if let Some(init) = children(segments, "Initialization").next() {
            list.push(Piece {
                url: join(base, init.attribute("sourceURL").unwrap_or_default())?,
                range: init.attribute("range").and_then(range),
                seconds: 0.0,
            });
        }
        for s in children(segments, "SegmentURL") {
            list.push(Piece {
                url: join(base, s.attribute("media").unwrap_or_default())?,
                range: s.attribute("mediaRange").and_then(range),
                seconds: length,
            });
        }
    } else {
        return Ok(Load::File(base.clone(), seconds));
    }
    Ok(Load::Ready(Track { groups: vec![list] }))
}

fn check_count(count: u64) -> Result<(), Error> {
    match count <= MAX_PIECES as u64 {
        true => Ok(()),
        false => Err(unsupported("This video has too many pieces.")),
    }
}

/// Fills in `$Number%05d$` and the like.
fn fill(template: &str, id: &str, bandwidth: u64, number: u64, time: u64) -> String {
    let mut out = String::new();
    for (i, part) in template.split('$').enumerate() {
        if i % 2 == 0 {
            out += part;
            continue;
        }
        let (name, format) = part.split_once('%').unwrap_or((part, ""));
        let width = format.trim_end_matches('d').parse().unwrap_or(0).min(20);
        match name {
            "" => out.push('$'),
            "RepresentationID" => out += id,
            "Bandwidth" => out += &format!("{bandwidth:0width$}"),
            "Number" => out += &format!("{number:0width$}"),
            "Time" => out += &format!("{time:0width$}"),
            _ => {}
        }
    }
    out
}

fn children<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(move |n| n.tag_name().name() == name)
}

fn base_url(node: Node, base: &Url) -> Result<Url, Error> {
    match children(node, "BaseURL").next().and_then(|n| n.text()) {
        Some(address) => join(base, address.trim()),
        None => Ok(base.clone()),
    }
}

/// `PT1H2M3.5S`, in seconds.
fn duration(text: &str) -> Option<f64> {
    let (days, time) = text.strip_prefix('P')?.split_once('T')?;
    let mut total = match days.strip_suffix('D') {
        Some(d) => d.parse::<f64>().ok()? * 86_400.0,
        None => 0.0,
    };
    let mut number = String::new();
    for c in time.chars() {
        let unit = match c {
            'H' => 3600.0,
            'M' => 60.0,
            'S' => 1.0,
            _ => {
                number.push(c);
                continue;
            }
        };
        total += number.parse::<f64>().ok()? * unit;
        number.clear();
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(inner: &str) -> Result<Vec<Variant>, Error> {
        let text = format!(
            "<MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" mediaPresentationDuration=\"PT1M10.0S\"><Period>{inner}</Period></MPD>"
        );
        parse(&text, &"https://a.test/v/m.mpd".parse().unwrap())
    }

    #[test]
    fn reads_templates() {
        let v = read(
            "<AdaptationSet mimeType='video/mp4'><SegmentTemplate media='$RepresentationID$/$Number%03d$.m4s' initialization='$RepresentationID$/i.mp4' duration='20000' timescale='1000' startNumber='5'/>\
             <Representation id='hd' height='720' bandwidth='900'/></AdaptationSet>\
             <AdaptationSet contentType='audio'><BaseURL>snd/</BaseURL><SegmentTemplate media='$Time$.m4s' timescale='10'><SegmentTimeline><S t='0' d='300' r='-1'/></SegmentTimeline></SegmentTemplate>\
             <Representation id='a' codecs='mp4a.40.2' bandwidth='100'/></AdaptationSet>",
        )
        .unwrap();
        assert_eq!(
            (v[0].quality.height, v[0].quality.bandwidth),
            (Some(720), 1000)
        );
        let paths = |l: &Load| match l {
            Load::Ready(t) => t.groups[0]
                .iter()
                .map(|p| p.url.path().to_string())
                .collect::<Vec<_>>(),
            _ => panic!(),
        };
        assert_eq!(
            paths(&v[0].video),
            [
                "/v/hd/i.mp4",
                "/v/hd/005.m4s",
                "/v/hd/006.m4s",
                "/v/hd/007.m4s",
                "/v/hd/008.m4s"
            ]
        );
        assert_eq!(
            paths(v[0].audio.as_ref().unwrap()),
            ["/v/snd/0.m4s", "/v/snd/300.m4s", "/v/snd/600.m4s"]
        );
    }

    #[test]
    fn reads_whole_files_and_refuses_protection() {
        let set = "<AdaptationSet mimeType='video/mp4'><Representation id='1'><BaseURL>full.mp4</BaseURL></Representation></AdaptationSet>";
        assert!(
            matches!(&read(set).unwrap()[0].video, Load::File(u, s) if u.path() == "/v/full.mp4" && *s == 70.0)
        );
        assert!(read("<AdaptationSet><ContentProtection/></AdaptationSet>").is_err());
        let endless = "<AdaptationSet mimeType='video/mp4'><SegmentTemplate media='$Time$'><SegmentTimeline><S d='1' r='99999999999'/></SegmentTimeline></SegmentTemplate><Representation id='1'/></AdaptationSet>";
        assert!(read(endless).is_err());
    }
}
