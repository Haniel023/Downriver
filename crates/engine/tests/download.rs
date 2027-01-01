//! End-to-end tests against a deliberately badly behaved local server.

use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use downriver_engine::reqwest::header::HeaderMap;
use downriver_engine::{
    Error, Limiter, Options, Outcome, Progress, Request, client, download, relink,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const MB: usize = 1 << 20;
const CHUNK: usize = 16 * 1024;

struct Server {
    data: Mutex<Arc<Vec<u8>>>,
    etag: Mutex<Option<String>>,
    ranges: bool,
    send_length: bool,
    /// Pause between 16 KB chunks.
    delay: Duration,
    /// Extra pause for requests that start in the first MB.
    slow_start: Duration,
    /// Drop each connection after this many body bytes.
    cut_after: usize,
    max_connections: usize,
    require_cookie: Option<&'static str>,
    open: AtomicUsize,
    peak: AtomicUsize,
    requests: AtomicUsize,
    sent: AtomicU64,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            data: Mutex::new(Arc::new(random(8 * MB, 1))),
            etag: Mutex::new(Some("\"v1\"".into())),
            ranges: true,
            send_length: true,
            delay: Duration::ZERO,
            slow_start: Duration::ZERO,
            cut_after: usize::MAX,
            max_connections: usize::MAX,
            require_cookie: None,
            open: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            requests: AtomicUsize::new(0),
            sent: AtomicU64::new(0),
        }
    }
}

fn random(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 32) as u8
        })
        .collect()
}

impl Server {
    async fn start(self) -> (Arc<Self>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
        let server = Arc::new(self);
        let s = server.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let s = s.clone();
                tokio::spawn(async move {
                    let open = s.open.fetch_add(1, SeqCst) + 1;
                    s.peak.fetch_max(open, SeqCst);
                    let _ = s.serve(stream, open).await;
                    s.open.fetch_sub(1, SeqCst);
                });
            }
        });
        (server, url)
    }

    async fn serve(&self, mut stream: TcpStream, open: usize) -> std::io::Result<()> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await?);
        }
        self.requests.fetch_add(1, SeqCst);
        let head = String::from_utf8_lossy(&head).into_owned();
        let find = |name: &str| {
            head.lines()
                .filter_map(|l| l.split_once(": "))
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.to_string())
        };
        let refuse = |status: &str| {
            format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        };
        if head.starts_with("GET /missing") {
            return stream.write_all(refuse("404 Not Found").as_bytes()).await;
        }
        if open > self.max_connections {
            return stream.write_all(refuse("503 Busy").as_bytes()).await;
        }
        if self
            .require_cookie
            .is_some_and(|c| find("cookie").as_deref() != Some(c))
        {
            return stream
                .write_all(refuse("401 Unauthorized").as_bytes())
                .await;
        }

        let data = self.data.lock().unwrap().clone();
        let etag = self.etag.lock().unwrap().clone();
        let fresh = find("if-range").is_none_or(|v| Some(v) == etag);
        let range = find("range").filter(|_| self.ranges && fresh).map(|r| {
            let (a, b) = r.trim_start_matches("bytes=").split_once('-').unwrap();
            (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap() + 1)
        });
        let mut reply = String::new();
        let (from, to) = match range {
            Some((from, _)) if from >= data.len() => {
                let r = refuse("416 Range Not Satisfiable");
                return stream.write_all(r.as_bytes()).await;
            }
            Some((from, to)) => {
                let to = to.min(data.len());
                reply += "HTTP/1.1 206 Partial Content\r\n";
                reply += &format!("Content-Range: bytes {from}-{}/{}\r\n", to - 1, data.len());
                (from, to)
            }
            None => {
                reply += "HTTP/1.1 200 OK\r\n";
                (0, data.len())
            }
        };
        if self.send_length {
            reply += &format!("Content-Length: {}\r\n", to - from);
        }
        if let Some(etag) = etag {
            reply += &format!("ETag: {etag}\r\n");
        }
        stream
            .write_all((reply + "Connection: close\r\n\r\n").as_bytes())
            .await?;
        let mut body = 0;
        for chunk in data[from..to].chunks(CHUNK) {
            let pause = self.delay
                + if from < MB {
                    self.slow_start
                } else {
                    Duration::ZERO
                };
            if !pause.is_zero() {
                tokio::time::sleep(pause).await;
            }
            stream.write_all(chunk).await?;
            self.sent.fetch_add(chunk.len() as u64, SeqCst);
            body += chunk.len();
            if body >= self.cut_after {
                return Ok(());
            }
        }
        stream.shutdown().await
    }

    fn data(&self) -> Arc<Vec<u8>> {
        self.data.lock().unwrap().clone()
    }
}

