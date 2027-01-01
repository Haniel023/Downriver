import { getVersion } from "@tauri-apps/api/app";
import { useEffect, useState } from "react";
import { api, type Settings } from "./api";
import { Dialog } from "./Dialog";
import { FolderField } from "./FolderField";

interface Props {
  settings: Settings;
  onClose: () => void;
  onSaved: (settings: Settings) => void;
  onSetUpExtension: () => void;
  onUpdate: (version: string) => void;
}

export function SettingsDialog({ settings, onClose, onSaved, onSetUpExtension, onUpdate }: Props) {
  const [draft, setDraft] = useState(settings);
  const [error, setError] = useState("");
  const [version, setVersion] = useState("");
  const [megabytes, setMegabytes] = useState(String(Number((settings.speedLimit / MB).toFixed(2))));
  const [autostart, setAutostart] = useState(false);
  const [hadAutostart, setHadAutostart] = useState(false);
  const [checking, setChecking] = useState(false);
  const [upToDate, setUpToDate] = useState(false);

  useEffect(() => {
    getVersion().then(setVersion);
    api.autostart().then((on) => {
      setAutostart(on);
      setHadAutostart(on);
    });
  }, []);

  async function checkForUpdate() {
    setError("");
    setChecking(true);
    try {
      const found = await api.checkForUpdate();
      if (found) onUpdate(found);
      else setUpToDate(true);
    } catch (e) {
      setError(String(e));
    }
    setChecking(false);
  }

  async function save() {
    try {
      await api.setSettings(draft);
      if (autostart !== hadAutostart) await api.setAutostart(autostart);
      onSaved(draft);
      onClose();
    } catch (e) {
      setError(String(e));
    }
  }

  const set = (change: Partial<Settings>) => setDraft({ ...draft, ...change });
  const check = (key: Switch, label: string) => (
    <label className="check">
      <input type="checkbox" checked={draft[key]} onChange={(e) => set({ [key]: e.target.checked })} />
      {label}
    </label>
  );

  return (
    <Dialog title="Settings" wide onClose={onClose} onSubmit={save}>
<div className="columns">
<div>
<h3>Saving</h3>
      <FolderField
        label="Save downloads to"
        value={draft.downloadDir}
        onChange={(downloadDir) => set({ downloadDir })}
      />
      {check("sortByType", "Sort downloads into folders by type")}

      <h3>Speed</h3>
      <div className="pair">
        <div className="field">
          <label htmlFor="max-active">Downloads at once</label>
          <input
            id="max-active"
            className="number"
            type="number"
            min={1}
            max={10}
            required
            value={draft.maxActive || ""}
            onChange={(e) => set({ maxActive: Number(e.target.value) })}
          />
          <p className="hint">Others wait in the queue.</p>
        </div>
        <div className="field">
          <label htmlFor="connections">Connections per download</label>
          <input
            id="connections"
            className="number"
            type="number"
            min={1}
            max={32}
            required
            value={draft.connections || ""}
            onChange={(e) => set({ connections: Number(e.target.value) })}
          />
          <p className="hint">Applies from the next start or resume.</p>
        </div>
      </div>
      <div className="field">
        <div className="inline">
          {check("limitSpeed", "Limit all downloads together to")}
          <input
            className="number"
            type="number"
            aria-label="Speed limit in MB per second"
            min={0.01}
            max={10000}
            step="any"
            required={draft.limitSpeed}
            disabled={!draft.limitSpeed}
            value={megabytes}
            onChange={(e) => {
              setMegabytes(e.target.value);
              set({ speedLimit: Math.round(Number(e.target.value) * MB) });
            }}
          />
          MB/s
        </div>
        <p className="hint">You can also turn this on and off from the tray icon's menu.</p>
      </div>

      <h3>Scheduled downloads</h3>
      <div className="field">
        <div className="inline">
          <label htmlFor="from">Start at</label>
          <input
            id="from"
            type="time"
            required
            value={toClock(draft.scheduleFrom)}
            onChange={(e) => e.target.value && set({ scheduleFrom: fromClock(e.target.value) })}
          />
          <label className="check">
            <input
              type="checkbox"
              checked={draft.scheduleUntil !== null}
              onChange={(e) => set({ scheduleUntil: e.target.checked ? (draft.scheduleFrom + 360) % 1440 : null })}
            />
            Stop at
          </label>
          <input
            type="time"
            aria-label="Stop at"
            disabled={draft.scheduleUntil === null}
            value={draft.scheduleUntil === null ? "" : toClock(draft.scheduleUntil)}
            onChange={(e) => e.target.value && set({ scheduleUntil: fromClock(e.target.value) })}
          />
        </div>
        <p className="hint">
          For downloads you put on the schedule. Downriver has to be running, at least in the tray. What isn't finished by
          the stop time continues the next day.
        </p>
      </div>

</div>
<div>
      <h3>Windows</h3>
      <label className="check">
        <input type="checkbox" checked={autostart} onChange={(e) => setAutostart(e.target.checked)} />
        Open Downriver in the tray when Windows starts
      </label>
      {check("continueDownloads", "Continue unfinished downloads when Downriver opens")}
      <div className="field">
        {check("keepAwake", "Keep the PC awake while downloading")}
        <p className="hint">Also wakes it for scheduled downloads, if Windows allows that.</p>
      </div>
      <div className="field">
        {check("closeToTray", "Keep downloading after the window closes")}
        <p className="hint">Downriver stays in the system tray. To stop it, right-click its icon and choose Quit.</p>
      </div>

      <h3>Browser</h3>
      {check("askFromBrowser", "Ask where to save downloads from the browser")}
      {check("showDetails", "Show a progress window for downloads from the browser")}
      <button type="button" className="start" onClick={onSetUpExtension}>
        Set up browser extension
      </button>

      <h3>Updates</h3>
      <div className="field">
        {check("checkForUpdates", "Tell me about new versions automatically")}
        <p className="hint" role="status">
          {upToDate ? `Version ${version} is the newest.` : `You have version ${version}.`}{" "}
          <button type="button" className="link" disabled={checking} onClick={checkForUpdate}>
            {checking ? "Checking…" : "Check now"}
          </button>
        </p>
      </div>
</div>
</div>
      <div className="foot">
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        <div className="buttons">
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button className="primary">Save</button>
        </div>
      </div>
    </Dialog>
  );
}

const MB = 1 << 20;

/** Settings that are on or off. */
type Switch = { [K in keyof Settings]: Settings[K] extends boolean ? K : never }[keyof Settings];

/** Time fields want 24-hour time, whatever they show. */
function toClock(minutes: number): string {
  const two = (n: number) => String(n).padStart(2, "0");
  return `${two(Math.floor(minutes / 60))}:${two(minutes % 60)}`;
}

function fromClock(text: string): number {
  const [hours, minutes] = text.split(":").map(Number);
  return hours * 60 + minutes;
}
