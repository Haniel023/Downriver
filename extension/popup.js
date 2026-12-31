import { ask, settings, siteOf, withSession } from "./shared.js";
import { videosOf } from "./videos.js";

const $ = (id) => document.getElementById(id);
const MISSING = "Can't find Downriver. Open the app once, then try again.";

const current = await settings();
const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
const site = siteOf(tab?.url);

$("enabled").checked = current.enabled;
$("enabled").onchange = () => {
  chrome.storage.local.set({ enabled: $("enabled").checked });
  $("site").disabled = !$("enabled").checked;
};

if (site) {
  $("site-row").hidden = false;
  $("site-name").textContent = site;
  $("site").checked = !current.skippedSites.includes(site);
  $("site").disabled = !current.enabled;
  $("site").onchange = async () => {
    const others = (await settings()).skippedSites.filter((s) => s !== site);
    chrome.storage.local.set({ skippedSites: $("site").checked ? others : [...others, site] });
  };
}

async function send(video) {
  $("status").textContent = "Looking at the video…";
  const { url, referrer } = video;
  const message = video.playlist
    ? { type: "video", url, referrer, title: tab.title || "video" }
    : { type: "add", url, referrer, filename: `${tab.title || "video"}${/\.\w+$/.exec(new URL(url).pathname)[0]}` };
  try {
    const reply = await ask(await withSession(message));
    if (!reply.ok) $("status").textContent = reply.error;
    else if (reply.window) window.close();
    else $("status").textContent = `Downloading ${reply.filename}`;
  } catch {
    $("status").textContent = MISSING;
  }
}

async function showVideos() {
  const videos = tab ? await videosOf(tab) : [];
  $("videos").hidden = videos.length === 0;
  for (const [i, video] of videos.entries()) {
    const name = document.createElement("span");
    const file = new URL(video.url).pathname.split("/").pop();
    name.textContent = videos.length > 1 ? `Video ${i + 1}: ${file}` : tab.title;
    name.title = video.url;
    const button = document.createElement("button");
    button.textContent = "Download";
    button.setAttribute("aria-label", `Download ${name.textContent}`);
    button.onclick = async () => {
      button.disabled = true;
      await send(video);
      button.disabled = false;
    };
    const row = document.createElement("li");
    row.append(name, button);
    $("video-list").append(row);
  }
}
showVideos();

$("open").onclick = async () => {
  try {
    const reply = await ask({ type: "show" });
    if (reply.ok) window.close();
    else $("status").textContent = reply.error;
  } catch {
    $("status").textContent = MISSING;
  }
};

try {
  const reply = await ask({ type: "ping" });
  if (reply.ok) $("status").textContent = "Connected to Downriver.";
  else if (reply.closed) $("status").textContent = "Downriver is closed. It starts when you download something.";
  else $("status").textContent = reply.error;
} catch {
  $("status").textContent = MISSING;
}
