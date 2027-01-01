import { useCallback, useEffect, useRef, useState } from "react";
import { AddDialog } from "./AddDialog";
import { api, type Download, type Settings } from "./api";
import "./App.css";
import { Dialog } from "./Dialog";
import { ExtensionDialog } from "./ExtensionDialog";
import { bytes, site } from "./format";
import { NewLinkDialog } from "./NewLinkDialog";
import { OpenDialog } from "./OpenDialog";
import { Row } from "./Row";
import { linksIn } from "./SeveralLinks";
import { SettingsDialog } from "./SettingsDialog";
import { UpdateDialog } from "./UpdateDialog";

type Filter = "all" | "unfinished" | "finished";
type Open =
  | { dialog: "add"; text: string; schedule: boolean }
  | { dialog: "settings" }
  | { dialog: "extension" }
  | { dialog: "clear" }
  | { dialog: "update"; version: string }
  | { dialog: "remove" | "open" | "link"; download: Download }
  | null;

const filters: { id: Filter; label: string; empty: string }[] = [
  { id: "all", label: "All", empty: "" },
  { id: "unfinished", label: "Unfinished", empty: "Everything has finished." },
  { id: "finished", label: "Finished", empty: "Nothing has finished yet." },
];

export default function App() {
  const [downloads, setDownloads] = useState<Download[] | null>(null);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [filter, setFilter] = useState<Filter>("all");
  const [open, setOpen] = useState<Open>(null);
  const [connected, setConnected] = useState(true);
  const [newVersion, setNewVersion] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [search, setSearch] = useState("");
  const searchField = useRef<HTMLInputElement>(null);

  const run = useCallback((action: Promise<unknown>) => {
    setError("");
    action.catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    // Listen before the first read, so no change can fall between the two.
    const listening = api.onChange(setDownloads);
    run(
      listening.then(async () => {
        setDownloads(await api.list());
        setSettings(await api.settings());
        setConnected((await api.extensionStatus()).connected);
      }),
    );
    return () => void listening.then((stop) => stop());
  }, [run]);

  useEffect(() => {
    // The tray menu and the windows of downloads can change them too.
    const listening = api.onSettings(setSettings);
    return () => void listening.then((stop) => stop());
  }, []);

  useEffect(() => {
    const listening = api.onUpdateOffer(setNewVersion);
    run(listening.then(async () => setNewVersion(await api.updateOffer())));
    return () => void listening.then((stop) => stop());
  }, [run]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (open || !e.ctrlKey || e.key.toLowerCase() !== "f") return;
      e.preventDefault();
      searchField.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);

  // Pasting links anywhere in the window starts a download.
  useEffect(() => {
    if (open || !settings) return;
    const onPaste = (e: ClipboardEvent) => {
      const links = linksIn(e.clipboardData?.getData("text") ?? "");
      if (e.target === searchField.current || links.length === 0) return;
      e.preventDefault();
      setOpen({ dialog: "add", text: links.join("\n"), schedule: false });
    };
    window.addEventListener("paste", onPaste);
    return () => window.removeEventListener("paste", onPaste);
  }, [open, settings]);

  if (!downloads || !settings) return error ? <p className="notice error">{error}</p> : null;

  const inFilter = (d: Download, f: Filter) => f === "all" || (d.status === "completed") === (f === "finished");
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const matches = (d: Download) => {
    const text = `${d.filename} ${site(d.url)}`.toLowerCase();
    return words.every((w) => text.includes(w));
  };
  const shown = downloads.filter((d) => inFilter(d, filter) && matches(d)).reverse();
  const finished = downloads.filter((d) => d.status === "completed" && d.safety !== null);
  const active = downloads.filter((d) => d.status === "downloading" || d.status === "queued");
  const stopped = downloads.filter((d) => d.status === "paused" || d.status === "failed");
  const speed = downloads.reduce((sum, d) => sum + d.speed, 0);
  const close = () => setOpen(null);

  function closeExtension() {
    close();
    run(api.extensionStatus().then((s) => setConnected(s.connected)));
  }

  function declineTip(current: Settings) {
    const next = { ...current, extensionTip: false };
    run(api.setSettings(next).then(() => setSettings(next)));
  }

  function openFile(d: Download) {
    if (d.risk) setOpen({ dialog: "open", download: d });
    else run(api.openFile(d.id));
  }

  function newLink(download: Download) {
    setOpen({ dialog: "link", download });
  }

  function remove(d: Download) {
    if (d.status === "completed") run(api.remove(d.id));
    else setOpen({ dialog: "remove", download: d });
  }

  return (
    <>
      <header>
        <button className="primary" onClick={() => setOpen({ dialog: "add", text: "", schedule: false })}>
          Add download
        </button>
        <button onClick={() => setOpen({ dialog: "add", text: "", schedule: true })}>Schedule download</button>
        <button disabled={active.length === 0} onClick={() => run(api.pauseAll())}>
          Pause all
        </button>
        <button disabled={stopped.length === 0} onClick={() => run(api.resumeAll())}>
          Resume all
        </button>
        <button className="last" onClick={() => setOpen({ dialog: "settings" })}>
          Settings
        </button>
      </header>

      {error && (
        <div className="notice error" role="alert">
          <span>{error}</span>
          <button onClick={() => setError("")}>Dismiss</button>
        </div>
      )}

      {newVersion && (
        <div className="notice">
          <span>Downriver {newVersion} is available.</span>
          <div className="buttons">
            <button onClick={() => setOpen({ dialog: "update", version: newVersion })}>Update</button>
            <button onClick={() => run(api.declineUpdate())}>Not now</button>
          </div>
        </div>
      )}

      {!connected && settings.extensionTip && (
        <div className="notice">
          <span>Send downloads from Chrome and Edge straight to Downriver.</span>
          <div className="buttons">
            <button onClick={() => setOpen({ dialog: "extension" })}>Set up extension</button>
            <button onClick={() => declineTip(settings)}>Not now</button>
          </div>
        </div>
      )}

      {downloads.length === 0 ? (
        <main className="empty">
          <h1>No downloads yet</h1>
          <p>Download something in your browser, or press Ctrl+V to paste a link.</p>
        </main>
      ) : (
        <main>
          <nav aria-label="Show">
            {filters.map((f) => (
              <button key={f.id} aria-pressed={filter === f.id} onClick={() => setFilter(f.id)}>
                {f.label} <span>{downloads.filter((d) => inFilter(d, f.id)).length}</span>
              </button>
            ))}
            {filter === "finished" && finished.length > 0 && words.length === 0 && (
              <button className="link" onClick={() => setOpen({ dialog: "clear" })}>
                Clear finished
              </button>
            )}
            <input
              ref={searchField}
              type="search"
              aria-label="Search downloads"
              placeholder="Search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            {speed > 0 && (
              <output>
                {bytes(speed)}/s{settings.limitSpeed && <span> of {bytes(settings.speedLimit)}/s allowed</span>}
              </output>
            )}
          </nav>
          {shown.length === 0 && <p className="none">
              {words.length > 0 ? `Nothing here matches "${search.trim()}".` : filters.find((f) => f.id === filter)!.empty}
            </p>}
          <ul>
            {shown.map((d) => (
              <Row key={d.id} download={d} run={run} onOpen={openFile} onRemove={remove} onNewLink={newLink} />
            ))}
          </ul>
        </main>
      )}

      {open?.dialog === "add" && (
        <AddDialog initialText={open.text} schedule={open.schedule} settings={settings} onClose={close} />
      )}
      {open?.dialog === "settings" && (
        <SettingsDialog
          settings={settings}
          onClose={close}
          onSaved={setSettings}
          onSetUpExtension={() => setOpen({ dialog: "extension" })}
          onUpdate={(version) => setOpen({ dialog: "update", version })}
        />
      )}
      {open?.dialog === "update" && <UpdateDialog version={open.version} downloads={active} continues={settings.continueDownloads} onClose={close} />}
      {open?.dialog === "extension" && <ExtensionDialog onClose={closeExtension} />}
      {open?.dialog === "link" && <NewLinkDialog download={open.download} onClose={close} />}
      {open?.dialog === "clear" && (
        <Dialog
          title="Clear finished downloads?"
          onClose={close}
          onSubmit={() => {
            run(api.clearFinished());
            close();
          }}
        >
          <p>
            This takes {finished.length === 1 ? "1 download" : `all ${finished.length} finished downloads`} off the list.
            The files stay on your PC.
          </p>
          <div className="buttons">
            <button type="button" onClick={close}>
              Cancel
            </button>
            <button className="primary">Clear</button>
          </div>
        </Dialog>
      )}
      {open?.dialog === "open" && (
        <OpenDialog download={open.download} onClose={close} onOpen={() => run(api.openFile(open.download.id))} />
      )}
      {open?.dialog === "remove" && (
        <Dialog
          title="Remove this download?"
          onClose={close}
          onSubmit={() => {
            run(api.remove(open.download.id));
            close();
          }}
        >
          <p className="wrap">
            {open.download.filename} hasn't finished. The part already downloaded will be deleted.
          </p>
          <div className="buttons">
            <button type="button" autoFocus onClick={close}>
              Cancel
            </button>
            <button className="danger">Remove</button>
          </div>
        </Dialog>
      )}
    </>
  );
}
