use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use downriver_manager::{Manager, Settings, Status, View, When};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SIZE: usize = 6 << 20;

fn data() -> Vec<u8> {
    (0..SIZE).map(|i| ((i / 7) ^ (i / 1021)) as u8).collect()
}

/// Serves the same bytes for every path, taking about `ms` per 16 KB. `/missing` is a 404, and
/// `/flaky` is unavailable the first seven times.
async fn serve(ms: u64) -> String {
    async fn reply(mut stream: TcpStream, ms: u64, asked: &AtomicUsize) -> std::io::Result<()> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await?);
        }
        let head = String::from_utf8(head).unwrap().to_lowercase();
        if head.starts_with("get /missing") {
            return stream
                .write_all(b"HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        }
        if head.starts_with("get /flaky") && asked.fetch_add(1, SeqCst) < 7 {
            return stream
                .write_all(b"HTTP/1.1 503 No\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        }
        let range = head
            .lines()
            .find_map(|l| l.strip_prefix("range: bytes="))
            .unwrap();
        let (a, b) = range.split_once('-').unwrap();
        let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
        let head = format!(
            "HTTP/1.1 206 OK\r\nETag: \"1\"\r\nContent-Range: bytes {a}-{b}/{SIZE}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            b - a + 1
        );
        stream.write_all(head.as_bytes()).await?;
        for chunk in data()[a..=b].chunks(16 * 1024) {
            if ms > 0 {
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            stream.write_all(chunk).await?;
        }
        stream.shutdown().await
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let asked = asked.clone();
            tokio::spawn(async move { reply(stream, ms, &asked).await });
        }
    });
    base
}

fn open(dir: &Path) -> Arc<Manager> {
    let m = Manager::open(&dir.join("data"), dir.join("files")).unwrap();
    m.set_settings(Settings {
        sort_by_type: false,
        ..m.settings()
    })
    .unwrap();
    m
}

fn find(m: &Manager, id: u64) -> View {
    m.list().into_iter().find(|v| v.item.id == id).unwrap()
}

async fn until(m: &Manager, what: &str, test: impl Fn(&[View]) -> bool) {
    let mut changed = m.subscribe();
    let wait = async {
        while !test(&m.list()) {
            changed.changed().await.unwrap();
        }
    };
    if tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .is_err()
    {
        panic!("timed out waiting until {what}: {:#?}", m.list());
    }
}

async fn until_status(m: &Manager, id: u64, status: Status) {
    until(m, &format!("{id} is {status:?}"), |l| {
        l.iter().any(|v| v.item.id == id && v.item.status == status)
    })
    .await;
}

/// Finished and checked.
async fn until_done(m: &Manager, id: u64) {
    let done =
        |v: &View| v.item.id == id && v.item.status == Status::Completed && v.item.safety.is_some();
    until(m, &format!("{id} is done"), |l| l.iter().any(done)).await;
}

async fn until_moving(m: &Manager, id: u64) {
    until(m, "data arrives", |l| {
        l.iter()
            .any(|v| v.item.id == id && v.item.downloaded > 500_000)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_and_remembers() {
    let base = serve(0).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let info = m.inspect(&format!("{base}/a%20b.bin")).await.unwrap();
    assert_eq!(
        (info.filename.as_str(), info.total, info.resumable),
        ("a b.bin", Some(SIZE as u64), true)
    );
    let id = m
        .add(
            &format!("{base}/a%20b.bin"),
            &info.filename,
            None,
            info.total,
            None,
        )
        .unwrap();
    until_done(&m, id).await;
    assert!(std::fs::read(m.finished_file(id).unwrap()).unwrap() == data());

    let again = open(dir.path());
    let view = find(&again, id);
    assert_eq!(
        (view.item.status, view.item.downloaded),
        (Status::Completed, SIZE as u64)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn limits_downloads_at_once() {
    let base = serve(5).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    m.set_settings(Settings {
        max_active: 2,
        ..m.settings()
    })
    .unwrap();
    for n in 0..5 {
        m.add(
            &format!("{base}/{n}"),
            &format!("{n}.bin"),
            None,
            None,
            None,
        )
        .unwrap();
    }
    let mut changed = m.subscribe();
    let mut peak = 0;
    loop {
        let list = m.list();
        peak = peak.max(
            list.iter()
                .filter(|v| v.item.status == Status::Downloading)
                .count(),
        );
        if list.iter().all(|v| v.item.status == Status::Completed) {
            break;
        }
        tokio::time::timeout(Duration::from_secs(20), changed.changed())
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(peak, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn survives_rapid_pausing_and_resuming() {
    let base = serve(5).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let id = m
        .add(&format!("{base}/x"), "x.bin", None, None, None)
        .unwrap();
    until_moving(&m, id).await;
    for _ in 0..20 {
        m.pause(id).unwrap();
        m.resume(id).unwrap();
        tokio::time::sleep(Duration::from_millis(7)).await;
    }
    until_done(&m, id).await;
    assert!(std::fs::read(m.finished_file(id).unwrap()).unwrap() == data());
    assert_eq!(
        std::fs::read_dir(dir.path().join("files")).unwrap().count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn continues_after_closing_the_app() {
    let base = serve(10).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let id = m
        .add(&format!("{base}/x"), "x.bin", None, None, None)
        .unwrap();
    until_moving(&m, id).await;
    m.shutdown().await;
    let before = find(&m, id).item.downloaded;

    // An update that couldn't be installed leaves the app open and working.
    assert_eq!(find(&m, id).item.status, Status::Queued);
    m.reopen().unwrap();
    until_moving(&m, id).await;
    m.shutdown().await;
    let before = before.max(find(&m, id).item.downloaded);

    let m = Manager::open(&dir.path().join("data"), dir.path().into()).unwrap();
    let view = find(&m, id);
    assert_eq!(
        (view.item.status, view.item.downloaded),
        (Status::Queued, before)
    );
    keep_starting(&m);
    until_done(&m, id).await;
    assert!(std::fs::read(m.finished_file(id).unwrap()).unwrap() == data());
}

/// What the app does in the background.
fn keep_starting(m: &Arc<Manager>) {
    let m = m.clone();
    tokio::spawn(async move { m.start().await });
}

#[tokio::test(flavor = "multi_thread")]
async fn stays_paused_if_asked_to() {
    let base = serve(10).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let add = |name: &str| m.add(&format!("{base}/x"), name, None, None, None).unwrap();
    let (paused, running) = (add("a.bin"), add("b.bin"));
    m.pause(paused).unwrap();
    m.shutdown().await;
    let statuses = |m: &Manager| [paused, running].map(|id| find(m, id).item.status);
    let again = Manager::open(&dir.path().join("data"), dir.path().into()).unwrap();
    assert_eq!(statuses(&again), [Status::Paused, Status::Queued]);
    again
        .set_settings(Settings {
            continue_downloads: false,
            ..again.settings()
        })
        .unwrap();
    let again = Manager::open(&dir.path().join("data"), dir.path().into()).unwrap();
    assert_eq!(statuses(&again), [Status::Paused, Status::Paused]);
}

#[tokio::test(flavor = "multi_thread")]
async fn recovers_by_itself() {
    let base = serve(0).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    m.set_settings(Settings {
        max_active: 1,
        ..m.settings()
    })
    .unwrap();
    keep_starting(&m);
    let id = m
        .add(&format!("{base}/flaky"), "x.bin", None, None, None)
        .unwrap();
    let other = m
        .add(&format!("{base}/y"), "y.bin", None, None, None)
        .unwrap();
    until(&m, "it waits", |l| {
        l[0].item.status == Status::Queued && l[0].item.error.is_some()
    })
    .await;
    // Others get their turn meanwhile.
    until_done(&m, other).await;
    assert_eq!(find(&m, id).item.status, Status::Queued);
    until_done(&m, id).await;
    assert_eq!(find(&m, id).item.error, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduled_downloads_wait_run_and_stop() {
    let base = serve(10).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let hours = |from: u16, until: u16| {
        m.set_settings(Settings {
            schedule_from: from,
            schedule_until: Some(until),
            ..m.settings()
        })
    };
    // A minute that is over or still ahead in every time zone.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let minute = 3 * 60 + (now.as_secs() / 60 % 60 + 7) as u16 % 60;
    hours(minute, minute + 1).unwrap();
    assert!(hours(minute, minute).is_err());
    assert!(hours(minute, 24 * 60).is_err());

    let url = format!("{base}/x");
    let id = m
        .add_for(When::Scheduled, &url, "x.bin", None, None, None)
        .unwrap();
    let other = m
        .add_for(When::Scheduled, &url, "y.bin", None, None, None)
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let waiting = |id| {
        let item = find(&m, id).item;
        item.status == Status::Queued && item.start_at == m.next_start()
    };
    assert!(waiting(id) && waiting(other));

    // One can go ahead.
    m.resume(other).unwrap();
    until_moving(&m, other).await;
    assert!(waiting(id));

    // Every minute but that one.
    hours(minute + 1, minute).unwrap();
    until(&m, "both run", |l| {
        l.iter().all(|v| v.item.downloaded > 500_000)
    })
    .await;
    assert_eq!(m.next_start(), None);
    hours(minute, minute + 1).unwrap();
    assert!(waiting(id));
    until_done(&m, other).await;
    assert!(waiting(id));

    // It waits across a restart too, whatever the setting for the others.
    m.set_settings(Settings {
        continue_downloads: false,
        ..m.settings()
    })
    .unwrap();
    m.shutdown().await;
    let m = Manager::open(&dir.path().join("data"), dir.path().into()).unwrap();
    assert_eq!(find(&m, id).item.status, Status::Queued);
    assert!(find(&m, id).item.start_at.is_some());
    m.resume(id).unwrap();
    until_done(&m, id).await;
    assert!(std::fs::read(m.finished_file(id).unwrap()).unwrap() == data());
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_deletes_only_unfinished_data() {
    let base = serve(5).await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    let m = open(dir.path());
    let id = m
        .add(&format!("{base}/x"), "x.bin", None, None, None)
        .unwrap();
    until_moving(&m, id).await;
    m.remove(id).await.unwrap();
    assert!(m.list().is_empty());
    assert_eq!(std::fs::read_dir(&files).unwrap().count(), 0);

    let id = m
        .add(&format!("{base}/x"), "x.bin", None, None, None)
        .unwrap();
    until_done(&m, id).await;
    m.remove(id).await.unwrap();
    assert!(files.join("x.bin").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn same_name_gets_a_number() {
    let base = serve(1).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let a = m
        .add(&format!("{base}/1"), "../same.bin", None, None, None)
        .unwrap();
    let b = m
        .add(&format!("{base}/2"), "SAME.bin", None, None, None)
        .unwrap();
    assert_eq!(find(&m, a).item.filename, "same.bin");
    assert_eq!(find(&m, b).item.filename, "SAME (1).bin");
    until_done(&m, a).await;
    until_done(&m, b).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn explains_failures() {
    let base = serve(0).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    assert!(
        m.inspect("file:///C:/Windows/win.ini")
            .await
            .unwrap_err()
            .contains("http")
    );
    assert!(m.add("not a link", "x", None, None, None).is_err());
    let id = m
        .add(&format!("{base}/missing"), "x.bin", None, None, None)
        .unwrap();
    until_status(&m, id, Status::Failed).await;
    assert!(find(&m, id).item.error.unwrap().contains("404"));
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_a_damaged_list() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("downloads.json"), "{oops").unwrap();
    assert!(open(dir.path()).list().is_empty());
    assert_eq!(
        std::fs::read_to_string(data.join("downloads.damaged.json")).unwrap(),
        "{oops"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_settings_saved_by_the_first_version() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let old = r#"{"nextId":4,"settings":{"downloadDir":"C:/x","connections":5,"maxActive":2},"items":[]}"#;
    std::fs::write(data.join("downloads.json"), old).unwrap();
    let settings = open(dir.path()).settings();
    assert_eq!((settings.connections, settings.close_to_tray), (5, true));
}

#[tokio::test(flavor = "multi_thread")]
async fn replaces_a_link_and_clears_what_is_finished() {
    let base = serve(5).await;
    let dir = tempfile::tempdir().unwrap();
    let m = open(dir.path());
    let id = m
        .add(&format!("{base}/x"), "x.bin", None, None, None)
        .unwrap();
    until_moving(&m, id).await;
    // A bad link changes nothing except that the download stops.
    assert!(m.replace_link(id, "ftp://x/").await.is_err());
    assert!(
        m.replace_link(id, &format!("{base}/missing"))
            .await
            .is_err()
    );
    let item = find(&m, id).item;
    assert_eq!(item.status, Status::Paused);
    assert!(item.url.ends_with("/x") && item.downloaded > 500_000);

    m.replace_link(id, &format!("{base}/new")).await.unwrap();
    until_done(&m, id).await;
    assert!(find(&m, id).item.url.ends_with("/new"));
    assert!(m.replace_link(id, &format!("{base}/x")).await.is_err());
    let file = m.finished_file(id).unwrap();
    assert!(std::fs::read(&file).unwrap() == data());

    let other = m
        .add_for(When::Later, &format!("{base}/y"), "y.bin", None, None, None)
        .unwrap();
    m.clear_finished().unwrap();
    assert_eq!(m.list().len(), 1);
    assert_eq!(m.list()[0].item.id, other);
    assert!(file.exists());
}
