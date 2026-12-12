<p align="center">
  <img src="assets/hdm-banner.svg" alt="HDM — Hyper Download Manager" width="100%" />
</p>

<p align="center">
  <strong>Hyper Download Manager (HDM)</strong> — A modern, open-source, high-speed multi-connection download manager and adaptive small-file transfer accelerator built with <strong>Rust</strong>, <strong>Tauri v2</strong>, and <strong>React + TypeScript</strong>.
</p>

---

## Highlights

- **Async Multi-Connection HTTP/1.1 & HTTP/2 Engine**: Splits files into up to 32 concurrent byte-range chunks with pre-allocation, disjoint offset writes, automatic retries, true Pause & Resume, dynamic global speed limiter, and atomic JSON state persistence across restarts.
- **HDM TurboCopy (Adaptive Multi-Thread Small-File Transfer)**: Decoupled multi-reader RAM-buffered pipeline (`auto` with Windows `GetDriveTypeW` removable-drive detection, `ssd`, `removable`, and `burst_tar` POSIX USTAR 0%-store sequential archiver) with optional SHA-256 read-back verification and built-in 1,000-file benchmark.
- **Native Media & Stream Support (`yt-dlp`)**: Download HLS (`.m3u8`), DASH (`.mpd`), YouTube, Vimeo, Twitch, TikTok, and more with live progress streaming and shell-free argument-safe execution.
- **Built-in Cryptographic Integrity Verification**: Single-pass streaming SHA-256 & MD5 hashing with instant match/mismatch badges against expected checksums.
- **Chrome & Edge Manifest V3 Extension**: Automatic download interception, context menus, and per-tab HLS/DASH/video/audio media sniffer paired over an authenticated localhost-only WebSocket bridge.
- **Apple HIG Liquid Glass UI + 4 Languages**: Dark & Light themes, real-time 60-tick throughput sparkline, per-chunk visual progress bars, tabular numerals (`tnum`), and live-switchable **English (`en`)**, **Vietnamese (`vi`)**, **Japanese (`ja`)**, and **Simplified Chinese (`zh`)**.

---

## HDM vs. IDM Comparison

| Feature | HDM (Hyper Download Manager) | IDM (Internet Download Manager) |
|---|---|---|
| **License & Cost** | Free & Open Source | Paid proprietary ($24.95+) |
| **Core Runtime** | Rust (`tokio` + `reqwest`) + Tauri v2 | Legacy Win32 C++ |
| **Multi-Connection Acceleration** | Up to 32 concurrent HTTP/1.1 & HTTP/2 range chunks | Up to 32 connections |
| **Per-Chunk Live Visualizer** | Real-time segmented chunk progress bar + Inspector table | Basic progress bars |
| **Pause & Resume + Crash Recovery** | Atomic state persistence (`state.json`), seamless resume | Supported |
| **Media / HLS / DASH / YouTube** | Native `yt-dlp` pipeline + MV3 browser media sniffer | Built-in sniffer (often breaks on encrypted streams) |
| **Built-in SHA-256 & MD5 Verifier** | Single-pass streaming hash + expected checksum match | Not built-in |
| **Adaptive Small-File Copy (TurboCopy)** | Built-in (`auto`, `ssd`, `removable`, `burst_tar` USTAR) | Not available |
| **Browser Integration Security** | Localhost-only (`127.0.0.1`) WS + 64-char constant-time token | Native messaging host |
| **UI & Themes** | Liquid Glass Dark & Light themes, 60-tick speed graph | Classic Windows 98/XP era UI |
| **Multi-Language UI** | Live switchable `en`, `vi`, `ja`, `zh` | Separate language packs |

---

## Architecture Overview

```text
┌─────────────────────────────────────────────────────────────────────────┐
│                       HDM Desktop App (Tauri v2)                        │
├───────────────────────────────────┬─────────────────────────────────────┤
│   Frontend (React + TypeScript)   │      Backend (Rust + Tokio)         │
│  • Liquid Glass UI & Dark/Light   │  • engine.rs: Async HTTP Range      │
│  • 60-tick SVG Speed Sparkline    │    chunked downloader + rate limit  │
│  • Per-Chunk Bar & Inspector      │  • ytdlp.rs: Shell-free yt-dlp      │
│  • TurboCopy Panel & Benchmark    │  • hasher.rs: Streaming SHA256/MD5  │
│  • 4-Language i18n (vi/en/ja/zh)  │  • turbocopy.rs: Decoupled N->M     │
│                                   │    RAM-buffered copy + USTAR tar    │
│           Tauri v2 IPC            │  • storage.rs: Atomic JSON state    │
│    (15 commands + 3 events) ◄────►│  • ws_bridge.rs: 127.0.0.1 WS       │
└───────────────────────────────────┴──────────────────▲──────────────────┘
                                                       │ ws://127.0.0.1:45890
                                                       │ Auth Token (64-hex)
                                    ┌──────────────────┴──────────────────┐
                                    │ Chrome / Edge MV3 Extension         │
                                    │ • Auto-intercept downloads          │
                                    │ • Context menus (Link / Media)      │
                                    │ • HLS/DASH/Video/Audio sniffer      │
                                    └─────────────────────────────────────┘
```

