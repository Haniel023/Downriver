import { useEffect, useState } from "react";
import { api, type ExtensionStatus } from "./api";
import { Dialog } from "./Dialog";

const pages = [
  { browser: "Chrome", address: "chrome://extensions" },
  { browser: "Edge", address: "edge://extensions" },
];

/** Browsers only let a person add an extension that isn't from their store, so this guides them. */
export function ExtensionDialog({ onClose }: { onClose: () => void }) {
  const [status, setStatus] = useState<ExtensionStatus | null>(null);
  const [copied, setCopied] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    const check = () => api.extensionStatus().then(setStatus, (e) => setError(String(e)));
    check();
    const timer = setInterval(check, 1000);
    return () => clearInterval(timer);
  }, []);

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(text);
    } catch {
      setError("Couldn't copy. Select the text and press Ctrl+C instead.");
    }
  }

  const copyable = (text: string, label: string) => (
    <div className="with-button">
      <input readOnly value={text} aria-label={label} onFocus={(e) => e.target.select()} />
      <button type="button" className="copy" aria-label={`Copy ${label}`} onClick={() => copy(text)}>
        {copied === text ? "Copied" : "Copy"}
      </button>
    </div>
  );

  return (
    <Dialog title="Set up the browser extension" onClose={onClose} onSubmit={onClose}>
      <p>The extension sends downloads from Chrome and Edge to Downriver.</p>
      <ol className="steps">
        <li>
          Paste the address for your browser into its address bar.
          {pages.map((p) => (
            <div key={p.browser}>{copyable(p.address, `${p.browser} address`)}</div>
          ))}
        </li>
        <li>Turn on Developer mode on that page, and leave it on.</li>
        <li>
          Choose Load unpacked, paste this folder and select it.
          {status && copyable(status.folder, "extension folder")}
        </li>
      </ol>
      <p className={status?.connected ? "connected" : "hint"} role="status">
        {status?.connected ? "The extension is connected." : "Waiting for the extension…"}
      </p>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <div className="buttons">
        <button className="primary">{status?.connected ? "Done" : "Close"}</button>
      </div>
    </Dialog>
  );
}
