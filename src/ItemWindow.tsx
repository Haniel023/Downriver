import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";
import { api, type Download, type Folder, type Question, type Settings } from "./api";
import { Details } from "./Details";
import { SaveForm } from "./SaveForm";

type View =
  | { show: "question"; question: Question; folders: Folder[]; settings: Settings }
  | { show: "details" }
  | null;

/** The window of one download: first the question where to save it, then its progress. */
export function ItemWindow({ id }: { id: number }) {
  const [view, setView] = useState<View>(null);
  const [downloads, setDownloads] = useState<Download[] | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    const listening = api.onChange(setDownloads);
    const load = async () => {
      await listening;
      setDownloads(await api.list());
      const question = await api.question(id);
      if (question) {
        setView({ show: "question", question, folders: await api.folders(), settings: await api.settings() });
      } else {
        setView({ show: "details" });
      }
    };
    load().catch((e) => setError(String(e)));
    return () => void listening.then((stop) => stop());
  }, [id]);

  const download = downloads?.find((d) => d.id === id);
  const gone = view?.show === "details" && downloads !== null && !download;
  useEffect(() => {
    if (gone) getCurrentWindow().close();
  }, [gone]);

  if (error) return <p className="notice error">{error}</p>;
  if (view?.show === "question") {
    const { question, folders, settings } = view;
    const answered = async (started: boolean) => {
      if (!started || !settings.showDetails) return getCurrentWindow().close();
      setDownloads(await api.list());
      setView({ show: "details" });
    };
    return <SaveForm id={id} question={question} folders={folders} settings={settings} onAnswered={answered} />;
  }
  if (view?.show === "details" && download) return <Details download={download} />;
  return null;
}
