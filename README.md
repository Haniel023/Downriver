<div align="center">

<img src="docs/hero.png" alt="Downriver, a download manager for Windows, showing a list of downloads" width="100%">

### Your browser downloads with one connection. Downriver uses up to 16.

**On sites that limit each connection, that's over 7 times faster than Chrome or Edge as installed, and up to 11 times with 16 connections.**<br>Free and open source. No ads, no account.

<a href="https://github.com/Haniel023/Downriver/releases/latest/download/Downriver-Setup.exe"><img src="docs/download.svg" alt="Download for Windows" height="56"></a>

2 MB installer · Windows 10 and 11 · Chrome and Edge

[![Release](https://img.shields.io/github/v/release/Haniel023/Downriver?color=0b5c63&label=release)](https://github.com/Haniel023/Downriver/releases/latest)
[![Tests](https://github.com/Haniel023/Downriver/actions/workflows/tests.yml/badge.svg)](https://github.com/Haniel023/Downriver/actions/workflows/tests.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-0b5c63)](LICENSE)

</div>

## See it work

<p align="center"><img src="docs/demo.gif" alt="Clicking a download in the browser opens Downriver's save window, then eight connections fill the file until it finishes" width="820"></p>

Click a download as you always do. Downriver asks where it should go, splits the file across several connections, and tells you when it's done.

## Why people switch

| | |
|---|---|
| ⚡ **Faster where it counts** | Many sites limit the speed of each connection. Downriver opens up to 16 and puts the file together as it arrives. |
| 🪶 **Barely there** | About 10 MB of memory while downloading from the system tray. |
| ⏯️ **Never start over** | Lost the internet or restarted the PC? Downriver carries on by itself where it left off, if the site allows resuming. |
| 🔗 **Expired link? No problem** | Give Downriver a new link to the same file and it keeps the part you already have. |
| 📋 **Many at once** | Paste a list of links and download them all, now or on schedule. |
| 🌙 **Downloads while you sleep** | Put big files on a schedule, such as midnight to 6 AM. |
| 🎚️ **Leaves room for others** | Set a speed limit, and turn it on and off from the tray. |
| 🎬 **Saves streaming videos** | Pick a quality and get one MP4, with picture and sound together and nothing re-encoded. |
| 🗂️ **Tidy by itself** | Videos, music, documents and programs each go to their own folder. |
| 🛡️ **Careful with files** | Your antivirus checks every finished file, and disguised programs like `invoice.pdf.exe` get a warning. |
| 💚 **Free, for real** | Open source under the MIT license. No ads, no trial, no account, no tracking. |

## How fast is it?

We downloaded the same files with every tool, from a server that treats them all alike on a 60 MB/s line.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/speed-dark.svg">
  <img src="docs/speed-light.svg" alt="Bar chart of download speeds. The numbers are in the table below." width="100%">
</picture>

| | Site limits each connection to 5 MB/s | Site has no limit |
|---|---|---|
| **Downriver, 16 connections** | **56.6 MB/s** | 58.2 MB/s |
| **Downriver, 8 connections (default)** | **38.3 MB/s** | 57.9 MB/s |
| Chrome | 5.0 MB/s | 57.7 MB/s |
| Edge | 5.0 MB/s | 57.3 MB/s |
| curl (built into Windows) | 5.0 MB/s | 59.8 MB/s |

**What this means:** when a site limits each connection, more connections win by a wide margin. When it doesn't, your internet line is the limit and every tool is about equally fast. No download manager can beat your line, and we'd rather tell you.

<details>
<summary><b>How we measured</b></summary>

<br>

Each number is the middle one of three rounds, with the tools taking turns, on a Ryzen 7 5700X PC with Windows 11. The server ran on the same PC and enforced the speed limits, with a 30 ms delay per request to stand in for distance. Real sites vary. Downriver was measured through its download engine, without the window. We haven't measured other download managers, so we make no claims about them.

Run it yourself with [`bench/compare.mjs`](bench/compare.mjs).

</details>

### Light on your PC

| Downriver is… | Memory |
|---|---|
| waiting in the system tray | **9 MB** |
| downloading from the system tray | **10 MB** |
| open in its window | 205 MB |

The window uses the web engine built into Windows. Close it and that memory is freed, while your downloads keep going.

## A closer look

<table>
  <tr>
    <td width="50%"><img src="docs/save.png" alt="The save window for a video, with name, quality, category and folder"></td>
    <td width="50%"><img src="docs/details.png" alt="The progress window in dark mode, listing eight connections"></td>
  </tr>
  <tr>
    <td align="center"><b>Choose quality, name and folder</b></td>
    <td align="center"><b>Watch every connection, in light or dark</b></td>
  </tr>
</table>

<p align="center"><sub>The pictures and the animation show the real interface with sample downloads.</sub></p>

## Get started

1. **[Download the installer](https://github.com/Haniel023/Downriver/releases/latest/download/Downriver-Setup.exe)** and run it. It needs no administrator rights.
2. Open Downriver and choose **Set up extension**. It guides you through adding the extension to Chrome or Edge.
3. Download something.

> [!NOTE]
> Downriver is new and its installer isn't signed yet, so Windows may show "Windows protected your PC". Choose **More info**, then **Run anyway**. Every release is [built by GitHub from the code you see here](https://github.com/Haniel023/Downriver/actions/workflows/release.yml), and comes with a checksum so you can check the file first.

### Saving videos

<p align="center"><img src="docs/popup.png" alt="The extension's menu listing a video found on the page" width="560"></p>

Play a video, and the Downriver button in your browser shows a ▶ mark. Click it, then **Download**.

It works with ordinary video files and with most HLS and DASH streams. You can also paste the address of an `.m3u8` or `.mpd` playlist into the app.

Downriver doesn't save copy-protected, encrypted or live videos, or anything from YouTube, whose terms don't allow it. Please only download what you have the right to keep.

## Questions

<details>
<summary><b>Why do I have to add the extension myself?</b></summary>

<br>

Chrome and Edge only let installers add extensions from their own stores, and ours isn't there yet. Downriver includes the extension and walks you through it once.

</details>

<details>
<summary><b>What does the extension do with my data?</b></summary>

<br>

It stays on your PC. For sites that need a sign-in, the extension hands that site's cookies to the app so it can fetch your file. They are only sent to the site they belong to, are stored encrypted, and are deleted when the download finishes or is removed.

</details>

<details>
<summary><b>Can I keep some downloads in the browser?</b></summary>

<br>

Yes. The extension's button turns Downriver off for one site or everywhere. If Downriver can't fetch a file, for example from a link that works only once, the browser keeps the download.

</details>

<details>
<summary><b>How do scheduled downloads work?</b></summary>

<br>

Choose the hours in Settings, then use **Schedule download** in the main window. You can also tick **Download on schedule** whenever you add a download. Downriver has to be running, and the system tray is enough. It can open there by itself when Windows starts, if you turn that on in Settings. It asks Windows to wake a sleeping PC for the schedule, but some PCs don't allow that, and it can't turn on one that is shut down.

</details>

<details>
<summary><b>My download stopped because its link expired. Do I lose what I have?</b></summary>

<br>

Usually not. Start the download again on the website, and Downriver offers to continue the one you have. Or copy a new link, and choose **New link** in the download's details. Downriver compares the two files first, so it never mixes different ones. The site has to allow resuming.

</details>

<details>
<summary><b>How do I update or uninstall?</b></summary>

<br>

Downriver tells you when there's a new version. Choose **Update** and it installs itself, opens again and continues your downloads. From version 0.4.0 on, the browser extension updates itself along with it, as long as Developer mode stays on in your browser's extensions page. Version 0.1.0 doesn't update itself yet, so run the newer installer once.

Only updates signed with Downriver's own key are installed. To look for new versions, the app asks GitHub every few hours and when you open its window. It sends nothing about you or your downloads. You can turn that off in Settings.

To uninstall, use **Installed apps** in Windows Settings.

</details>

Found a problem or have an idea? [Open an issue](https://github.com/Haniel023/Downriver/issues). If Downriver saves you time, a ⭐ helps others find it.

## Build it yourself

Downriver is made with [Tauri](https://tauri.app), Rust and React. You need Node.js, Rust and the Microsoft C++ Build Tools.

```powershell
npm install
npm run tauri dev      # run it while you work on it
npm run tauri build    # make the installer, in target/release/bundle/nsis
cargo test -p downriver-engine -p downriver-manager
```

| Folder | What's in it |
|---|---|
| `crates/engine` | The download engine and video support |
| `crates/manager` | The download list, queue and settings |
| `src-tauri` | The desktop app, and the helper browsers use to reach it |
| `src` | The interface |
| `extension` | The Chrome and Edge extension |
| `bench` | The speed comparison |

Set `DOWNRIVER_DATA_DIR` to keep the download list somewhere else while testing.

## License

[MIT](LICENSE)
