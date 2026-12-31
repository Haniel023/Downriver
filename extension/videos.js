// The videos each page has loaded, so the toolbar button can offer them.

import { siteOf } from "./shared.js";

/** YouTube's terms don't allow downloads. */
const LEFT_OUT = /(^|\.)(youtube\.com|youtube-nocookie\.com|youtu\.be|googlevideo\.com)$/;
const MOST = 20;

export const key = (tab) => `videos-${tab}`;
let queue = Promise.resolve();

export function found(request, playlist) {
  // One at a time, or two finds could overwrite each other.
  queue = queue.then(() => remember(request, playlist)).catch((e) => console.warn("Video not noted:", e.message));
}

async function remember({ tabId, url, initiator, statusCode }, playlist) {
  const path = new URL(url).pathname;
  const fits = playlist ? /\.(m3u8|mpd)$/i : /\.(mp4|webm)$/i;
  if (tabId < 0 || statusCode >= 400 || !fits.test(path)) return;
  const tab = await chrome.tabs.get(tabId);
  const sites = [siteOf(url), siteOf(initiator), siteOf(tab.url)];
  if (sites.some((s) => s && LEFT_OUT.test(s))) return;
  const page = tab.url?.split("#")[0];
  const known = await chrome.storage.session.get(key(tabId));
  // The same address with a new key replaces the old one, which may have expired.
  const plain = (address) => address.split("?")[0];
  const others = (known[key(tabId)] ?? []).filter((v) => v.page === page && plain(v.url) !== plain(url));
  const video = { url, page, playlist, referrer: siteOf(initiator) ? `${initiator}/` : null };
  const videos = [...others, video].slice(-MOST);
  await chrome.storage.session.set({ [key(tabId)]: videos });
  await chrome.action.setBadgeBackgroundColor({ color: "#0b5c63", tabId });
  await chrome.action.setBadgeText({ text: "▶", tabId });
}

/** The videos of a tab's current page, without playlists that belong to another one. */
export async function videosOf(tab) {
  const known = await chrome.storage.session.get(key(tab.id));
  const page = tab.url?.split("#")[0];
  const videos = (known[key(tab.id)] ?? []).filter((v) => v.page === page);
  if (videos.length < 2) return videos;
  const parts = new Set((await Promise.all(videos.map(partsOf))).flat());
  return videos.filter((v) => !parts.has(v.url.split("?")[0]));
}

async function partsOf({ url, playlist }) {
  if (!playlist || !/\.m3u8$/i.test(new URL(url).pathname)) return [];
  try {
    const reply = await fetch(url, { credentials: "include", signal: AbortSignal.timeout(3000) });
    const text = await reply.text();
    const addresses = text.split("\n").map((line) => {
      const inside = /^#EXT-X-MEDIA:.*URI="([^"]+)"/.exec(line);
      return inside ? inside[1] : line.trim();
    });
    return addresses
      .filter((a) => a && !a.startsWith("#"))
      .map((a) => new URL(a, reply.url).href.split("?")[0])
      .filter((a) => /\.m3u8$/i.test(a));
  } catch {
    // Shown as a separate video, which is better than missing one.
    return [];
  }
}
