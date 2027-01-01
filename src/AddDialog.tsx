import { useEffect, useState } from "react";
import { api, type Folder, type Inspection, type Settings } from "./api";
import { Dialog } from "./Dialog";
import { sizeText } from "./format";
import { type Choice, choose, SaveFields } from "./SaveFields";
import { ScheduleCheck } from "./schedule";

interface Props {
  initialUrl: string;
  settings: Settings;
  onClose: () => void;
}

type Check = { state: "idle" | "checking" } | { state: "failed"; error: string } | { state: "ok"; info: Inspection };

const nothing = choose({ filename: "", category: "other", qualities: [] }, []);

export function AddDialog({ initialUrl, settings, onClose }: Props) {
  const [url, setUrl] = useState(initialUrl);
  const [folders, setFolders] = useState<Folder[]>([]);
  const [choice, setChoice] = useState<Choice>(nothing);
  const [check, setCheck] = useState<Check>({ state: "idle" });
  const [error, setError] = useState("");
  const [adding, setAdding] = useState(false);
  const [scheduled, setScheduled] = useState(false);

  // Looks the file up once typing stops, and ignores answers for links that were replaced.
  useEffect(() => {
    let current = true;
    setChoice(nothing);
    setCheck({ state: url.trim() ? "checking" : "idle" });
    if (!url.trim()) return;
    const timer = setTimeout(async () => {
      try {
        const [info, all] = await Promise.all([api.inspect(url), api.folders()]);
        if (!current) return;
        setFolders(all);
        setChoice(choose(info, all));
        setCheck({ state: "ok", info });
      } catch (e) {
        if (current) setCheck({ state: "failed", error: String(e) });
      }
    }, 400);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [url]);

  const ready = check.state === "ok" && choice.filename.trim() !== "" && choice.dir.trim() !== "" && !adding;

  async function submit() {
    if (!ready || check.state !== "ok") return;
    setAdding(true);
    try {
      const { filename, dir, category, remember, quality } = choice;
      if (remember) {
        const latest = await api.settings();
        await api.setSettings({ ...latest, folders: { ...latest.folders, [category]: dir } });
      }
      await api.add({ url, filename, dir, total: quality?.size ?? check.info.total, quality, when: scheduled ? "scheduled" : "now" });
      onClose();
    } catch (e) {
      setError(String(e));
      setAdding(false);
    }
  }

  return (
    <Dialog title="Add download" onClose={onClose} onSubmit={submit}>
      <div className="field">
        <label htmlFor="url">Link</label>
        <input
          id="url"
          autoFocus
          value={url}
          placeholder="https://"
          spellCheck={false}
          onChange={(e) => setUrl(e.target.value)}
        />
        <p className={check.state === "failed" ? "hint error" : "hint"} role="status">
          {check.state === "idle" && "Paste the address of the file."}
          {check.state === "checking" && "Looking up the file…"}
          {check.state === "failed" && check.error}
          {check.state === "ok" && describe(check.info, choice)}
        </p>
      </div>
      {check.state === "ok" && (
        <>
          <SaveFields value={choice} onChange={setChoice} folders={folders} qualities={check.info.qualities} sorted={settings.sortByType} />
          <ScheduleCheck settings={settings} checked={scheduled} onChange={setScheduled} />
        </>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <div className="buttons">
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={!ready}>
          {scheduled ? "Schedule" : "Download"}
        </button>
      </div>
    </Dialog>
  );
}

function describe(info: Inspection, choice: Choice): string {
  const size = sizeText(info.total, choice.quality);
  return info.resumable ? size : `${size}. This server doesn't support resuming, so pausing starts over.`;
}
