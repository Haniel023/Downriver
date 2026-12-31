import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Status = "queued" | "downloading" | "paused" | "completed" | "failed";

export interface Segment {
  start: number;
  end: number;
  pos: number;
}

export type ConnectionState = "connecting" | "receiving" | "retrying" | "finished";
export type Risk = "program" | "disguised" | "macros";
export type Category = "compressed" | "documents" | "music" | "pictures" | "programs" | "video" | "other";

export interface Folder {
  category: Category;
  name: string;
  dir: string;
}

/** Tells the qualities of a video apart. */
export interface Quality {
  height: number | null;
  /** Bits per second. */
  bandwidth: number;
}

/** The size is an estimate. */
export type QualityChoice = Quality & { size: number | null };

export interface Question {
  url: string;
  filename: string;
  total: number | null;
  resumable: boolean;
  category: Category;
  risk: Risk | null;
  unencrypted: boolean;
  /** For videos that arrive as a playlist, best first. Otherwise empty. */
  qualities: QualityChoice[];
}

export interface Answer {
  filename: string;
  dir: string;
  remember: Category | null;
  start: boolean;
  quality: Quality | null;
}

export interface Download {
  id: number;
  url: string;
  filename: string;
  dir: string;
  status: Status;
  error: string | null;
  total: number | null;
  downloaded: number;
  addedAt: number;
  speed: number;
  connections: { state: ConnectionState; downloaded: number }[];
  resumable: boolean | null;
  /** Null until a finished file has been checked. */
  safety: "noThreats" | "notChecked" | null;
  risk: Risk | null;
  /** Set for videos, whose size is an estimate until they finish. */
  quality: Quality | null;
  combining: boolean;
  segments: Segment[];
}

export interface Settings {
  downloadDir: string;
  connections: number;
  maxActive: number;
  closeToTray: boolean;
  extensionTip: boolean;
  sortByType: boolean;
  folders: Partial<Record<Category, string>>;
  askFromBrowser: boolean;
  showDetails: boolean;
  checkForUpdates: boolean;
}

export interface ExtensionStatus {
  connected: boolean;
  folder: string;
}

export interface Inspection {
  filename: string;
  total: number | null;
  resumable: boolean;
  category: Category;
  qualities: QualityChoice[];
}

export interface UpdateProgress {
  downloaded: number;
  total: number | null;
}

export const api = {
  list: () => invoke<Download[]>("list"),
  inspect: (url: string) => invoke<Inspection>("inspect", { url }),
  add: (d: { url: string; filename: string; dir: string; total: number | null; quality: Quality | null }) => invoke<number>("add", d),
  pause: (id: number) => invoke<void>("pause", { id }),
  resume: (id: number) => invoke<void>("resume", { id }),
  pauseAll: () => invoke<void>("pause_all"),
  resumeAll: () => invoke<void>("resume_all"),
  remove: (id: number) => invoke<void>("remove", { id }),
  openFile: (id: number) => invoke<void>("open_file", { id }),
  showInFolder: (id: number) => invoke<void>("show_in_folder", { id }),
  settings: () => invoke<Settings>("settings"),
  setSettings: (settings: Settings) => invoke<void>("set_settings", { settings }),
  folders: () => invoke<Folder[]>("folders"),
  question: (id: number) => invoke<Question | null>("question", { id }),
  answer: (id: number, answer: Answer) => invoke<void>("answer", { id, answer }),
  openDetails: (id: number) => invoke<void>("open_details", { id }),
  extensionStatus: () => invoke<ExtensionStatus>("extension_status"),
  /** The new version to offer, if any. */
  updateOffer: () => invoke<string | null>("update_offer"),
  checkForUpdate: () => invoke<string | null>("check_for_update"),
  declineUpdate: () => invoke<void>("decline_update"),
  openReleaseNotes: () => invoke<void>("open_release_notes"),
  /** Closes the app if it works. */
  installUpdate: () => invoke<void>("install_update"),
  onUpdateOffer: (f: (version: string | null) => void) => listen<string | null>("update", (e) => f(e.payload)),
  onUpdateProgress: (f: (p: UpdateProgress) => void) => listen<UpdateProgress>("update-progress", (e) => f(e.payload)),
  onChange: (f: (list: Download[]) => void) => listen<Download[]>("downloads", (e) => f(e.payload)),
};
