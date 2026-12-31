import type { Category, Folder, QualityChoice, Risk } from "./api";
import { FolderField } from "./FolderField";
import { bytes } from "./format";

/** What the person chose. The folder follows the category until they pick one themselves. */
export interface Choice {
  filename: string;
  category: Category;
  dir: string;
  remember: boolean;
  /** Only for videos. */
  quality: QualityChoice | null;
}

export function choose(
  { filename, category, qualities }: { filename: string; category: Category; qualities: QualityChoice[] },
  folders: Folder[],
): Choice {
  return { filename, category, dir: folderOf(category, folders), remember: false, quality: qualities[0] ?? null };
}

function folderOf(category: Category, folders: Folder[]): string {
  return folders.find((f) => f.category === category)?.dir ?? "";
}

interface Props {
  value: Choice;
  onChange: (choice: Choice) => void;
  folders: Folder[];
  qualities: QualityChoice[];
  /** Whether each category has its own folder. */
  sorted: boolean;
  disabled?: boolean;
}

export function SaveFields({ value, onChange, folders, qualities, sorted, disabled }: Props) {
  const usual = folderOf(value.category, folders);
  const name = folders.find((f) => f.category === value.category)?.name;
  return (
    <>
      <div className="field">
        <label htmlFor="filename">File name</label>
        <input
          id="filename"
          value={value.filename}
          disabled={disabled}
          spellCheck={false}
          onChange={(e) => onChange({ ...value, filename: e.target.value })}
        />
      </div>
      {value.quality && qualities.length > 1 && (
        <div className="field">
          <label htmlFor="quality">Quality</label>
          <select
            id="quality"
            value={qualities.indexOf(value.quality)}
            disabled={disabled}
            onChange={(e) => onChange({ ...value, quality: qualities[Number(e.target.value)] })}
          >
            {qualities.map((q, i) => (
              <option key={i} value={i}>
                {qualityText(q)}
              </option>
            ))}
          </select>
        </div>
      )}
      {sorted && (
        <div className="field">
          <label htmlFor="category">Category</label>
          <select
            id="category"
            value={value.category}
            disabled={disabled}
            onChange={(e) => {
              const category = e.target.value as Category;
              onChange({ ...value, category, dir: folderOf(category, folders), remember: false });
            }}
          >
            {folders.map((f) => (
              <option key={f.category} value={f.category}>
                {f.name}
              </option>
            ))}
          </select>
        </div>
      )}
      <FolderField label="Save to" value={value.dir} onChange={(dir) => onChange({ ...value, dir })} />
      {sorted && value.dir !== usual && (
        <label className="check">
          <input
            type="checkbox"
            checked={value.remember}
            onChange={(e) => onChange({ ...value, remember: e.target.checked })}
          />
          Always save {name} here
        </label>
      )}
    </>
  );
}

function qualityText(q: QualityChoice): string {
  const name = q.height ? `${q.height}p` : `${(q.bandwidth / 1e6).toFixed(1)} Mbps`;
  return q.size ? `${name}, about ${bytes(q.size)}` : name;
}

export function riskText(risk: Risk): string {
  switch (risk) {
    case "disguised":
      return "This is a program with a name that looks like another kind of file. That is a common trick, so don't open it unless you're sure.";
    case "macros":
      return "This Office file can contain macros, which are small programs. Only allow them if you trust where it came from.";
    case "program":
      return "This file can run code or change Windows when opened. Only open it if you trust where it came from.";
  }
}
