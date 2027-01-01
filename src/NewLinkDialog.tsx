import { useState } from "react";
import { api, type Download } from "./api";
import { Dialog } from "./Dialog";
import { bytes } from "./format";

/** Many links stop working after a while. A new one to the same file can take over. */
export function NewLinkDialog({ download: d, onClose }: { download: Download; onClose: () => void }) {
  const [url, setUrl] = useState("");
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState("");

  async function submit() {
    setError("");
    setChecking(true);
    try {
      await api.replaceLink(d.id, url);
      onClose();
    } catch (e) {
      setError(String(e));
      setChecking(false);
    }
  }

  return (
    <Dialog title="Continue with a new link" onClose={onClose} onSubmit={submit}>
      <p className="wrap">
        {d.downloaded > 0 ? `Keeps the ${bytes(d.downloaded)} you already have of ` : "Replaces the link of "}
        <b>{d.filename}</b>.
      </p>
      <div className="field">
        <label htmlFor="new-link">New link to the same file</label>
        <input
          id="new-link"
          autoFocus
          required
          value={url}
          placeholder="https://"
          spellCheck={false}
          onChange={(e) => setUrl(e.target.value)}
        />
        <p className="hint">
          Or start the download again on the website. With the browser extension, Downriver then offers to continue this
          one.
        </p>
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
        <button className="primary" disabled={checking || !url.trim()}>
          {checking ? "Checking…" : "Continue download"}
        </button>
      </div>
    </Dialog>
  );
}
