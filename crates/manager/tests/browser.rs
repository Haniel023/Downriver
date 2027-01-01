#![cfg(windows)]
//! What happens when the browser hands over a download.

use std::sync::Arc;
use std::time::Duration;

use downriver_manager::browser::serve;
use downriver_manager::{Answer, Category, Manager, Safety, Settings, Status, When};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::net::windows::named_pipe::ClientOptions;

const BODY: &[u8] = &[7; 300_000];

/// `/start` needs the first site's cookie and redirects to `/file` on another host name,
/// which needs its own cookie and must not see the first one. Without cookies both answer
/// with a sign-in page, as real sites do.
async fn site() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(stream.read_u8().await?);
                }
                let head = String::from_utf8(head).unwrap();
                let header = |name: &str| {
                    let mut lines = head.lines().filter_map(|l| l.split_once(": "));
                    lines
                        .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        .map(|(_, v)| v.to_string())
                        .unwrap_or_default()
                };
                let known = header("user-agent") == "TestBrowser"
                    && header("referer").contains("127.0.0.1");
                let (cookie, close) = (header("cookie"), "Connection: close\r\n\r\n");
                let reply = if head.starts_with("GET /start") && cookie == "first=1" && known {
                    format!("HTTP/1.1 302 Go\r\nLocation: http://localhost:{port}/file\r\nContent-Length: 0\r\n{close}")
                        .into_bytes()
                } else if head.starts_with("GET /file") && cookie == "second=2" && known {
                    let range = header("range");
                    let (a, b) = range.trim_start_matches("bytes=").split_once('-').unwrap();
                    let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
                    let head = format!(
                        "HTTP/1.1 206 OK\r\nContent-Type: application/zip\r\nContent-Range: bytes {a}-{b}/{}\r\nContent-Length: {}\r\n{close}",
                        BODY.len(),
                        b - a + 1
                    );
                    [head.as_bytes(), &BODY[a..=b]].concat()
                } else {
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 7\r\n{close}sign in").into_bytes()
                };
                stream.write_all(&reply).await?;
                stream.shutdown().await
            });
        }
    });
    port
}

fn offer(port: u16, with_cookies: bool, size: Option<usize>) -> Value {
    let cookie = |name, value, domain| {
        json!({ "name": name, "value": value, "domain": domain, "hostOnly": true, "path": "/", "secure": false,
                "sameSite": "lax" })
    };
    let cookies = [
        cookie("first", "1", "127.0.0.1"),
        cookie("second", "2", "localhost"),
    ];
    json!({
        "type": "add",
        "url": format!("http://127.0.0.1:{port}/start"),
        "finalUrl": format!("http://localhost:{port}/file"),
        "filename": "report.zip",
        "size": size,
        "referrer": format!("http://127.0.0.1:{port}/page"),
        "userAgent": "TestBrowser",
        "cookies": if with_cookies { &cookies[..] } else { &[] },
    })
}

