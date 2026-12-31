import { open } from "@tauri-apps/plugin-dialog";

interface Props {
  label: string;
  value: string;
  onChange: (dir: string) => void;
}

export function FolderField({ label, value, onChange }: Props) {
  async function pick() {
    const dir = await open({ directory: true, defaultPath: value });
    if (dir) onChange(dir);
  }
  return (
    <div className="field">
      <label htmlFor="folder">{label}</label>
      <div className="with-button">
        <input id="folder" value={value} spellCheck={false} onChange={(e) => onChange(e.target.value)} />
        <button type="button" onClick={pick}>
          Browse
        </button>
      </div>
    </div>
  );
}
