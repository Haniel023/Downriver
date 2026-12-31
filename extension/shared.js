/** Matches HOST_NAME in crates/manager/src/browser.rs. */
const HOST = "io.github.downriver";

/** Asks the app something. Rejects if the browser can't find the app's helper. */
export function ask(message) {
  return chrome.runtime.sendNativeMessage(HOST, message);
}

export function settings() {
  return chrome.storage.local.get({ enabled: true, skippedSites: [] });
}

export function siteOf(url) {
  try {
    const { protocol, hostname } = new URL(url);
    return protocol === "http:" || protocol === "https:" ? hostname : null;
  } catch {
    return null;
  }
}

/** Adds what the server may need to recognise this browser to a message about a link. */
export async function withSession(message) {
  const links = [...new Set([message.url, message.finalUrl].filter(Boolean))];
  const found = await Promise.all(links.map((url) => chrome.cookies.getAll({ url })));
  const unique = new Map(found.flat().map((c) => [`${c.domain} ${c.path} ${c.name}`, c]));
  const cookies = [...unique.values()].map(({ name, value, domain, hostOnly, path, secure }) => ({
    name,
    value,
    domain,
    hostOnly,
    path,
    secure,
  }));
  return { ...message, cookies, userAgent: navigator.userAgent };
}