fn options() -> Options {
    Options {
        min_segment: 256 * 1024,
        retry_base: Duration::from_millis(10),
        checkpoint_every: Duration::from_millis(50),
        ..Default::default()
    }
}

fn request(url: &str, dest: &Path) -> Request {
    Request {
        url: url.parse().unwrap(),
        dest: dest.into(),
        headers: HeaderMap::new(),
        sha256: None,
    }
}

async fn fetch(
    request: &Request,
    options: &Options,
    cancel: CancellationToken,
) -> Result<Outcome, Error> {
    let (tx, _rx) = watch::channel(Progress::default());
    let c = client(options).unwrap();
    tokio::time::timeout(
        Duration::from_secs(60),
        download(&c, request, options, cancel, &tx),
    )
    .await
    .expect("download hung")
}

/// Starts a download and pauses it once some, but not all, of the file has arrived.
async fn fetch_part(request: &Request, options: &Options) -> u64 {
    let (tx, mut rx) = watch::channel(Progress::default());
    let cancel = CancellationToken::new();
    let c = client(options).unwrap();
    let pause = async {
        rx.wait_for(|p| p.downloaded > 2 * MB as u64).await.unwrap();
        cancel.cancel();
    };
    let (outcome, ()) = tokio::join!(download(&c, request, options, cancel.clone(), &tx), pause);
    assert_eq!(outcome.unwrap(), Outcome::Paused);
    let got = tx.borrow().downloaded;
    assert!(
        got < tx.borrow().total.unwrap(),
        "finished before the pause"
    );
    got
}

