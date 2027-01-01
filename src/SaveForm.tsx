import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useRef, useState } from "react";
import { api, type Folder, type Question, type Settings, type When } from "./api";
import { bytes, site, sizeText } from "./format";
import { choose, riskText, SaveFields } from "./SaveFields";
import { ScheduleCheck } from "./schedule";

interface Props {
  id: number;
  question: Question;
  folders: Folder[];
  settings: Settings;
  onAnswered: (started: boolean) => Promise<void>;
}

export function SaveForm({ id, question, folders, settings, onAnswered }: Props) {
  const [choice, setChoice] = useState(() => choose(question, folders));
  const [scheduled, setScheduled] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const ready = choice.filename.trim() !== "" && choice.dir.trim() !== "" && !busy;
  const video = question.qualities.length > 0;
  const window = getCurrentWindow();
  const opened = useRef(Date.now());

  useEffect(() => {
    window.setTitle(`Download ${question.filename}?`);
  }, []);

  async function answer(when: When) {
    // The window can pop up while someone is typing elsewhere; that key press isn't an answer.
    if (!ready || Date.now() - opened.current < 700) return;
    setBusy(true);
    try {
      const { filename, dir, category, remember, quality } = choice;
      await api.answer(id, { filename, dir, when, quality, remember: remember ? category : null });
      await onAnswered(when === "now");
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }

  async function continueOther(other: number) {
    setError("");
    setBusy(true);
    try {
      await api.answerWith(id, other);
      await window.close();
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }

  return (
    <form
      className="item"
      onSubmit={(e) => {
        e.preventDefault();
        answer(scheduled ? "scheduled" : "now");
      }}
    >
      <div>
        <h1>{video ? "Download this video?" : "Download this file?"}</h1>
        <p className="hint" title={question.url}>
          {sizeText(question.total, choice.quality)} from <b>{site(question.url)}</b>
          {!question.resumable && ". This server doesn't support resuming, so pausing starts over."}
        </p>
      </div>
      {question.unfinished && (
        <div className="found">
          <p className="wrap">
            You already have {bytes(question.unfinished.downloaded)} of what looks like the same file,{" "}
            <b>{question.unfinished.filename}</b>.
          </p>
          <button type="button" disabled={busy} onClick={() => continueOther(question.unfinished!.id)}>
            Continue that one
          </button>
        </div>
      )}
      {question.risk && <p className="warning">{riskText(question.risk)}</p>}
      {question.unencrypted && (
        <p className="warning">This link isn't encrypted, so someone on the network could swap the file.</p>
      )}
      <SaveFields value={choice} onChange={setChoice} folders={folders} qualities={question.qualities} sorted={settings.sortByType} />
      <ScheduleCheck settings={settings} checked={scheduled} onChange={setScheduled} />
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <div className="buttons end">
        <button type="button" onClick={() => window.close()}>
          Don't download
        </button>
        <button type="button" disabled={!ready} onClick={() => answer("later")}>
          Download later
        </button>
        <button className="primary" autoFocus disabled={!ready}>
          {scheduled ? "Schedule" : "Start download"}
        </button>
      </div>
    </form>
  );
}
