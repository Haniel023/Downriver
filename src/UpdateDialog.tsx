import { useEffect, useState } from "react";
import { api, type Download, type UpdateProgress } from "./api";
import { Dialog } from "./Dialog";
import { bytes } from "./format";

interface Props {
  version: string;
  /** The ones that will be paused. */
  downloads: Download[];
  /** Whether they go on by themselves afterwards. */
  continues: boolean;
  onClose: () => void;
}

export function UpdateDialog({ version, downloads, continues, onClose }: Props) {
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    const listening = api.onUpdateProgress(setProgress);
    return () => void listening.then((stop) => stop());
  }, []);

  async function install() {
    setError("");
    setProgress(null);
    setInstalling(true);
    try {
      await api.installUpdate();
    } catch (e) {
      setError(String(e));
      setInstalling(false);
    }
  }

  const restarting = downloads.filter((d) => d.resumable === false);

  return (
    <Dialog title={`Update to Downriver ${version}?`} onClose={() => installing || onClose()} onSubmit={install}>
      <p>
        Downriver will close, update itself and open again.
        {downloads.length > 0 &&
          (continues
            ? " Your downloads will stop meanwhile and then continue."
            : " Your downloads will pause, and you can resume them afterwards.")}
      </p>
      {restarting.length > 0 && (
        <p className="warning wrap">
          {restarting.map((d) => d.filename).join(", ")} can't be resumed and would start over.
        </p>
      )}
      {installing && (
        <p className="hint" role="status">
          Downloading the update…
          {progress && ` ${bytes(progress.downloaded)}${progress.total ? ` of ${bytes(progress.total)}` : ""}`}
        </p>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <div className="buttons">
        <button type="button" className="start" onClick={() => api.openReleaseNotes().catch((e) => setError(String(e)))}>
          What's new
        </button>
        <button type="button" disabled={installing} onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={installing}>
          Update
        </button>
      </div>
    </Dialog>
  );
}
