import { useEffect, useState } from "react";
import { api, type Folder, type Inspection, type Settings } from "./api";
import { Dialog } from "./Dialog";
import { sizeText } from "./format";
import { type Choice, choose, SaveFields } from "./SaveFields";
import { ScheduleCheck } from "./schedule";
import { addAll, LinkList, linksIn, MOST_LINKS, useLinks } from "./SeveralLinks";

interface Props {
  /** One link or several. */
  initialText: string;
  /** Whether to suggest the schedule. */
  schedule: boolean;
  settings: Settings;
  onClose: () => void;
}

type Check = { state: "idle" | "checking" } | { state: "failed"; error: string } | { state: "ok"; info: Inspection };

const nothing = choose({ filename: "", category: "other", qualities: [] }, []);

export function AddDialog({ initialText, schedule, settings, onClose }: Props) {
  const [text, setText] = useState(initialText);
  const links = linksIn(text);
  const several = links.length > 1;
  const url = several ? "" : text.trim();
  const found = useLinks(several ? links.slice(0, MOST_LINKS) : []);
  const [folders, setFolders] = useState<Folder[]>([]);
  const [choice, setChoice] = useState<Choice>(nothing);
  const [check, setCheck] = useState<Check>({ state: "idle" });
  const [error, setError] = useState("");
  const [adding, setAdding] = useState(false);
  const [scheduled, setScheduled] = useState(schedule);
  const usable = links.filter((link) => found[link]?.state === "ok");
  const looking = links.some((link) => !found[link]);
  const tooMany = links.length > MOST_LINKS;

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

  const ready = several ? usable.length > 0 && !looking && !tooMany && !adding : check.state === "ok" && choice.filename.trim() !== "" && choice.dir.trim() !== "" && !adding;

  async function submitSeveral() {
    setError("");
    setAdding(true);
    try {
      const { failed, error } = await addAll(links, found, scheduled ? "scheduled" : "now");
      if (failed.length === 0) return onClose();
      setText(failed.join("\n"));
      setError(error);
    } catch (e) {
      setError(String(e));
    }
    setAdding(false);
  }

  async function submit() {
    if (ready && several) return submitSeveral();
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
    <Dialog title={schedule ? "Schedule download" : "Add download"} onClose={onClose} onSubmit={submit}>
      <div className="field">
        <label htmlFor="url">{several ? "Links" : "Link"}</label>
        <textarea
          id="url"
          autoFocus
          rows={Math.min(Math.max(text.split("\n").length, 1), 4)}
          value={text}
          placeholder="https://"
          spellCheck={false}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            // As in a field with one line. Shift+Enter starts a new one.
            if (e.key !== "Enter" || e.shiftKey) return;
            e.preventDefault();
            e.currentTarget.form!.requestSubmit();
          }}
        />
        <p className={check.state === "failed" || tooMany ? "hint error" : "hint"} role="status">
          {several && severalText(links.length, usable.length, looking)}
          {!several && check.state === "idle" && "Paste the address of a file, or several with one on each line."}
          {check.state === "checking" && "Looking up the file…"}
          {check.state === "failed" && check.error}
          {check.state === "ok" && describe(check.info, choice)}
        </p>
      </div>
      {several && !tooMany && <LinkList links={links} found={found} />}
      {check.state === "ok" && (
          <SaveFields value={choice} onChange={setChoice} folders={folders} qualities={check.info.qualities} sorted={settings.sortByType} />
      )}
      {(several || schedule || check.state === "ok") && (
        <div className="field">
          <ScheduleCheck settings={settings} checked={scheduled} onChange={setScheduled} />
          {schedule && <p className="hint">You can change these hours in Settings.</p>}
        </div>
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
          {several && usable.length > 0 && ` ${usable.length} ${usable.length === 1 ? "file" : "files"}`}
        </button>
      </div>
    </Dialog>
  );
}

function severalText(all: number, usable: number, looking: boolean): string {
  if (all > MOST_LINKS) return `That's ${all} links. Add at most ${MOST_LINKS} at a time.`;
  if (looking) return `Looking up ${all} files…`;
  if (usable < all) return `${usable} of ${all} links work. The others will be left out.`;
  return "Each file goes to its usual folder.";
}

function describe(info: Inspection, choice: Choice): string {
  const size = sizeText(info.total, choice.quality);
  return info.resumable ? size : `${size}. This server doesn't support resuming, so pausing starts over.`;
}
