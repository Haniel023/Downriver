//! Minimal command line front end for the engine.

use std::process::ExitCode;
use std::time::Duration;

use downriver_engine::{
    ConnectionState, Options, Outcome, Progress, Request, client, download,
    reqwest::header::HeaderMap,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [url, dest, rest @ ..] = args.as_slice() else {
        eprintln!("usage: downriver-fetch <url> <file> [connections] [sha256]");
        return ExitCode::from(2);
    };
    let Ok(url) = url.parse() else {
        eprintln!("not a valid URL: {url}");
        return ExitCode::from(2);
    };
    let mut options = Options::default();
    if let Some(n) = rest.first().and_then(|n| n.parse().ok()) {
        options.connections = n;
    }
    let request = Request {
        url,
        dest: dest.into(),
        headers: HeaderMap::new(),
        sha256: rest.get(1).cloned(),
    };

    let cancel = CancellationToken::new();
    let on_ctrl_c = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            on_ctrl_c.cancel();
        }
    });
    let (tx, rx) = watch::channel(Progress::default());
    tokio::spawn(async move {
        let mut last = rx.borrow().downloaded;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let p = rx.borrow().clone();
            let mb = |b: u64| b as f64 / 1e6;
            let total = p.total.map_or("?".into(), |t| format!("{:.1}", mb(t)));
            eprintln!(
                "{:.1} / {total} MB  {:.1} MB/s  {} connections",
                mb(p.downloaded),
                mb(p.downloaded.saturating_sub(last)),
                p.connections
                    .iter()
                    .filter(|c| c.state != ConnectionState::Finished)
                    .count()
            );
            last = p.downloaded;
        }
    });

    let result = match client(&options) {
        Ok(client) => download(&client, &request, &options, cancel, &tx).await,
        Err(e) => Err(e),
    };
    match result {
        Ok(Outcome::Completed(path)) => {
            println!("saved {}", path.display());
            ExitCode::SUCCESS
        }
        Ok(Outcome::Paused) => {
            println!("paused");
            ExitCode::from(3)
        }
        Err(e) => {
            eprintln!("failed: {e}");
            ExitCode::FAILURE
        }
    }
}