async fn send(pipe: &str, message: &str) -> Value {
    let client = loop {
        match ClientOptions::new().open(pipe) {
            Ok(c) => break c,
            Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    };
    let mut client = BufReader::new(client);
    client
        .write_all(format!("{message}\n").as_bytes())
        .await
        .unwrap();
    client.flush().await.unwrap();
    let mut line = String::new();
    client.read_line(&mut line).await.unwrap();
    serde_json::from_str(&line).unwrap()
}

fn start(dir: &std::path::Path, name: &str) -> (Arc<Manager>, String) {
    let manager = Manager::open(&dir.join("data"), dir.join("files")).unwrap();
    let pipe = format!(r"\\.\pipe\downriver-test-{}-{name}", std::process::id());
    let (m, p) = (manager.clone(), pipe.clone());
    tokio::spawn(async move { serve(m, &p, "1.2.3", |_| {}).await.unwrap() });
    // Most tests are about the hand-over itself.
    let quiet = Settings {
        ask_from_browser: false,
        show_details: false,
        ..manager.settings()
    };
    manager.set_settings(quiet).unwrap();
    (manager, pipe)
}

#[tokio::test(flavor = "multi_thread")]
async fn takes_over_a_signed_in_download() {
    let port = site().await;
    let dir = tempfile::tempdir().unwrap();
    let (manager, pipe) = start(dir.path(), "signed-in");
    let reply = send(&pipe, &offer(port, true, Some(BODY.len())).to_string()).await;
    assert_eq!(
        reply,
        json!({ "ok": true, "filename": "report.zip", "window": false, "version": "1.2.3" })
    );
    let mut changed = manager.subscribe();
    let done = async {
        while manager.list()[0].item.safety.is_none() {
            assert_ne!(
                manager.list()[0].item.status,
                Status::Failed,
                "{:?}",
                manager.list()
            );
            changed.changed().await.unwrap();
        }
    };
    tokio::time::timeout(Duration::from_secs(20), done)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(dir.path().join("files/Compressed/report.zip")).unwrap(),
        BODY
    );
    let saved = std::fs::read_to_string(dir.path().join("data/downloads.json")).unwrap();
    let saved: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(
        saved["sessions"],
        json!({}),
        "cookies must go once the file is complete"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn leaves_the_browser_what_it_cannot_fetch() {
    let port = site().await;
    let dir = tempfile::tempdir().unwrap();
    let (manager, pipe) = start(dir.path(), "refuse");
    for (cookies, size) in [(false, Some(BODY.len())), (false, None), (true, Some(5))] {
        let reply = send(&pipe, &offer(port, cookies, size).to_string()).await;
        assert_eq!(reply["ok"], false, "{reply}");
    }
    assert_eq!(send(&pipe, r#"{"type":"ping"}"#).await["ok"], true);
    assert!(manager.list().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn stores_cookies_encrypted_until_removed() {
    let port = site().await;
    let dir = tempfile::tempdir().unwrap();
    let (manager, pipe) = start(dir.path(), "stored");
    // A download that cannot write its file fails, and so stays unfinished.
    std::fs::write(dir.path().join("files"), "in the way").unwrap();
    assert_eq!(
        send(&pipe, &offer(port, true, None).to_string()).await["ok"],
        true
    );
    let list_file = dir.path().join("data/downloads.json");
    let saved = std::fs::read_to_string(&list_file).unwrap();
    assert!(
        saved.contains("\"sessions\": {\n    \"1\"") && !saved.contains("second"),
        "{saved}"
    );
    let id = manager.list()[0].item.id;
    let mut changed = manager.subscribe();
    while manager.list()[0].item.status != Status::Failed {
        changed.changed().await.unwrap();
    }
    std::fs::remove_file(dir.path().join("files")).unwrap();
    manager.remove(id).await.unwrap();
    assert!(
        std::fs::read_to_string(&list_file)
            .unwrap()
            .contains("\"sessions\": {}")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn remembers_that_the_extension_connected() {
    let dir = tempfile::tempdir().unwrap();
    let (manager, pipe) = start(dir.path(), "seen");
    assert_eq!(send(&pipe, "nonsense").await["ok"], false);
    assert!(!manager.extension_seen());
    assert_eq!(send(&pipe, r#"{"type":"ping"}"#).await["ok"], true);
    assert!(manager.extension_seen());
    let again = Manager::open(&dir.path().join("data"), dir.path().join("files")).unwrap();
    assert!(again.extension_seen());
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_where_to_save() {
    let port = site().await;
    let dir = tempfile::tempdir().unwrap();
    let (manager, pipe) = start(dir.path(), "ask");
    manager
        .set_settings(Settings {
            ask_from_browser: true,
            ..manager.settings()
        })
        .unwrap();
    let ask = offer(port, true, Some(BODY.len())).to_string();
    assert_eq!(send(&pipe, &ask).await["window"], true);
    assert!(
        manager.list().is_empty(),
        "nothing starts before the answer"
    );
    let question = manager.question(1).unwrap();
    assert_eq!(
        (question.filename.as_str(), question.category),
        ("report.zip", Category::Compressed)
    );

    let chosen = dir.path().join("chosen");
    let answer = Answer {
        filename: "../renamed.zip".into(),
        dir: chosen.clone(),
        remember: Some(Category::Compressed),
        when: When::Now,
        quality: None,
    };
    let bad = Answer {
        dir: "relative".into(),
        ..answer.clone()
    };
    assert!(manager.answer(1, bad).is_err() && manager.question(1).is_some());
    manager.answer(1, answer.clone()).unwrap();
    assert!(manager.answer(1, answer.clone()).is_err(), "answered twice");
    let mut changed = manager.subscribe();
    while manager.list()[0].item.safety.is_none() {
        changed.changed().await.unwrap();
    }
    let item = manager.list()[0].item.clone();
    assert_eq!(
        (item.id, item.status, item.resumable),
        (1, Status::Completed, Some(true))
    );
    assert!(matches!(
        item.safety,
        Some(Safety::NoThreats | Safety::NotChecked)
    ));
    assert_eq!(std::fs::read(chosen.join("renamed.zip")).unwrap(), BODY);
    assert_eq!(manager.settings().folder(Category::Compressed), chosen);

    // Saved for later, then dismissed, then too many at once.
    send(&pipe, &ask).await;
    manager
        .answer(
            2,
            Answer {
                when: When::Later,
                ..answer
            },
        )
        .unwrap();
    assert_eq!(manager.list()[1].item.status, Status::Paused);
    send(&pipe, &ask).await;
    manager.dismiss(3);
    assert!(manager.question(3).is_none());
    for _ in 0..10 {
        assert_eq!(send(&pipe, &ask).await["ok"], true);
    }
    assert_eq!(send(&pipe, &ask).await["ok"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn continues_an_older_download() {
    let port = site().await;
    let dir = tempfile::tempdir().unwrap();
    let (manager, pipe) = start(dir.path(), "continue");
    manager
        .set_settings(Settings {
            ask_from_browser: true,
            ..manager.settings()
        })
        .unwrap();
    let files = dir.path().join("files");
    let old = manager
        .add_for(
            When::Later,
            "http://old.test/",
            "old.zip",
            Some(files.clone()),
            Some(BODY.len() as u64),
            None,
        )
        .unwrap();
    let ask = offer(port, true, Some(BODY.len())).to_string();
    send(&pipe, &ask).await;
    // Questions and downloads are numbered together.
    let question = old + 1;
    let found = manager.question(question).unwrap().unfinished;
    assert!(found.is_none(), "nothing has arrived yet");
    drop(manager);

    // What is left of a download whose link no longer works.
    std::fs::create_dir_all(&files).unwrap();
    let mut part = BODY[..100_000].to_vec();
    part.resize(BODY.len(), 0);
    std::fs::write(files.join("old.zip.downriver"), part).unwrap();
    let checkpoint = json!({ "url": "http://old.test/", "total": BODY.len(), "etag": "gone", "last_modified": null,
                             "segments": [{ "start": 0, "end": BODY.len(), "pos": 100_000 }] });
    std::fs::write(files.join("old.zip.downriver.json"), checkpoint.to_string()).unwrap();
    let (manager, pipe) = start(dir.path(), "continue-again");
    manager
        .set_settings(Settings {
            ask_from_browser: true,
            ..manager.settings()
        })
        .unwrap();
    send(&pipe, &ask).await;
    let found = manager.question(question).unwrap().unfinished.unwrap();
    assert_eq!((found.id, found.downloaded), (old, 100_000));
    manager.answer_with(question, old).await.unwrap();
    assert!(manager.question(question).is_none());
    let mut changed = manager.subscribe();
    while manager.list()[0].item.safety.is_none() {
        assert_ne!(manager.list()[0].item.status, Status::Failed);
        changed.changed().await.unwrap();
    }
    assert_eq!(manager.list().len(), 1);
    assert_eq!(std::fs::read(files.join("old.zip")).unwrap(), BODY);
}

/// Serves the engine's test videos to requests that look like they come from the page.
async fn video_site() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(stream.read_u8().await?);
                }
                let head = String::from_utf8(head).unwrap().to_lowercase();
                let known = head.contains("origin: https://player.test\r")
                    && head.contains("referer: https://player.test/\r")
                    && head.contains("cookie: first=1");
                let name = head.split(' ').nth(1).unwrap().trim_start_matches('/');
                let media = concat!(env!("CARGO_MANIFEST_DIR"), "/../engine/tests/media");
                let body = std::fs::read(std::path::Path::new(media).join(name));
                let (status, body) = match body {
                    Ok(body) if known => ("200 OK", body),
                    _ => ("403 No", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(&[head.as_bytes(), &body].concat()).await?;
                stream.shutdown().await
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn saves_a_video_found_on_a_page() {
    let port = video_site().await;
    let dir = tempfile::tempdir().unwrap();
    let (manager, pipe) = start(dir.path(), "video");
    manager
        .set_settings(Settings {
            ask_from_browser: true,
            ..manager.settings()
        })
        .unwrap();
    let mut message = offer(port, true, None);
    message["type"] = "video".into();
    message["title"] = "Holiday: part 1.5".into();
    message["referrer"] = "https://player.test/".into();
    message["url"] = format!("http://127.0.0.1:{port}/missing.m3u8").into();
    assert_eq!(send(&pipe, &message.to_string()).await["ok"], false);
    message["url"] = format!("http://127.0.0.1:{port}/master.m3u8").into();
    let reply = send(&pipe, &message.to_string()).await;
    assert_eq!(reply["window"], true, "{reply}");

    let question = manager.question(1).unwrap();
    assert_eq!(question.category, Category::Video);
    assert_eq!(question.qualities.len(), 1);
    assert_eq!(question.qualities[0].quality.height, Some(108));
    assert!(question.qualities[0].size.unwrap() > 10_000);
    let answer = Answer {
        filename: "Part 1.5".into(),
        dir: dir.path().join("videos"),
        remember: None,
        when: When::Now,
        quality: Some(question.qualities[0].quality),
    };
    manager.answer(1, answer).unwrap();
    let mut changed = manager.subscribe();
    while manager.list()[0].item.safety.is_none() {
        assert_ne!(manager.list()[0].item.status, Status::Failed);
        changed.changed().await.unwrap();
    }
    let item = manager.list()[0].item.clone();
    assert_eq!(item.filename, "Part 1.5.mp4");
    let saved = std::fs::metadata(dir.path().join("videos/Part 1.5.mp4")).unwrap();
    assert_eq!(item.total, Some(saved.len()));
}
