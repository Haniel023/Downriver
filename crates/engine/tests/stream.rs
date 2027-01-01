//! Downloads small test-pattern videos from a local server.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use downriver_engine::reqwest::{Url, header::HeaderMap};
use downriver_engine::stream::{Request, download, look, relink};
use downriver_engine::{Error, Options, Outcome, Progress, client, discard_partial, saved_bytes};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Site {
    port: u16,
    log: Mutex<Vec<String>>,
    /// Requests to answer with an error first.
    failures: AtomicUsize,
    delay: Duration,
}

/// Serves tests/media, plus playlists made here.
async fn serve(site: Site) -> Arc<Site> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Arc::new(Site {
        port: listener.local_addr().unwrap().port(),
        ..site
    });
    let shared = site.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let site = shared.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    match socket.read_u8().await {
                        Ok(b) => head.push(b),
                        Err(_) => return,
                    }
                }
                let head = String::from_utf8(head).unwrap().to_lowercase();
                let path = head.split(' ').nth(1).unwrap()[1..].to_string();
                site.log.lock().unwrap().push(path.clone());
                tokio::time::sleep(site.delay).await;
                let fail = !path.contains(".m")
                    && site
                        .failures
                        .try_update(SeqCst, SeqCst, |n| n.checked_sub(1))
                        .is_ok();
                let range = head.split_once("range: bytes=").map(|(_, r)| {
                    let (a, b) = r.lines().next().unwrap().split_once('-').unwrap();
                    (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap())
                });
                let reply = match body(&path) {
                    _ if fail => {
                        b"HTTP/1.1 503 Busy\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                            .to_vec()
                    }
                    None => b"HTTP/1.1 404 No\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        .to_vec(),
                    Some(data) => {
                        let (status, extra, data) = match range {
                            Some((a, b)) => {
                                let b = b.min(data.len() - 1);
                                let extra =
                                    format!("content-range: bytes {a}-{b}/{}\r\n", data.len());
                                ("206 Partial", extra, data[a..=b].to_vec())
                            }
                            None => ("200 OK", String::new(), data),
                        };
                        let head = format!(
                            "HTTP/1.1 {status}\r\ncontent-length: {}\r\n{extra}connection: close\r\n\r\n",
                            data.len()
                        );
                        [head.into_bytes(), data].concat()
                    }
                };
                let _ = socket.write_all(&reply).await;
            });
        }
    });
    site
}

fn body(path: &str) -> Option<Vec<u8>> {
    match path {
        // The same clip twice, as when an advert is inserted.
        "twice.m3u8" => {
            let once = "#EXTINF:2,\nts0.ts\n#EXTINF:2,\nts1.ts\n#EXTINF:2,\nts2.ts\n";
            Some(format!("#EXTM3U\n{once}#EXT-X-DISCONTINUITY\n{once}#EXT-X-ENDLIST").into())
        }
        "again.m3u8" => body("ts.m3u8"),
        "other.m3u8" => Some(
            "#EXTM3U\n#EXTINF:2,\nts2.ts\n#EXTINF:2,\nts0.ts\n#EXTINF:2,\nts1.ts\n#EXT-X-ENDLIST".into(),
        ),
        "whole.mpd" => Some(
            "<MPD mediaPresentationDuration='PT6S'><Period><AdaptationSet mimeType='video/mp4'>\
             <Representation id='1' height='108' bandwidth='9'><BaseURL>whole.mp4</BaseURL></Representation></AdaptationSet></Period></MPD>"
                .into(),
        ),
        "whole.mp4" => Some(["v-init.mp4", "v-0.m4s", "v-1.m4s", "v-2.m4s"].iter().flat_map(|f| body(f).unwrap()).collect()),
        "bare.m3u8" => Some(
            "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",URI=\"bare-sound.m3u8\"\n\
             #EXT-X-STREAM-INF:BANDWIDTH=9,RESOLUTION=192x108,AUDIO=\"a\"\nts.m3u8\n"
                .into(),
        ),
        "bare-sound.m3u8" => Some("#EXTM3U\n#EXTINF:6,\nsound.aac\n#EXT-X-ENDLIST".into()),
        "junk.m3u8" => Some("#EXTM3U\n#EXTINF:2,\njunk.ts\n#EXT-X-ENDLIST".into()),
        "junk.ts" => Some(vec![7; 1000]),
        _ => std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media").join(path)).ok(),
    }
}

fn options() -> Options {
    Options {
        retry_base: Duration::from_millis(5),
        checkpoint_every: Duration::ZERO,
        ..Options::default()
    }
}

async fn get(
    site: &Site,
    path: &str,
    dest: PathBuf,
    cancel: CancellationToken,
) -> (Result<Outcome, Error>, Progress) {
    let client = client(&options()).unwrap();
    let url: Url = format!("http://127.0.0.1:{}/{path}", site.port)
        .parse()
        .unwrap();
    let headers = HeaderMap::new();
    let quality = match look(&client, &url, &headers).await {
        Ok(choices) => choices[0].quality,
        Err(e) => return (Err(e), Progress::default()),
    };
    let request = Request {
        url,
        dest,
        headers,
        quality,
    };
    let (tx, rx) = watch::channel(Progress::default());
    let result = download(&client, &request, &options(), cancel, &tx).await;
    (result, rx.borrow().clone())
}

