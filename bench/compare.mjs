// Compares Downriver with Chrome, Edge and curl on the same downloads.
//
//   cargo build --release -p downriver-engine --bin downriver-fetch
//   node bench/compare.mjs [path to downriver-fetch.exe]
//
// A local server enforces the speed limits, so every tool faces exactly the same conditions.
// Tools take turns, three rounds each, and the median counts.

import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";

const FETCH = process.argv[2] ?? "target/release/downriver-fetch.exe";
const ROUNDS = 3;
const MB = 1e6;
const CASES = [
  { name: "The site limits each connection to 5 MB/s", size: 100 * MB, each: 5 * MB, line: 60 * MB },
  { name: "The site has no limit", size: 240 * MB, each: Infinity, line: 60 * MB },
];

const folder = fs.mkdtempSync(path.join(os.tmpdir(), "downriver-bench-"));
const file = path.join(folder, "file.bin");
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const block = Buffer.alloc(64 * 1024, 7);
let test = CASES[0];
let lineFree = 0;

const server = http.createServer(async (request, response) => {
  const range = /bytes=(\d+)-(\d*)/.exec(request.headers.range ?? "");
  const first = range ? Number(range[1]) : 0;
  const last = range?.[2] ? Math.min(Number(range[2]), test.size - 1) : test.size - 1;
  let left = last - first + 1;
  await sleep(30); // The trip to a real server and back.
  response.writeHead(range ? 206 : 200, {
    ETag: '"1"',
    "Accept-Ranges": "bytes",
    "Content-Type": "application/octet-stream",
    "Content-Disposition": 'attachment; filename="file.bin"',
    "Content-Length": left,
    ...(range && { "Content-Range": `bytes ${first}-${last}/${test.size}` }),
  });
  let wake = () => {};
  response.on("drain", () => wake()).on("close", () => wake());
  let free = performance.now();
  while (left > 0 && !response.destroyed) {
    const n = Math.min(left, block.length);
    left -= n;
    const start = performance.now() - 50;
    free = Math.max(free, start) + (n / test.each) * 1000;
    lineFree = Math.max(lineFree, start) + (n / test.line) * 1000;
    if (!response.write(block.subarray(0, n)) && !response.destroyed) await new Promise((done) => (wake = done));
    const wait = Math.max(free, lineFree) - performance.now();
    if (wait > 2) await sleep(wait);
  }
  response.end();
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const url = `http://127.0.0.1:${server.address().port}/file.bin`;

const program = (exe, args) => () =>
  new Promise((done, fail) => spawn(exe, args, { stdio: "ignore" }).on("exit", done).on("error", fail));

/** Drives a fresh browser profile. Starting the browser isn't timed. */
const browser = (exe) => async () => {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "downriver-profile-"));
  const args = [`--user-data-dir=${profile}`, "--headless=new", "--remote-debugging-pipe", "--no-first-run"];
  const app = spawn(exe, [...args, "about:blank"], { stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
  const replies = new Map();
  let text = "";
  let id = 0;
  let finished;
  const downloaded = new Promise((done) => (finished = done));
  app.stdio[4].on("data", (data) => {
    text += data;
    const messages = text.split("\0");
    text = messages.pop();
    for (const m of messages.map((x) => JSON.parse(x))) {
      if (m.id) replies.get(m.id)?.(m.result);
      else if (m.method === "Browser.downloadProgress" && m.params.state !== "inProgress") finished();
    }
  });
  const call = (method, params = {}, sessionId) =>
    new Promise((done) => {
      replies.set(++id, done);
      app.stdio[3].write(`${JSON.stringify({ id, method, params, sessionId })}\0`);
    });
  await call("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: folder, eventsEnabled: true });
  const { targetId } = await call("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await call("Target.attachToTarget", { targetId, flatten: true });
  await sleep(800);
  return {
    run: () => {
      call("Page.navigate", { url }, sessionId);
      return downloaded;
    },
    stop: async () => {
      const closed = new Promise((done) => app.on("exit", done));
      call("Browser.close");
      await Promise.race([closed, sleep(5000)]);
      fs.rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    },
  };
};
const plain = (run) => async () => ({ run, stop: async () => {} });

const tools = {
  "Downriver, 16 connections": plain(program(FETCH, [url, file, "16"])),
  "Downriver, 8 connections (default)": plain(program(FETCH, [url, file, "8"])),
  curl: plain(program("curl.exe", ["-s", "-o", file, url])),
  Chrome: browser("C:/Program Files/Google/Chrome/Application/chrome.exe"),
  Edge: browser("C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"),
};

for (test of CASES) {
  const speeds = Object.fromEntries(Object.keys(tools).map((name) => [name, []]));
  for (let round = 0; round < ROUNDS; round++) {
    for (const [name, prepare] of Object.entries(tools)) {
      const tool = await prepare();
      const start = performance.now();
      await tool.run();
      const seconds = (performance.now() - start) / 1000;
      if (fs.statSync(file).size !== test.size) throw new Error(`${name} didn't finish the file`);
      speeds[name].push(test.size / MB / seconds);
      await tool.stop();
      for (const f of fs.readdirSync(folder)) fs.rmSync(path.join(folder, f), { force: true });
    }
  }
  console.log(`\n${test.name}, on a 60 MB/s line (MB/s)`);
  for (const [name, all] of Object.entries(speeds)) {
    const sorted = all.toSorted((a, b) => a - b);
    const rounds = all.map((s) => s.toFixed(1)).join(", ");
    console.log(`  ${name.padEnd(36)} ${sorted[ROUNDS >> 1].toFixed(1).padStart(5)}   (rounds: ${rounds})`);
  }
}
fs.rmSync(folder, { recursive: true, force: true });
process.exit(0);