### HDM TurboCopy Benchmark (Empirical)

Running the built-in **1,000 Small-File Benchmark** (`4 KiB – 32 KiB`, 17.59 MiB across 10 directories) via `cargo test`:

| Pipeline | Elapsed Time | Throughput | Integrity Check |
|---|---:|---:|:---:|
| 1-Thread Sequential (`std::fs::copy`) | ~1,357 ms | ~12.96 MB/s | — |
| **HDM TurboCopy (12 Readers → RAM Buffer → 8 Writers)** | **~932 ms** | **~18.86 MB/s (1.46×)** | **100% Byte-Verified** |

*(Actual numbers vary by SSD/NVMe/SD hardware; run the live benchmark anytime inside the **TurboCopy** tab.)*

---

## Security Architecture

- **Strict URL Scheme Validation**: Only `http://` and `https://` URLs with valid hosts are accepted; `file://`, `javascript:`, `ftp://`, `data:`, and CLI-flag payloads (`--exec=...`) are rejected.
- **Path Traversal & Reserved-Name Protection**: Download filenames and auto-categorized subdirectories are strictly sanitized/allowlisted against `..`, `/`, `\`, control characters, and Windows reserved device names (`CON`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`). TurboCopy rejects symlinks, `..` components, and destination-inside-source recursion.
- **Localhost-Only Authenticated WebSocket Bridge**: Binds strictly to `127.0.0.1` (never `0.0.0.0`), requires a 64-character hex token handshake within 10 seconds using constant-time byte comparison.
- **Command-Injection-Safe `yt-dlp` Execution**: Invokes `yt-dlp` directly via `tokio::process::Command` (zero shell), separates options from the URL with `--`, strips CR/LF/NUL from custom headers, and hides console windows on Windows (`CREATE_NO_WINDOW`).

---

## Prerequisites

- **Node.js** 18+ and **npm**
- **Rust** toolchain (`rustc` + `cargo`) via [rustup](https://rustup.rs/)
- **Windows**: WebView2 Runtime (pre-installed on Windows 10/11) and NSIS (bundled automatically by Tauri)
- **Optional (Media Downloads)**: [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) available in your system `PATH`

---

## Build & Installation

### 1. Install Frontend Dependencies

```powershell
npm install
```

### 2. Development Mode

```powershell
npm run tauri dev
```

### 3. Run Unit & End-to-End Tests

```powershell
npm run build
cd src-tauri
cargo test --lib -- --nocapture
```

### 4. Production Build (Windows Executable & NSIS Installer)

```powershell
npm run tauri build
```

Artifacts produced:
- Standalone executable: `src-tauri/target/release/hdm.exe`
- Windows NSIS installer: `src-tauri/target/release/bundle/nsis/HDM_1.0.0_x64-setup.exe`

---

## Chrome / Edge Browser Extension Setup

1. Open **HDM** desktop app and click the **Bridge Status** pill in the top toolbar (or open **Settings**) to copy your **WS Auth Token** (default port `45890`).
2. Open Chrome (`chrome://extensions`) or Microsoft Edge (`edge://extensions`).
3. Enable **Developer mode** (top-right toggle).
4. Click **Load unpacked** and select the `extension/` folder inside this repository (`g:\HDM\extension`).
5. Pin the **HDM** extension icon, click it, paste your **Auth Token**, and click **Save & Connect**.
6. Once the status dot turns green (**Connected to HDM**):
   - Matching browser downloads are automatically intercepted and accelerated by HDM.
   - Right-click any link, video, or audio element and choose **Download with HDM** or **Download Media with HDM (yt-dlp)**.
   - Open the popup on any media page to see detected HLS/DASH/video/audio streams and send them to HDM in 1 click.

---

## License

MIT License.
