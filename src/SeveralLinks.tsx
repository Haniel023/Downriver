import { useEffect, useState } from "react";
import { api, type Inspection, type When } from "./api";
import { bytes } from "./format";

export const MOST_LINKS = 100;
/** How many links to look up at a time. */
const TOGETHER = 4;

export type Found = { state: "checking" } | { state: "failed"; error: string } | { state: "ok"; info: Inspection };

/** The web addresses in a text, each once. */
export function linksIn(text: string): string[] {
  return [...new Set(text.split(/\s+/).filter((word) => /^https?:\/\/\S+$/i.test(word)))];
}

/** Looks up every link once, a few at a time. */
export function useLinks(links: string[]): Record<string, Found> {
  const [found, setFound] = useState<Record<string, Found>>({});
  const key = links.join("\n");
  useEffect(() => {
    let current = true;
    const waiting = links.filter((link) => found[link]?.state !== "ok");
    const worker = async () => {
      for (let link = waiting.shift(); link && current; link = waiting.shift()) {
        const url = link;
        const result: Found = await api.inspect(url).then(
          (info) => ({ state: "ok", info }),
          (e) => ({ state: "failed", error: String(e) }),
        );
        if (current) setFound((all) => ({ ...all, [url]: result }));
      }
    };
    // Waits until typing stops.
    const timer = setTimeout(() => {
      for (let i = 0; i < TOGETHER; i++) worker();
    }, 400);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [key]);
  return found;
}

/** Adds each file to its usual folder. Returns the links that couldn't be added. */
export async function addAll(links: string[], found: Record<string, Found>, when: When) {
  const folders = await api.folders();
  const failed: string[] = [];
  let error = "";
  for (const url of links) {
    const result = found[url];
    if (result?.state !== "ok") continue;
    const { filename, category, total, qualities } = result.info;
    const quality = qualities[0] ?? null;
    const dir = folders.find((f) => f.category === category)!.dir;
    try {
      await api.add({ url, filename, dir, total: quality?.size ?? total, quality, when });
    } catch (e) {
      failed.push(url);
      error = String(e);
    }
  }
  return { failed, error };
}

export function LinkList({ links, found }: { links: string[]; found: Record<string, Found> }) {
  return (
    <ul className="links" aria-label="Files">
      {links.map((url) => {
        const result = found[url];
        return (
          <li key={url} title={url}>
            <span>{result?.state === "ok" ? result.info.filename : url}</span>
            {(!result || result.state === "checking") && <small>Looking up…</small>}
            {result?.state === "failed" && <small className="error">{result.error}</small>}
            {result?.state === "ok" && <small>{result.info.total === null ? "Size unknown" : bytes(result.info.total)}</small>}
          </li>
        );
      })}
    </ul>
  );
}