fn assert_only_file(dest: &Path, expected: &[u8]) {
    assert!(std::fs::read(dest).unwrap() == expected, "content differs");
    let count = std::fs::read_dir(dest.parent().unwrap()).unwrap().count();
    assert_eq!(count, 1, "leftover files");
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_in_segments() {
    let (server, url) = Server {
        delay: Duration::from_millis(1),
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let outcome = fetch(&request(&url, &dest), &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(outcome, Outcome::Completed(dest.clone()));
    assert_only_file(&dest, &server.data());
    #[cfg(windows)]
    assert!(
        std::fs::read_to_string(dir.path().join("file.bin:Zone.Identifier"))
            .unwrap()
            .contains("ZoneId=3")
    );
    assert!(
        server.peak.load(SeqCst) >= 6,
        "used {} connections",
        server.peak.load(SeqCst)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_connections_take_over_slow_segments() {
    let (server, url) = Server {
        slow_start: Duration::from_millis(40),
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    fetch(&request(&url, &dest), &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_only_file(&dest, &server.data());
    // One probe and eight segments, plus the takeovers.
    assert!(server.requests.load(SeqCst) > 9);
}

#[tokio::test(flavor = "multi_thread")]
async fn works_without_range_support() {
    for send_length in [true, false] {
        let (server, url) = Server {
            ranges: false,
            send_length,
            ..Default::default()
        }
        .start()
        .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("file.bin");
        fetch(&request(&url, &dest), &options(), CancellationToken::new())
            .await
            .unwrap();
        assert_only_file(&dest, &server.data());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn truncated_download_is_never_reported_complete() {
    let (_server, url) = Server {
        ranges: false,
        cut_after: MB,
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let options = Options {
        max_retries: 2,
        ..options()
    };
    assert!(
        fetch(&request(&url, &dest), &options, CancellationToken::new())
            .await
            .is_err()
    );
    assert!(!dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn survives_dropped_connections() {
    let (server, url) = Server {
        cut_after: 100_000,
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    fetch(&request(&url, &dest), &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_only_file(&dest, &server.data());
}

#[tokio::test(flavor = "multi_thread")]
async fn respects_server_connection_limit() {
    let slow = Duration::from_millis(1);
    let (server, url) = Server {
        max_connections: 2,
        delay: slow,
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    fetch(&request(&url, &dest), &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_only_file(&dest, &server.data());
}

#[tokio::test(flavor = "multi_thread")]
async fn resumes_after_pause_without_refetching() {
    let (server, url) = Server {
        delay: Duration::from_millis(5),
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let request = request(&url, &dest);
    let got = fetch_part(&request, &options()).await;
    assert!(!dest.exists(), "partial file must not use the final name");

    // Let the old connections drain before counting.
    while server.open.load(SeqCst) > 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let before = server.sent.load(SeqCst);
    fetch(&request, &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_only_file(&dest, &server.data());
    let refetched = server.sent.load(SeqCst) - before;
    let needed = server.data().len() as u64 - got;
    assert!(
        refetched < needed + 2 * MB as u64,
        "sent {refetched}, needed {needed}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn restarts_if_the_file_changed_while_paused() {
    let (server, url) = Server {
        delay: Duration::from_millis(5),
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let request = request(&url, &dest);
    fetch_part(&request, &options()).await;
    *server.data.lock().unwrap() = Arc::new(random(8 * MB, 2));
    *server.etag.lock().unwrap() = Some("\"v2\"".into());
    fetch(&request, &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_only_file(&dest, &server.data());
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_to_mix_versions_if_the_file_changes_midway() {
    // Cutting connections forces new requests after the change.
    let (server, url) = Server {
        delay: Duration::from_millis(10),
        cut_after: 200_000,
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let request = request(&url, &dest);
    let options = options();
    let change = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        *server.data.lock().unwrap() = Arc::new(random(8 * MB, 2));
        *server.etag.lock().unwrap() = Some("\"v2\"".into());
    };
    let (result, ()) = tokio::join!(fetch(&request, &options, CancellationToken::new()), change);
    assert!(matches!(result, Err(Error::RemoteChanged)), "{result:?}");
    assert!(!dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn damaged_checkpoint_starts_over() {
    let (server, url) = Server {
        delay: Duration::from_millis(5),
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let request = request(&url, &dest);
    fetch_part(&request, &options()).await;
    let path = dir.path().join("file.bin.downriver.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["segments"].as_array_mut().unwrap().remove(1); // leaves a hole
    std::fs::write(&path, saved.to_string()).unwrap();
    fetch(&request, &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_only_file(&dest, &server.data());
}

#[tokio::test(flavor = "multi_thread")]
async fn never_overwrites_an_existing_file() {
    let (server, url) = Server::default().start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    std::fs::write(&dest, "mine").unwrap();
    let outcome = fetch(&request(&url, &dest), &options(), CancellationToken::new())
        .await
        .unwrap();
    let other = dir.path().join("file (1).bin");
    assert_eq!(outcome, Outcome::Completed(other.clone()));
    assert_eq!(std::fs::read(&dest).unwrap(), b"mine");
    assert!(std::fs::read(&other).unwrap() == *server.data());
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_the_checksum() {
    let empty = Server {
        data: Mutex::new(Arc::new(Vec::new())),
        ..Default::default()
    };
    let (_server, url) = empty.start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let mut request = request(&url, &dest);
    request.sha256 = Some("00".into());
    let result = fetch(&request, &options(), CancellationToken::new()).await;
    assert!(
        matches!(result, Err(Error::ChecksumMismatch { .. })),
        "{result:?}"
    );
    assert!(!dest.exists());
    // SHA-256 of no data; this also covers empty files.
    request.sha256 =
        Some("E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855".into());
    fetch(&request, &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_only_file(&dest, &[]);
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_missing_files_without_retrying() {
    let (server, url) = Server::default().start().await;
    let dir = tempfile::tempdir().unwrap();
    let request = request(&url.replace("file.bin", "missing"), &dir.path().join("x"));
    let result = fetch(&request, &options(), CancellationToken::new()).await;
    assert!(
        matches!(result, Err(Error::Status { status: 404, .. })),
        "{result:?}"
    );
    assert_eq!(server.requests.load(SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn sends_browser_cookies_on_every_request() {
    let (server, url) = Server {
        require_cookie: Some("session=abc"),
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let mut request = request(&url, &dest);
    request
        .headers
        .insert("cookie", "session=abc".parse().unwrap());
    fetch(&request, &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_only_file(&dest, &server.data());
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_a_second_download_to_the_same_file() {
    let (_server, url) = Server {
        delay: Duration::from_millis(5),
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let request = request(&url, &dir.path().join("file.bin"));
    let options = options();
    let second = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        fetch(&request, &options, CancellationToken::new()).await
    };
    let (first, second) = tokio::join!(fetch(&request, &options, CancellationToken::new()), second);
    assert!(first.is_ok(), "{first:?}");
    assert!(matches!(second, Err(Error::Busy)), "{second:?}");
}

/// Kills the real program repeatedly, as a crash would, and resumes each time.
#[tokio::test(flavor = "multi_thread")]
async fn recovers_from_being_killed() {
    let data = Mutex::new(Arc::new(random(32 * MB, 3)));
    let (server, url) = Server {
        data,
        delay: Duration::from_millis(15),
        ..Default::default()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let mut kills = 0;
    loop {
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_downriver-fetch"))
            .arg(&url)
            .arg(&dest)
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        // The program saves every 2 seconds, so each run makes lasting progress.
        match tokio::time::timeout(Duration::from_millis(2300), child.wait()).await {
            Ok(status) => {
                assert!(status.unwrap().success());
                break;
            }
            Err(_) => {
                child.kill().await.unwrap();
                kills += 1;
                assert!(kills < 15, "no progress between kills");
            }
        }
    }
    assert!(kills >= 1, "finished before it could be killed");
    assert_only_file(&dest, &server.data());
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_share_the_speed_limit() {
    let limiter = Arc::new(Limiter::default());
    let rate = 4 * MB as u64;
    limiter.set(Some(rate));
    let options = Options {
        limiter: limiter.clone(),
        ..options()
    };
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = Server::default().start().await;
    let (single, single_url) = Server {
        ranges: false,
        data: Mutex::new(Arc::new(random(4 * MB, 2))),
        ..Default::default()
    }
    .start()
    .await;
    let (a, b) = (dir.path().join("a/a.bin"), dir.path().join("b/b.bin"));
    for file in [&a, &b] {
        std::fs::create_dir(file.parent().unwrap()).unwrap();
    }
    let began = Instant::now();
    let (first, second) = (request(&url, &a), request(&single_url, &b));
    let (x, y) = tokio::join!(
        fetch(&first, &options, CancellationToken::new()),
        fetch(&second, &options, CancellationToken::new()),
    );
    x.unwrap();
    y.unwrap();
    assert_only_file(&a, &server.data());
    assert_only_file(&b, &single.data());
    // 12 MB at 4 MB/s.
    let took = began.elapsed().as_secs_f64();
    assert!((2.7..4.5).contains(&took), "took {took} seconds");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_speed_limit_never_delays_pausing_or_lifting_it() {
    let (server, url) = Server::default().start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let request = request(&url, &dest);
    let options = Options {
        limiter: Arc::default(),
        ..options()
    };
    options.limiter.set(Some(1000));
    let after = |ms| tokio::time::sleep(Duration::from_millis(ms));

    let cancel = CancellationToken::new();
    let began = Instant::now();
    let (outcome, ()) = tokio::join!(fetch(&request, &options, cancel.clone()), async {
        after(300).await;
        cancel.cancel();
    });
    assert_eq!(outcome.unwrap(), Outcome::Paused);
    assert!(began.elapsed() < Duration::from_secs(2));

    let (outcome, ()) = tokio::join!(fetch(&request, &options, CancellationToken::new()), async {
        after(300).await;
        options.limiter.set(None);
    });
    outcome.unwrap();
    assert!(began.elapsed() < Duration::from_secs(4));
    assert_only_file(&dest, &server.data());
}

#[tokio::test(flavor = "multi_thread")]
async fn continues_from_a_new_link() {
    let slow = || Server {
        delay: Duration::from_millis(2),
        ..Default::default()
    };
    let (_, old) = slow().start().await;
    let (same, same_url) = Server {
        // Another server of the same site often has its own idea of the version.
        etag: Mutex::new(Some("\"other\"".into())),
        ..slow()
    }
    .start()
    .await;
    let (_, changed_url) = Server {
        data: Mutex::new(Arc::new(random(8 * MB, 9))),
        ..slow()
    }
    .start()
    .await;
    let (_, longer_url) = Server {
        data: Mutex::new(Arc::new(random(9 * MB, 1))),
        ..slow()
    }
    .start()
    .await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let c = client(&options()).unwrap();
    let before = fetch_part(&request(&old, &dest), &options()).await;
    for url in [&changed_url, &longer_url] {
        let result = relink(&c, &request(url, &dest)).await;
        assert!(matches!(result, Err(Error::DifferentFile)), "{result:?}");
    }
    let new = request(&same_url, &dest);
    relink(&c, &new).await.unwrap();
    same.sent.store(0, SeqCst);
    fetch(&new, &options(), CancellationToken::new())
        .await
        .unwrap();
    assert_only_file(&dest, &same.data());
    // Only the rest was fetched, apart from a little overlap between connections.
    let rest = 8 * MB as u64 - before;
    let sent = same.sent.load(SeqCst);
    assert!(sent < rest + MB as u64, "{sent} sent for {rest}");
}
