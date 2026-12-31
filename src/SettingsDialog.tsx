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
  const [checking, setChecking] = useState(false);
  const [upToDate, setUpToDate] = useState(false);

  useEffect(() => void getVersion().then(setVersion), []);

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
      onSaved(draft);
      onClose();
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <Dialog title="Settings" onClose={onClose} onSubmit={save}>
      <FolderField
        label="Save downloads to"
        value={draft.downloadDir}
        onChange={(downloadDir) => setDraft({ ...draft, downloadDir })}
      />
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
            onChange={(e) => setDraft({ ...draft, maxActive: Number(e.target.value) })}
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
            onChange={(e) => setDraft({ ...draft, connections: Number(e.target.value) })}
          />
          <p className="hint">Applies from the next start or resume.</p>
        </div>
      </div>
      <label className="check">
        <input
          type="checkbox"
          checked={draft.sortByType}
          onChange={(e) => setDraft({ ...draft, sortByType: e.target.checked })}
        />
        Sort downloads into folders by type
      </label>
      <label className="check">
        <input
          type="checkbox"
          checked={draft.askFromBrowser}
          onChange={(e) => setDraft({ ...draft, askFromBrowser: e.target.checked })}
        />
        Ask where to save downloads from the browser
      </label>
      <label className="check">
        <input
          type="checkbox"
          checked={draft.showDetails}
          onChange={(e) => setDraft({ ...draft, showDetails: e.target.checked })}
        />
        Show a progress window for downloads from the browser
      </label>
      <div className="field">
        <label className="check">
          <input
            type="checkbox"
            checked={draft.closeToTray}
            onChange={(e) => setDraft({ ...draft, closeToTray: e.target.checked })}
          />
          Keep downloading after the window closes
        </label>
        <p className="hint">Downriver stays in the system tray. To stop it, right-click its icon and choose Quit.</p>
      </div>
      <div className="field">
        <label className="check">
          <input
            type="checkbox"
            checked={draft.checkForUpdates}
            onChange={(e) => setDraft({ ...draft, checkForUpdates: e.target.checked })}
          />
          Check for new versions once a day
        </label>
        <p className="hint" role="status">
          {upToDate ? `Version ${version} is the newest.` : `You have version ${version}.`}{" "}
          <button type="button" className="link" disabled={checking} onClick={checkForUpdate}>
            {checking ? "Checking…" : "Check now"}
          </button>
        </p>
      </div>
      <div className="field">
        <button type="button" className="start" onClick={onSetUpExtension}>
          Set up browser extension
        </button>
      </div>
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
    </Dialog>
  );
}
