import { ask as send, siteOf, settings, withSession } from "./shared.js";
import { found, key } from "./videos.js";

let handing = 0;

/** Asks the app, and afterwards makes sure this is the version that came with it. */
async function ask(message) {
  const reply = await send(message);
  // A moment for whatever the reply leads to, such as cancelling the browser's copy.
  if (reply.version) setTimeout(() => keepUp(reply.version), 2000);
  return reply;
}

/** An update of the app replaces the extension's files, which the browser only reads again
 * when asked to. Tries once for each version, in case the files didn't change. */
async function keepUp(version) {
  if (version === chrome.runtime.getManifest().version || handing > 0) return;
  const { reloadedFor } = await chrome.storage.local.get("reloadedFor");
  if (reloadedFor === version) return;
  await chrome.storage.local.set({ reloadedFor: version });
  if (handing === 0) chrome.runtime.reload();
}

chrome.runtime.onStartup.addListener(() => {
  ask({ type: "ping" }).catch(() => {});
});

// The browser holds a download here until suggest() is called. If Downriver takes it, the
// browser's copy is cancelled. If anything goes wrong, the browser simply carries on.
chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
  handing++;
  handOver(item)
    .catch((e) => {
      console.warn("Left to the browser:", e.message);
      return false;
    })
    .then((taken) => {
      if (!taken) suggest();
    })
    .finally(() => handing--);
  return true;
});

async function handOver(item) {
  if (!(await wanted(item))) return false;
  const reply = await ask(
    await withSession({
      type: "add",
      url: item.url,
      finalUrl: item.finalUrl || item.url,
      filename: item.filename,
      size: item.totalBytes > 0 ? item.totalBytes : null,
      referrer: item.referrer || null,
    }),
  );
  if (!reply.ok) throw new Error(reply.error);
  await chrome.downloads.cancel(item.id);
  await chrome.downloads.erase({ id: item.id });
  if (!reply.window) notify("Downriver is downloading", reply.filename);
  return true;
}

async function wanted(item) {
  const { enabled, skippedSites } = await settings();
  const url = item.finalUrl || item.url;
  // Pages can also create files themselves (blob: and data: links), which only the browser has.
  if (!enabled || !siteOf(item.url) || !siteOf(url)) return false;
  // "Save page as", and downloads another extension is managing.
  if (item.mime === "text/html" || item.byExtensionId) return false;
  // Leave files the browser's own protection flagged, so its warning is shown.
  if (["url", "content", "host", "unwanted", "accountCompromise"].includes(item.danger)) return false;
  const site = siteOf(item.referrer) ?? siteOf(url);
  return !skippedSites.includes(site);
}

function notify(title, message) {
  chrome.notifications.create("downriver", { type: "basic", iconUrl: "icons/128.png", title, message });
}

chrome.notifications.onClicked.addListener(() => {
  ask({ type: "show" }).catch(() => {});
});

chrome.runtime.onInstalled.addListener(() => {
  // Lets the app's setup guide show that the extension is connected.
  ask({ type: "ping" }).catch(() => {});
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({ id: "link", title: "Download link with Downriver", contexts: ["link"] });
    chrome.contextMenus.create({
      id: "media",
      title: "Download media with Downriver",
      contexts: ["image", "video", "audio"],
    });
  });
});

chrome.contextMenus.onClicked.addListener(async (info) => {
  const url = info.menuItemId === "link" ? info.linkUrl : info.srcUrl;
  if (!siteOf(url)) {
    notify("Can't download this", "The page made this file itself, so only the browser can save it.");
    return;
  }
  try {
    const reply = await ask(await withSession({ type: "add", url, referrer: siteOf(info.pageUrl) ? info.pageUrl : null }));
    if (reply.ok && !reply.window) notify("Downriver is downloading", reply.filename);
    else if (!reply.ok) notify("Couldn't download this", reply.error);
  } catch {
    notify("Couldn't reach Downriver", "Open the Downriver app once, then try again.");
  }
});

// Watching only these addresses means other traffic never wakes the extension.
chrome.webRequest.onResponseStarted.addListener((r) => found(r, true), {
  urls: ["*://*/*.m3u8*", "*://*/*.mpd*"],
  types: ["xmlhttprequest", "media", "other"],
});
chrome.webRequest.onResponseStarted.addListener((r) => found(r, false), {
  urls: ["*://*/*.mp4*", "*://*/*.webm*"],
  types: ["media"],
});
chrome.tabs.onRemoved.addListener((tab) => chrome.storage.session.remove(key(tab)));