/// The number of pictures and sound frames in an ordinary MP4.
fn frames(path: &Path) -> Vec<u32> {
    let data = std::fs::read(path).unwrap();
    let tables = data.windows(4).enumerate().filter(|(_, w)| w == b"stsz");
    tables
        .map(|(i, _)| u32::from_be_bytes(data[i + 12..i + 16].try_into().unwrap()))
        .collect()
}

/// Length in seconds of an ordinary MP4, and whether it has picture and sound.
fn check(path: &Path) -> (f64, bool, bool) {
    let data = std::fs::read(path).unwrap();
    let find = |tag: &[u8]| data.windows(tag.len()).position(|w| w == tag);
    let at = find(b"mvhd").expect("an MP4 header") + 4;
    let number = |i: usize| u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as f64;
    let seconds = match data[at] {
        0 => number(at + 16) / number(at + 12),
        _ => (number(at + 24) * 4294967296.0 + number(at + 28)) / number(at + 20),
    };
    (seconds, find(b"avc1").is_some(), find(b"mp4a").is_some())
}

#[tokio::test(flavor = "multi_thread")]
async fn saves_every_kind_as_one_mp4() {
    let site = serve(Site {
        failures: AtomicUsize::new(3),
        ..Site::default()
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    for (path, length, sound) in [
        ("ts.m3u8", 6.0, true),
        ("master.m3u8", 6.0, true),
        ("manifest.mpd", 6.0, true),
        ("twice.m3u8", 12.0, true),
        ("whole.mpd", 6.0, false),
        ("bare.m3u8", 6.0, true),
    ] {
        let dest = dir.path().join(format!("{path}.mp4"));
        let (result, progress) = get(&site, path, dest.clone(), CancellationToken::new()).await;
        assert_eq!(result.unwrap(), Outcome::Completed(dest.clone()), "{path}");
        let (seconds, has_video, has_sound) = check(&dest);
        assert!((seconds - length).abs() < 0.3, "{path}: {seconds} seconds");
        assert!(has_video && has_sound == sound, "{path}");
        let pictures = (length * 25.0) as u32;
        assert_eq!(frames(&dest)[0], pictures, "{path}: every picture is there");
        assert!(progress.combining && progress.total == Some(progress.downloaded));
        if let Ok(keep) = std::env::var("KEEP_VIDEOS") {
            std::fs::copy(&dest, Path::new(&keep).join(format!("{path}.mp4"))).unwrap();
        }
    }
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left.len(), 6, "nothing left behind: {left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn continues_where_it_stopped() {
    let site = serve(Site {
        delay: Duration::from_millis(150),
        ..Site::default()
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("a.mp4");
    let one = Options {
        connections: 1,
        ..options()
    };
    let client = client(&one).unwrap();
    let url: Url = format!("http://127.0.0.1:{}/ts.m3u8", site.port)
        .parse()
        .unwrap();
    let quality = look(&client, &url, &HeaderMap::new()).await.unwrap()[0].quality;
    let request = Request {
        url,
        dest: dest.clone(),
        headers: HeaderMap::new(),
        quality,
    };
    let (tx, _rx) = watch::channel(Progress::default());

    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let watched = dest.clone();
    tokio::spawn(async move {
        while saved_bytes(&watched).unwrap_or(0) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        stop.cancel();
    });
    assert_eq!(
        download(&client, &request, &one, cancel, &tx)
            .await
            .unwrap(),
        Outcome::Paused
    );
    assert!(saved_bytes(&dest).unwrap() > 0 && !dest.exists());
    // The link expires, and the website gives out another.
    let to = |path: &str| Request {
        url: request.url.join(path).unwrap(),
        ..request.clone()
    };
    for other in ["other.m3u8", "twice.m3u8"] {
        let result = relink(&client, &to(other)).await;
        assert!(matches!(result, Err(Error::DifferentFile)), "{result:?}");
    }
    let request = to("again.m3u8");
    relink(&client, &request).await.unwrap();
    site.log.lock().unwrap().clear();
    let done = download(&client, &request, &one, CancellationToken::new(), &tx).await;
    assert_eq!(done.unwrap(), Outcome::Completed(dest.clone()));
    assert!((check(&dest).0 - 6.0).abs() < 0.3);
    let log = site.log.lock().unwrap();
    assert!(!log.iter().any(|p| p == "ts0.ts"), "{log:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn explains_what_it_cannot_save_and_cleans_up() {
    let site = serve(Site::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("a.mp4");
    let (result, _) = get(&site, "junk.m3u8", dest.clone(), CancellationToken::new()).await;
    assert!(matches!(result, Err(Error::Unsupported(_))), "{result:?}");
    discard_partial(&dest).unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    let (result, _) = get(&site, "missing.m3u8", dest, CancellationToken::new()).await;
    assert!(matches!(result, Err(Error::Status { status: 404, .. })));
}
