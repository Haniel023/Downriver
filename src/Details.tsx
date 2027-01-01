import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";
import { api, type ConnectionState, type Download, scheduledFor, trouble } from "./api";
import { Channel, percent } from "./Channel";
import { Dialog } from "./Dialog";
import { bytes, duration, site } from "./format";
import { NewLinkDialog } from "./NewLinkDialog";
import { OpenDialog } from "./OpenDialog";
import { startText } from "./schedule";

const states: Record<ConnectionState, string> = {
  connecting: "Connecting",
  receiving: "Receiving data",
  retrying: "Trying again",
  finished: "Finished",
};

export function Details({ download: d }: { download: Download }) {
  const [dialog, setDialog] = useState<"cancel" | "open" | "link" | null>(null);
  const [error, setError] = useState("");
  const window = getCurrentWindow();
  const done = percent(d);
  const running = d.status === "downloading" || d.status === "queued";
  const finished = d.status === "completed";
  const start = scheduledFor(d);
  const heading = start === null ? headline(d, done) : "Scheduled";

  useEffect(() => {
    window.setTitle(`${heading}: ${d.filename}`);
  }, [heading, d.filename]);

  const run = (action: Promise<unknown>) => {
    setError("");
    action.catch((e) => setError(String(e)));
  };
  const open = () => run(api.openFile(d.id));

  return (
    <div className="item">
      <div>
        <h1 className="wrap">{d.filename}</h1>
        <p className="hint ellipsis" title={d.url}>
          From {site(d.url)}
        </p>
      </div>

      <div className={`headline ${d.status}`}>
        <strong>{heading}</strong>
        {d.status === "downloading" && !d.combining && <span>{bytes(d.speed)}/s</span>}
      </div>
      {!finished && <Channel download={d} />}
      {d.combining && <p className="hint">Everything has arrived. Making it into one video file.</p>}
      {d.status === "failed" && <p className="error">{d.error}</p>}
      {start !== null && <p className="hint">Starts {startText(start)}.</p>}
      {trouble(d) && <p className="hint">{trouble(d)}</p>}

      <dl>
        <dt>Size</dt>
        <dd>{totalText(d) ?? "Unknown"}</dd>
        {!finished && (
          <>
            <dt>Downloaded</dt>
            <dd>{bytes(d.downloaded)}</dd>
          </>
        )}
        {d.status === "downloading" && (
          <>
            <dt>Time left</dt>
            <dd>{d.total !== null && d.speed > 0 ? duration((d.total - d.downloaded) / d.speed) : "Unknown"}</dd>
          </>
        )}
        {!finished && (
          <>
            <dt>Can resume</dt>
            <dd>{d.resumable === null ? "Not known yet" : d.resumable ? "Yes" : "No, pausing starts over"}</dd>
          </>
        )}
        {finished && (
          <>
            <dt>Virus check</dt>
            <dd>{safetyText(d)}</dd>
          </>
        )}
        <dt>Saved in</dt>
        <dd className="wrap">{d.dir}</dd>
      </dl>

      {d.status === "downloading" && d.connections.length > 0 && (
        <div className="connections">
          <table>
            <thead>
              <tr>
                <th>Connection</th>
                <th>Downloaded</th>
                <th>Status</th>
              </tr>
            </thead>
            <tbody>
              {d.connections.map((c, i) => (
                <tr key={i} className={c.state}>
                  <td>{i + 1}</td>
                  <td>{bytes(c.downloaded)}</td>
                  <td>{states[c.state]}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <div className="buttons end">
        {finished ? (
          <>
            <button onClick={() => window.close()}>Close</button>
            <button onClick={() => run(api.showInFolder(d.id))}>Show in folder</button>
            <button className="primary" disabled={d.safety === null} onClick={() => (d.risk ? setDialog("open") : open())}>
              Open
            </button>
          </>
        ) : (
          <>
            <button onClick={() => setDialog("cancel")}>Cancel download</button>
            {(d.status === "failed" || d.status === "paused") && <button onClick={() => setDialog("link")}>New link</button>}
            {start !== null && <button onClick={() => run(api.resume(d.id))}>Start now</button>}
            {trouble(d) && <button onClick={() => run(api.resume(d.id))}>Try now</button>}
            {running ? (
              <button className="primary" onClick={() => run(api.pause(d.id))}>
                Pause
              </button>
            ) : (
              <button className="primary" onClick={() => run(api.resume(d.id))}>
                {d.status === "failed" ? "Try again" : "Resume"}
              </button>
            )}
          </>
        )}
      </div>

      {dialog === "open" && <OpenDialog download={d} onClose={() => setDialog(null)} onOpen={open} />}
      {dialog === "link" && <NewLinkDialog download={d} onClose={() => setDialog(null)} />}
      {dialog === "cancel" && (
        <Dialog title="Cancel this download?" onClose={() => setDialog(null)} onSubmit={() => run(api.remove(d.id))}>
          <p>The part already downloaded will be deleted.</p>
          <div className="buttons">
            <button type="button" autoFocus onClick={() => setDialog(null)}>
              Keep downloading
            </button>
            <button className="danger">Cancel download</button>
          </div>
        </Dialog>
      )}
    </div>
  );
}

function headline(d: Download, done: number | undefined): string {
  switch (d.status) {
    case "queued":
      return "Waiting";
    case "paused":
      return done === undefined ? "Paused" : `Paused at ${done}%`;
    case "failed":
      return "Failed";
    case "completed":
      return "Finished";
    case "downloading":
      if (d.combining) return "Combining";
      return done === undefined ? "Downloading" : `${done}%`;
  }
}

/** Videos don't say how large they are, so theirs is an estimate until they finish. */
export function totalText(d: Download): string | null {
  if (d.total === null) return null;
  return d.quality && d.status !== "completed" ? `about ${bytes(d.total)}` : bytes(d.total);
}

export function safetyText(d: Download): string {
  if (d.safety === null) return "Checking for threats…";
  return d.safety === "noThreats" ? "No threats found" : "Not checked";
}
