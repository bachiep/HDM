<p align="center">
  <img src="assets/hdm-banner.svg" alt="HDM — Hyper Download Manager" width="100%" />
</p>

<p align="center">
  <strong>Hyper Download Manager (HDM) v4.5.0</strong> — A clean, instant, Zero-WebView2 hot-path open-source multi-connection download manager, Pro Media Studio, and adaptive small-file transfer accelerator built with <strong>Rust</strong>, <strong>Win32 Native UI</strong>, and <strong>Tauri v2</strong>.
</p>

---

## Quick Download & Install (GitHub Releases)

Download the pre-built Windows 64-bit installer and Chrome/Edge MV3 extension directly from **[GitHub Releases](https://github.com/bachiep/HDM/releases/latest)**:

- **Desktop App (Windows 10/11 x64)**: `HDM_4.5.0_x64-setup.exe` (NSIS installer — registers Native Messaging host `com.bachiep.hdm`, `.ef2` download list association, and Windows Explorer TurboCopy menu automatically).
- **Browser Extension (Edge / Chrome MV3)**: `HDM-Extension-v4.5.0.zip` (unzip and load via **Load unpacked** — zero-config automatic pairing).

---

## Highlights (v4.5.0 — Zero-WebView2 Hot-Path & Native Win32 Dialogs)

- **Zero-WebView2 Background Idle (`0` `msedgewebview2.exe`, `~2–6 MB` RAM, `0.00%` CPU)**: Eliminates hidden WebView2 standby windows completely on Windows. Sitting in the system tray runs only the native Rust `hdm.exe` daemon — lighter than IDM itself while staying ready for instant `0 ms` browser captures.
- **Native Win32 "Download File Info" Dialog (`native_ui.rs`)**: Pops up in **`< 5 ms`** with **0 WebView2 processes**, Win11 Dark/Light titlebar (`DwmSetWindowAttribute`), High-DPI scaling, 8-language UTF-16 i18n, IDM prefetch-while-confirm, speculative YouTube Innertube quality/subtitle/trim picker (`~144 ms`), native OS folder picker (`rfd`), duplicate/HTML-trap warnings, and 1-click handoff to WebView2 for specialized Playlist checklists or remote ZIP previews.
- **Native Win32 "Download Progress" & "Download Complete" Dialog (`native_ui.rs`)**: Pops up in **`< 3 ms`** with 3 IDM tabs (*Download status*, *Speed Limiter*, *Options*), flicker-free double-buffered GDI progress & multi-chunk segmented visualizer, per-connection `SysListView32` table with `Hide/Show details`, automatic `KillTimer` (`0%` CPU when paused/completed/error), and compact **Download Complete** screen with `Open` (BH-10 script safety guard), `Open Folder`, and `Close`.
- **On-Demand Trimmed WebView2 Dashboard (`lib.rs`)**: Main Dashboard, 6-Tab Pro Media Studio, and TurboCopy open on demand with trimmed Edge WebView2 browser flags (`--disable-background-networking`, `--disable-component-update`, `--disable-sync`, sidebar/PDF/Translate disabled) and cleanly release WebView2 memory when closed back to the system tray.

## Highlights (v4.4.1 — Zero-Idle-Waste Background Optimization)

- **0.00% Idle CPU/GPU in Background (`StandaloneConfirmWindow.tsx`, `StandaloneProgressWindow.tsx`)**: Hidden standby pool windows render completely empty (`return null`) while waiting, eliminating hidden 60 FPS `.spin` CSS compositor burn (cut idle background CPU/GPU from ~51% down to ~0%).
- **Lazy Main Window + On-Demand Progress Pool + Win32 Working Set Trim (`tauri.conf.json`, `lib.rs`)**: Background tray mode keeps only 1 lightweight blank standby `confirm-pool` WebView2 (destroying `main` when minimized to tray and only pre-warming `progress-pool` while a Confirm dialog is open), cutting idle WebView2 RAM by >50% while keeping `< 30 ms` Confirm and Progress popups.
- **0-Wakeup Idle Rust Backend (`engine.rs`, `clipboard.rs`)**: Metrics, scheduler, and sync loops sleep on `tokio::sync::Notify` when inactive (`0` wakeups/sec); clipboard watcher uses Win32 `GetClipboardSequenceNumber()` (~50 ns, zero `OpenClipboard` or thread-pool spawns when unchanged or in tray).
- **0-Overhead Browser Content Script (`extension/content.js`)**: Eliminates fixed 1.2s polling and broad DOM mutation scans on non-video tabs/iframes so the MV3 Service Worker sleeps cleanly.

## Highlights (v4.4.0)

- **Pure-Rust YouTube Innertube Fast Resolver & 8-Conn Direct Adaptive Download (`ytdlp.rs`, `engine.rs`)**: Probes YouTube videos (144p–4K 2160p, audio, captions, exact byte sizes) in **~170 ms** instead of ~7.2 s (`yt-dlp` cold unpack + EJS), caches direct Range-capable streams, downloads via HDM's 8-connection engine with zero-reencode M4A `-c:a copy` muxing, and falls back seamlessly to `yt-dlp` on login/age-gated/special jobs.
- **Pre-Warmed Progress Window Pool & Instant Start Download (`prompts.rs`, `lib.rs`, `StandaloneProgressWindow.tsx`, `StandaloneConfirmWindow.tsx`)**: Pre-warms a standby `progress-pool` WebView2 window alongside `confirm-pool` and moves `state.json` writes off the click critical path so clicking **Start Download** transitions in `< 30 ms`.
- **IDM-Grade Browser Link & Media Capture (`extension/manifest.json`, `extension/background.js`, `extension/content.js`)**: Enables `all_frames: true` for embedded `<iframe>` players, adds MV3 `"extraHeaders"` for full `Cookie`/`Referer`/`Content-Disposition` capture, parses `Content-Range` for HTTP `206 Partial Content` videos, blocks `.ts`/`.m4s` segment noise from displacing master `.m3u8`/`.mpd` playlists, protects header/metadata caches from static image/CSS/JS eviction, pushes live `tab_media_updated` events to auto-reveal the video download button, and expands file interception to cover Office documents, unknown-size downloads, and small generic binaries.

## Highlights (v4.3.0)

- **IDM-Compatible CLI (`shell_ext.rs`, `lib.rs`)**: Supports `/d URL`, `/p path`, `/f filename`, `/a`, `/n`, `/s` flags in both cold start and `single_instance` forwarding.
- **Site Logins (Windows DPAPI Encrypted Vault) (`site_logins.rs`, `engine.rs`, `SettingsModal.tsx`)**: Store host-pattern credentials encrypted via Windows `CryptProtectData`, automatically injected as HTTP Basic Auth fallback without plaintext disk storage.
- **Synchronization Queue (`models.rs`, `engine.rs`, `SettingsModal.tsx`)**: Per-queue periodic `HEAD` checks (`Content-Length` / `Last-Modified`) with one-click *Sync Now* to refresh changed remote files.
- **TurboCopy Pause/Resume & Move Mode (`turbocopy.rs`, `TurboCopyPanel.tsx`)**: Pause/resume active transfers and optionally delete source files only after verified destination copy.
- **Site Grabber Wildcard Filters & Project Save/Load (`grabber.rs`, `SiteGrabberModal.tsx`)**: Wildcard `includePattern` / `excludePattern`, `sameHostOnly` enforcement, and persistent project presets.
- **Floating Drop Target, Event Sounds, Customizable Columns & Auto-Updater (`DropTargetWindow.tsx`, `sounds.ts`, `DownloadTable.tsx`, `Toolbar.tsx`, `SettingsModal.tsx`)**: Always-on-top drag-and-drop basket, WebAudio completion/error chimes, right-click table column toggles, and GitHub Releases update checker.

## Highlights (v4.2.0)

- **Unlimited Custom Queues & Per-Queue Concurrency (`models.rs`, `engine.rs`, `Sidebar.tsx`, `Toolbar.tsx`, `DownloadTable.tsx`, `SettingsModal.tsx`)**: Create unlimited custom queues (e.g., *Main Queue*, *Secondary Queue*, *Night Sync*), each with its own simultaneous-file limit (`maxConcurrent`), filterable directly from the Sidebar tree and selectable in the right-click context menu.
- **Per-Server Connection Limits + Automatic Learning (`engine.rs`, `SettingsModal.tsx`)**: Configure exact or wildcard (`*.example.com`) connection caps per host, plus automatic learning (`learnedHostLimits`) whenever a server refuses extra connections with HTTP `503`/`429` — HDM remembers and avoids hammering that server on future downloads.
- **Rolling Download Quota (`engine.rs`, `SettingsModal.tsx`)**: IDM-style volume cap (`Max MB` per `N hours`) that automatically pauses transfers when reached and resumes as old traffic exits the rolling window.
- **Douyin Photo-Carousel (`/note/`) Support (`ytdlp.rs`)**: Automatically detects and extracts full-resolution Douyin image galleries into batch-downloadable playlist entries without cookies or third-party APIs (with SSRF loopback/private-IP filtering).

## Highlights (v4.1.0)

- **Download engine reliability, the IDM way (`v4.1.0`)** — each item verified by real TCP fault-injection tests (and the same tests fail on v4.0.0):
  - **Starts downloading while the "Download File Info" dialog is open** (IDM option *Start download immediately while showing Download File Info dialog*, on by default): the transfer runs hidden into a `.hdmpart` staging file, *Start Download* adopts it (moved to the chosen name/folder on completion), *Cancel* deletes it.
  - **A server that limits connections no longer fails the download**: connections rejected with 503/429 or dropped hand their remaining range to healthy connections (orphan-range adoption + recovery rounds).
  - **Stalled connections are detected** (no data for 25 s) and reconnected at the exact offset instead of hanging forever.
  - **Non-resumable (single-stream) downloads retry** with `Range: bytes=N-`, or restart from zero when the server ignores ranges, instead of failing on the first drop.
  - **One round-trip probe** (`GET Range: bytes=0-0`, HEAD only as fallback) cached between the dialog and the engine start; progress is published every 1 MiB / 200 ms instead of taking the global lock per packet.
- **Native Douyin downloads** (`ytdlp.rs`): resolves Douyin links (incl. `v.douyin.com` short links and `modal_id`) from the public share page to the **watermark-free 1080p MP4**, without browser cookies or any third-party signing service, then downloads it with the multi-connection engine.
- **TurboCopy, robocopy-grade** (`turbocopy.rs`): preserves file modified time, **skips identical files on re-runs** (size + time, 2 s FAT tolerance), *If file exists* policy (skip identical / overwrite / skip existing), **a locked or unreadable file is reported and skipped instead of aborting the whole copy**, live instant speed + ETA, failed-file list with one-click **Retry**, and Explorer multi-file paste now uses the same parallel AIMD pipeline (it was a single-threaded loop).

## Highlights (v4.0.0)

- **Complete IDM Parity & Power-User Upgrade (`v4.0.0`)**:
  - **Multi-Select Bulk Operations & Multi-Queue (`DownloadTable.tsx`, `Toolbar.tsx`, `App.tsx`, `engine.rs`)**: `Ctrl+Click`, `Shift+Click`, `Ctrl+A`, `Escape` selection with bulk Resume/Pause/Delete/Queue assignment; full **Main Queue** + **Secondary Queue (`Q2`)** with Start/Stop Secondary Queue controls.
  - **Per-Category Custom Save Folders (`models.rs`, `engine.rs`, `SettingsModal.tsx`, `StandaloneConfirmWindow.tsx`)**: Configure dedicated save directories for `Archives`, `Documents`, `Audio`, `Programs`, `Videos`, and `Other` — automatically honored by both the engine and the standalone confirm dialog.
  - **Live SVG Speed Sparkline & Persisted `Open File on Complete` (`StandaloneProgressWindow.tsx`)**: Real-time transfer-rate graph with peak speed readout in the standalone progress dialog.
  - **Pro Media Studio Live FFmpeg Progress & Cancel (`media_tools.rs`, `MediaToolsPanel.tsx`)**: Streams `-nostats -progress pipe:1` progress (`%`, speed, elapsed time) and supports instant process-tree cancellation (`cancel_media_tool_job`).
  - **TurboCopy Controls (`turbocopy.rs`, `TurboCopyPanel.tsx`)**: 1-click **Open Folder** on every transfer card and **Clear Finished** button for completed/cancelled/failed jobs.
  - **MV3 Extension Popup Upgrade (`extension/popup.*`, `extension/background.js`)**: 1-click **Enable/Exclude on this site**, **Detected Media Streams** list with 1-click Download / Send All, collapsible **Intercepted File Types** editor, and **All Links** batch grabber button.

- **Production Completion & Instant Standalone Dialogs (`v3.3.2`)**:
  - **Route-Level Code-Splitting (`vite.config.ts`, `main.tsx`, `App.tsx`)**: Lazy-loads standalone IDM confirm/progress dialogs and secondary panels (`MediaToolsPanel`, `TurboCopyPanel`, `SettingsModal`, `BatchImportModal`, `SiteGrabberModal`, `ZipPreviewModal`, `DownloadPropertiesModal`) with vendor chunk splitting (`vendor-react`, `vendor-tauri`, `vendor-icons`) — zero `> 500 kB` warnings and 3×–4× lighter pre-warmed WebView2 dialogs.
  - **Native Windows `.ef2` File Association (`tauri.conf.json`, `shell_ext.rs`, `lib.rs`)**: Double-clicking any IDM `.ef2` export list in Windows Explorer opens HDM's interactive batch checklist automatically.
  - **Non-Blocking `OnceLock` Node EJS Detection (`ytdlp.rs`)**: Caches Node.js runtime discovery (`PATH`, `NVM_SYMLINK`, `Program Files\nodejs`) once per process instead of blocking Tokio worker threads.
  - **Open-Source Release & CI (`LICENSE`, `.github/workflows/ci.yml`)**: Standard MIT `LICENSE`, automated Windows CI (`node --check`, `tsc && vite build`, `cargo test --lib`), and official GitHub Release artifacts.

- **Security & Reliability Hardening (`v3.2.1` `/bughunter` Audit `BH-15`–`BH-21`)**:
  - **Cross-Domain Batch Cookie Isolation (`BH-15`)**: `BatchImportModal.tsx` and `extension/background.js` strip `Cookie`/`Authorization` and trim `Referer` to origin for cross-domain links in `add_batch_links`, with PSL-aware shared-hosting isolation (`github.io`, `pages.dev`, `s3.amazonaws.com`, etc.).
  - **Pre-Completion Windows Defender Gate (`BH-16`)**: `engine.rs` runs `auto_hash` and `scan_file_with_defender` under `"verifying"` status *before* transitioning to `"completed"` and scrubs sensitive headers on all completion branches; `StandaloneProgressWindow.tsx` ignores initial-mount `"completed"` snapshots for `openOnComplete`.
  - **Bounded Streaming & Strict `206` Range Enforcement (`BH-17`)**: `zip_preview::fetch_range`, `engine::fetch_segment` (`64 B` key cap, `128 MiB` segment cap, mandatory HTTP `206` on `#EXT-X-BYTERANGE`), and `ytdlp::resolve_tikwm_fallback` (`512 KiB` cap) stream responses with strict byte caps to prevent OOM DoS.
  - **SSRF Hardening Across Crawler, Batch WS & TikWM (`BH-18`)**: Rejects link-local/cloud-metadata/private-IP URLs in `grabber.rs` (`<base href>` + links), `ws_bridge.rs` (`sanitize_batch_links`), and `ytdlp.rs` (`resolve_tikwm_fallback`).
  - **TikTok/Douyin Download Fallback Parity (`BH-19`)**: Wired `resolve_tikwm_fallback` into `resolve_adaptive_streams` and audio-only `run_media_download`.
  - **Windows Shell Execution Guard & NTFS Rename Safety (`BH-20`)**: Expanded `is_dangerous_script_or_shortcut` with `.url`, `.settingcontent-ms`, `.library-ms`, `.searchconnector-ms`, `.inf`, `.scf`, `.chm`, `.xsl`; fixed NTFS case-only renames and protected paused adaptive `.hdm_` temp files in `rename_download_file`.
  - **BiDi RLO Sanitization & RFC 8216 HLS Edge Cases (`BH-21`)**: Strips `U+202E` BiDi override characters in `zip_preview.rs` and `sanitize_filename`, tracks `#EXT-X-BYTERANGE` offsets per-URI, and preserves `init_crypto` for encrypted `#EXT-X-MAP` segments.

- **1:1 IDM 6.43 + XGetter 1.8.11 Parity Upgrades**:
  - **Pure-Rust HLS `AES-128` (`#EXT-X-KEY`) & `#EXT-X-BYTERANGE` (`media_parser.rs`, `engine.rs`)**: FIPS-197 AES-128-CBC + PKCS#7 segment decryption with key rotation & IV parsing, byte-range `Range` fetches, and SSRF validation of key URIs.
  - **Remote & Local `.zip` Archive Preview (`zip_preview.rs`, `ZipPreviewModal.tsx`)**: Inspects local `.zip` files and remote `.zip` URLs via HTTP `Range` EoCD / ZIP64 / Central Directory parsing (`File Name | Packed | Size | Modified`, search filter, 500-entry cap) directly from `Download File Info` (`Preview`), table context menu, and `Properties`.
  - **IDM `IDMGetAll` Selected & All-Page Link Capture + `DwnlSelPanel` (`background.js`, `content.js`, `BatchImportModal.tsx`)**: Right-click **Download selected links with HDM** / **Download all links with HDM** extracts HTTP(S) links into an interactive category/extension checklist; floating video pill adds a compact `▾` multi-stream selector (`get_tab_media_list`).
  - **Zero-Noise `defexclist` & Zero `ERR_CONNECTION_REFUSED` (`background.js`)**: Checks `pingNativeHostRunning()` before opening WebSocket, excludes Widevine/OpenH264/Windows Update/WhatsApp/YouTube UI sounds/Overleaf preview PDFs, and ignores non-manifest media `< 100 KB`.
  - **Server `Last-Modified`, Optional Defender Scan, Rename, Cleanup & TikTok Fallback**: Preserves server `Last-Modified` timestamps, supports optional `MpCmdRun.exe` scan on completion, inline file **Rename…**, **Clean Missing Files**, TikTok/Douyin no-watermark `tikwm` fallback, and `.ass`/`.lrc` subtitle conversion with `offset_ms` shifting.

- **Instant `0 ms` Browser Takeover & `< 30 ms` Pre-Warmed IDM Dialogs (`background.js`, `native_host.rs`, `prompts.rs`)**:
  - **Synchronous `0 ms` Interception**: Suppresses the Edge/Chrome downloads bubble (`downloads.ui`), cancels and erases browser downloads on the first tick before any `await`, captures `totalBytes` + `webRequest` LRU headers (`Content-Length`, `Content-Type`, RFC 5987 `Content-Disposition`), parses S3 / Cloudflare R2 / ZeroFS signed query-param filenames (`response-content-disposition`, `rscd`, `filename`) and 302 redirects, forwards session cookies (`chrome.cookies.getAll`), and supports `Alt+Click` 3-second bypass.
  - **Pre-Warmed Standby Window & Persistent Native Host Bridge**: Keeps a hidden `confirm-pool-*` WebView2 dialog ready for `< 30 ms` pop-up without flashing the main window; `hdm.exe --native-host` uses `35 ms` cold-wake polling and a persistent authenticated WebSocket connection (`CachedBridgeWs`) with automatic token-sync retry.
  - **1:1 Classic IDM Clean UI**: Compact 4-field **Download File Info (`540×296` / `540×348` for media)** with collapsible **Advanced options**, **Download Progress (`560×460` / `560×285`)** with formatted per-connection byte progress, **Download Complete (`560×255`)**, **5-Tab Options** dialog, direct **`Ctrl+V` / Drag-and-Drop URL & `.txt`/`.ef2` capture**, zero-noise Sidebar tree, Light-by-default + Dark theme, flat `256px` Extension popup, and 8-language localization (including live-synced Windows System Tray) aligned with `idm_vn.lng`.

- **High-Throughput Rust Engine (`engine.rs`, `gdrive.rs`, `ytdlp.rs`)**:
  - **HTTP/1.1 & HTTP/2 Adaptive-Window 8–32 Connection Engine**: Enabled with `.tcp_nodelay(true)`, `.tcp_keepalive(30s)`, `.http2_adaptive_window(true)`, dynamic work-stealing (`StealBoard`), 1.5s sliding-window speed/ETA, per-chunk exponential-backoff auto-retry (`429/500/502/503/504`), Windows disk-space pre-check (`GetDiskFreeSpaceExW`), HTML login-trap warning banner, and single-broadcast 250ms WebView2 IPC.
  - **Adaptive 8-Connection Video + Audio + FFmpeg Fast-Mux**: Resolves YouTube & 70+ sites (`--js-runtimes node`), downloads video & audio streams in parallel with 8 connections and preserves temp state across Pause/Resume, then fast-muxes with `-c:v copy -c:a aac -movflags +faststart`.
  - **SPA-Resilient Video Hover Button (`content.js`)**: Hover-only floating download button (auto-hides after 1.5s and in fullscreen) that cleanly resets on YouTube/Facebook/TikTok/X SPA `<video>` reuse (`yt-navigate-finish` / `popstate`) and never downloads bare homepages.

- **IDM Core Engine & Power-User Parity (Rounds 1–4)**:
  - **Per-Chunk Auto-Retry & Windows Disk-Space Pre-Check (`engine.rs`)**: Automatically retries transient network drops and HTTP `429/500/502/503/504` from exact byte offsets (`Range: bytes=<offset>-<end>`) with exponential backoff (`max_retries`, `retry_delay_secs`), and checks volume free space via `GetDiskFreeSpaceExW` before pre-allocating files.
  - **Duplicate Conflict Policy, Queues & Priority**: Configurable `duplicate_policy` (`rename`, `overwrite`, `skip`), `find_duplicate_download` notice in `Download File Info`, `Start Queue` / `Stop Queue`, `Move Up` / `Move Down` priority reordering, and `Delete All Completed` (`clear_completed_downloads`).
  - **Proxy / SOCKS5, Ephemeral Basic Auth, Custom User-Agent & Export/Import (`.txt` / `.ef2`)**: Validates `http://`, `https://`, `socks5://`, `socks5h://` proxies for both `reqwest` (`socks`) and `yt-dlp --proxy`, keeps `Authorization: Basic` credentials strictly in memory (never written to `state.json`), and exports/imports plain `.txt` and IDM `.ef2` lists.
  - **Wildcard Batch `[01-24]` / `[a-z]`, Search/Sort, Shortcuts & Properties Verifier**: Expands template sequences up to 200 URLs, adds sortable columns + instant search + keyboard shortcuts (`Ctrl+N`, `Ctrl+F`, `Delete`, `Space`, `Enter`), and right-click **Properties / Hash** (`DownloadPropertiesModal.tsx`).
  - **XGetter Video Depth**: Optional `--embed-metadata --embed-chapters`, `--embed-thumbnail`, `--sponsorblock-remove sponsor`, 1-click **Update yt-dlp** (`update_ytdlp_tool`), and **Video Transform / 9:16 Vertical Shorts Crop** (`transform_video`).

- **6-Tab Pro Media Studio (`MediaToolsPanel.tsx`, `MediaStudioExtraTabs.tsx`, `media_tools.rs`)**: Dedicated sidebar **TOOLS → Media Tools** workspace powered by local FFmpeg, `yt-dlp`, Windows SAPI, and pure Rust (every output has 1-click **Open Folder**):
  - **Convert**: Single or batch multi-file converter (`MP4/MKV/WEBM/MOV/AVI/MP3/M4A/WAV/FLAC/OGG/OPUS/GIF`), Resolution (`Original/4K/1080p/720p/480p`), Quality (`High/Balanced/Small`), live Encoder detection (`h264_nvenc`, `h264_qsv`, `h264_amf`, `libx264`), palette-optimized GIFs (`palettegen,paletteuse`), Audio Bitrate, and lossless `-c copy` Trim.
  - **Merge & Compress**: 1-click **Mux Video + Audio** (merges split `.f616.mp4` + `.f251.webm`), **Concat/Merge Videos** (2+ clips with reorder & `-c copy` fast path), and **Smart Compress** (Target Size `8 MB Discord` / `25 MB Mail` / `50 MB` / custom MB or `CRF 18–36` + scaling).
  - **Audio & TTS**: **Normalize Loudness** (`EBU R128 loudnorm`), **Adjust Volume** (`-24..+24 dB`), lossless **Mute Video** (`-c:v copy -an`), and offline **Windows SAPI Text-to-Speech** (`MP3`/`WAV`/`M4A` with voice & speed controls).
  - **Subtitles**: Standalone subtitle downloader (`yt-dlp --skip-download --write-subs`), pure-Rust `.srt` ↔ `.vtt` ↔ `.txt` converter, and **Burn Subtitles (Hardsub MP4)**.
  - **Channel / Playlist**: Paginated `Start–End` (`1–50`, up to `200`/page) loader with title search filter, selectable checklist, and quality presets.
  - **Inspector & Frame**: Instant `ffmpeg -i` metadata grid (Codec, Resolution, FPS, Duration, Bitrate, Audio, File Size) + **Extract Thumbnail Frame** (`PNG`/`JPG`).

- **1:1 Classic IDM "Download File Info" Dialog & Multi-Window Architecture**: Browser captures immediately pause the browser download while silently waking `--background` via Native Messaging (canceling/erasing Edge/Chrome with 0 bytes written), deduplicate by URL (`PromptStore::find_by_url`, max 5 concurrent confirm windows, Chromium history-replay & 3s URL dedup guards), and open a pixel-perfect zero-overflow 2-column **Download File Info (`560×365` / `560×475` for media)** dialog with right-side **File Type Icon + Tabular Size + Resume Capability Preview Card**, `Category`, `Description`, `Connections (1–32)`, `Speed Limit (KB/s)`, `Download Later`, and **Download Progress (`560×460` / `560×285` compact)** with live OS titlebar percentage updates.
- **Accurate Google Drive / CDN Probing (`engine.rs`, `gdrive.rs`)**: `probe_url` falls back to lightweight `GET Range: bytes=0-0` whenever `HEAD` omits `Content-Length`, `Accept-Ranges`, or `Content-Disposition` (resolving exact filenames and sizes for `drive.usercontent.google.com`, GitHub Releases, and CDNs).
- **Zero-Split Media Safety & `cookies.txt` Support (`ytdlp.rs`, `SettingsModal.tsx`)**: Prevents unmerged `.f616.mp4` + `.f251.webm` split files when FFmpeg is absent (`b[ext=mp4]/b` progressive fallback or actionable prompt), adds Netscape `cookies.txt` file picker (`file:<path>`) + live **Test Cookies** verification (`test_cookie_source`) with Chromium App-Bound Encryption detection.
- **Fast Stream-Copy Trim & Hardware Encoder Detection (`media_tools.rs`)**: `convert_local_media` automatically uses lossless `-c copy` stream-copy trimming (10×–50× faster) when input/output extensions match without audio re-encoding, and `get_available_encoders` detects `h264_nvenc`, `h264_qsv`, `h264_amf`, and `libx264`.
- **Google Drive Direct Multi-Connection Downloader (`gdrive.rs`)**: Automatically resolves `drive.google.com/file/d/<ID>`, `/open?id=`, and `/uc?id=` links to `drive.usercontent.google.com/download` (parsing virus-scan confirm/uuid interstitials and `Content-Disposition` filenames) and routes them straight through HDM's **8-connection HTTP Range engine**.
- **XGetter-Class Media Engine + YouTube EJS `--js-runtimes node` (`ytdlp.rs`)**: Auto-detects `node` on `PATH` and passes `--js-runtimes node` for YouTube 4K/8K & anti-throttle alongside `--trim-filenames 150` and `--socket-timeout 15`. Supports 70+ sites, **Quality** selector (`Best MP4 8-Conn`, `8K/4K/2K/1080p`, `Audio M4A/MP3`), **Subtitles**, **Video Trimming**, **Browser Cookie Auth**, and **1-Click Local FFmpeg Install** into `%LOCALAPPDATA%\HDM\bin\`.
- **Async Multi-Connection HTTP/1.1 & HTTP/2 Engine**: Splits files (including resolved progressive MP4 streams and Google Drive files) into up to 32 concurrent byte-range chunks with pre-allocation, disjoint offset writes, strict `206 Partial Content` range checks, 1.5s sliding-window live speed & ETA, dynamic work-stealing, per-download + global speed limits, true Pause & Resume, **Refresh Expired Link**, and atomic JSON state persistence.
- **Zero-Byte Output Guard & Real Video URL Resolution**: `content.js` resolves real `/watch?v=...`, `/shorts/...`, `/reel/...`, `/video/...`, `/status/...` links from feed cards (never bare homepages), while `ytdlp.rs`, `media_tools.rs`, and `engine.rs` reject bare homepages and verify a non-empty (`size > 0`) file exists on disk before marking any job completed.
- **Native Pure-Rust HLS & MPEG-DASH Downloader (`media_parser.rs`) + `yt-dlp`**: Parses HLS (`.m3u8` master/media playlists + `#EXT-X-MAP`) and DASH (`.mpd` `BaseURL`, `SegmentList`, `SegmentTemplate`) natively with 6 concurrent segment workers when `yt-dlp` is absent or bypassed.
- **Site Grabber (`grabber.rs`)**: Same-host HTML crawler (depth `1–2`, capped at 2 MiB/page and 500 resources) with category/extension filters and 1-click batch queueing.
- **Download Scheduler + System Tray + Windows Clipboard Watcher**: Local `HH:MM` active-window scheduler with post-completion actions (`notify`, `none`, `sleep`, `shutdown`), single-instance system tray (`Show HDM`, `Pause All`, `Resume All`, `Quit`, minimize-to-tray), and live clipboard URL detection banner.
- **HDM TurboCopy (AIMD Adaptive Multi-Thread Small-File Transfer)**: Decoupled multi-reader RAM-buffered pipeline (`auto` with Win32 `GetDriveTypeW` + `GetVolumeInformationW` FAT32/exFAT/NTFS detection and AIMD writer tuning `2..=12`, `ssd`, `removable`, and `burst_tar` POSIX USTAR 0%-store sequential archiver) + Windows Explorer HKCU context menu (`Transfer with HDM TurboCopy`).
- **Built-in Cryptographic Integrity Verification**: Single-pass streaming SHA-256 & MD5 hashing with instant match/mismatch badges against expected checksums.
- **Chrome & Edge Manifest V3 Extension (v3.3.2)**: Zero-error Native Messaging bridge with zero idle polling when HDM is closed, synchronous `0 ms` first-tick interception (`downloads.ui` suppression + `totalBytes` + S3/R2/ZeroFS query-param & 302 redirect detection), Chromium history-replay & `byExtensionId` guards, `Alt+Click` bypass, session cookie forwarding, Google Drive support, SPA-resilient hover video button, and flat `256px` Light/Dark popup.
- **Classic IDM Desktop UI + 8 Languages**: Clean Light (default) & Dark themes, 5-tab Options dialog, per-chunk visual progress bars, tabular numerals (`tnum`), and live-switchable **English (`en`)**, **Vietnamese (`vi`)**, **Japanese (`ja`)**, **Simplified Chinese (`zh`)**, **Korean (`ko`)**, **Spanish (`es`)**, **French (`fr`)**, and **German (`de`)**.

---

## HDM vs. IDM Comparison

| Feature | HDM (Hyper Download Manager) | IDM (Internet Download Manager) |
|---|---|---|
| **License & Cost** | Free & Open Source | Paid proprietary ($24.95+) |
| **Core Runtime** | Rust (`tokio` + `reqwest`) + Tauri v2 | Legacy Win32 C++ |
| **Multi-Connection Acceleration** | Up to 32 concurrent HTTP/1.1 & HTTP/2 range chunks | Up to 32 connections |
| **Per-Chunk Live Visualizer** | Real-time segmented chunk progress bar + Inspector table | Basic progress bars |
| **Refresh Expired Download Link** | Update URL/headers while keeping all partial bytes on disk | Supported |
| **Native HLS / DASH / YouTube** | Pure-Rust HLS/DASH segment engine + `yt-dlp` + MV3 sniffer | Built-in sniffer |
| **Site Grabber** | Same-host HTML crawler (depth 1–2, extension filters) | Supported |
| **Scheduler & Completion Actions** | Time-window scheduler (`notify` / `sleep` / `shutdown`) + Tray | Supported |
| **Built-in SHA-256 & MD5 Verifier** | Single-pass streaming hash + expected checksum match | Not built-in |
| **Adaptive Small-File Copy (TurboCopy)** | AIMD multi-thread (`auto`, `ssd`, `removable`, `burst_tar`) + Explorer menu | Not available |
| **Browser Integration Security** | Localhost `127.0.0.1` WS + Origin allowlist + 64-hex constant-time token | Native messaging host |
| **UI & Themes** | Clean Classic IDM Light & Dark themes, standalone dialogs, 5-tab Options | Classic Windows 98/XP era UI |
| **Multi-Language UI** | Live switchable `en`, `vi`, `ja`, `zh`, `ko`, `es`, `fr`, `de` | Separate language packs |

---

## Architecture Overview

```text
┌─────────────────────────────────────────────────────────────────────────┐
│                    HDM Desktop App v4.5.0 (Rust + Win32 + Tauri v2)     │
├───────────────────────────────────┬─────────────────────────────────────┤
│  Native Win32 + Lazy WebView2 UI  │      Backend (Rust + Tokio)         │
│  • Native Win32 Confirm & Progress│  • native_ui.rs: 0-WebView2 Dialogs │
│  • Lazy Dashboard / Media Studio  │  • engine.rs: HTTP/2 Range/Retry/EF2│
│  • Drop Target + Event Sounds     │  • native_host.rs: Persistent Bridge│
│  • Customizable Table Columns     │  • media_parser.rs: HLS AES-128/DASH│
│  • 6-Tab Pro Media Studio + Shorts│  • media_tools.rs: Mux/Compress/TTS │
│  • TurboCopy Pause/Move/Benchmark │  • grabber.rs: Wildcard/Host crawler│
│  • Clipboard Prompt + Cookie Test │  • ytdlp.rs: Safe-mux/EJS/Douyin    │
│  • 8-Language i18n + Auto-Updater │  • clipboard.rs & shell_ext.rs (CLI)│
│                                   │  • hasher.rs & turbocopy.rs         │
│           Tauri v2 IPC            │  • storage.rs: Atomic JSON state    │
│    (68 commands + 8 events) ◄────►│  • ws_bridge.rs: 127.0.0.1 WS       │
└───────────────────────────────────┴──────────────────▲──────────────────┘
                                                       │ ws://127.0.0.1:45890
                                                       │ Origin Check + 64-hex Auth
                                    ┌──────────────────┴──────────────────┐
                                    │ Chrome / Edge MV3 Extension v4.5.0  │
                                    │ • 0ms Takeover + defexclist + Ping│
                                    │ • Selected/All Links + Multi-Stream│
                                    │ • Signed-CDN / R2 / S3 + 302 Match│
                                    └─────────────────────────────────────┘
```

### HDM TurboCopy Benchmark (Empirical)

Running the built-in **1,000 Small-File Benchmark** (`4 KiB – 32 KiB`, `17.59 MiB` across 10 directories) compares 1-thread sequential `std::fs::copy` against TurboCopy's decoupled multi-reader RAM-buffered pipeline with full byte-by-byte verification.

- On warm-cache Windows NTFS local drives, repeated `cargo test` runs measured **0.98× – 2.46×** depending on OS filesystem cache state, antivirus scanning, and NVMe queue depth, with **100% integrity verification** passing on every run.
- TurboCopy shines most on cold caches, deep directory trees, and **SD/USB removable media** (`removable` AIMD `2..=12` writers or `burst_tar` zero-compression sequential USTAR `.tar` streaming). Run the live benchmark anytime inside the **TurboCopy** tab.

---

## Security Architecture

- **Strict Tauri WebView CSP**: Enforces `"default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self' ipc: http://ipc.localhost"`.
- **Strict URL & Redirect Policy**: Only `http://` and `https://` URLs with valid hosts are accepted (`file://`, `javascript:`, `ftp://`, `data:`, `--exec=...` rejected); redirects are capped at 10 hops and block `https -> http` downgrades and non-HTTP(S) schemes.
- **Header & Template Injection Guards**: Forbidden hop-by-hop/framing headers (`Host`, `Transfer-Encoding`, `Content-Length`, `Connection`, `Upgrade`, `Range`, `TE`, `Trailer`, `Keep-Alive`, `Proxy-*`) are stripped from custom header maps; `yt-dlp` runs without a shell (`--` separator, CR/LF/NUL header stripping, `%` escaped as `%%` in `-o` templates).
- **Path Traversal & Reserved-Name Protection**: Filenames and auto-categorized subdirectories are strictly sanitized/allowlisted against `..`, `/`, `\`, control characters, and Windows reserved device names (`CON`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`). TurboCopy rejects symlinks, `..` components, destination-inside-source recursion, and `>= 4 GiB` files on `FAT32`.
- **Hardened WebSocket Bridge (`127.0.0.1`)**: Strictly localhost-bound, enforces an `Origin` allowlist (`chrome-extension://`, `moz-extension://`, `extension://`, `localhost`, `127.0.0.1`, `[::1]`, or absent `Origin`; rejects external web origins like `https://evil.com` with `403 Forbidden`), caps frames/messages at `64 KiB` and concurrent connections at `32`, and requires a 64-character hex token handshake within 10s via constant-time comparison.

---

## Prerequisites

- **Node.js** 18+ and **npm**
- **Rust** toolchain (`rustc` + `cargo`) via [rustup](https://rustup.rs/)
- **Windows**: WebView2 Runtime (pre-installed on Windows 10/11) and NSIS (bundled automatically by Tauri)
- **Optional (Media Downloads)**: [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) and [`ffmpeg`](https://ffmpeg.org/) available in your system `PATH` (HDM falls back to its built-in pure-Rust HLS/DASH downloader when `yt-dlp` is not installed)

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
- Windows NSIS installer: `src-tauri/target/release/bundle/nsis/HDM_4.5.0_x64-setup.exe`

### 5. Reclaim Build Cache Space (Optional)

Rust incremental `debug` / `release` build artifacts in `src-tauri/target/` can grow to tens of gigabytes over repeated builds. Clean them anytime without affecting source code:

```powershell
cargo clean --manifest-path src-tauri/Cargo.toml
```

---

## Chrome / Edge Browser Extension Setup (0-Click Auto-Pairing)

1. Install **HDM** using `HDM_4.5.0_x64-setup.exe` (the app registers the `com.bachiep.hdm` Native Messaging Host automatically on first launch).
2. Open Chrome (`chrome://extensions`) or Microsoft Edge (`edge://extensions`).
3. Enable **Developer mode** (top-right toggle).
4. Click **Load unpacked** and select either the `extension/` folder in this repository or the extracted `HDM-Extension-v4.5.0.zip` folder.
5. **No manual token copy-paste is required**: the extension automatically pairs with HDM over Native Messaging (`com.bachiep.hdm`), stays silent with zero console errors when HDM is closed (**Ready (Standby)**), and cold-wakes HDM in `< 500 ms` on any download capture:
   - Matching browser downloads are intercepted at `0 ms` (suppressing the browser downloads popup) and open HDM's pre-warmed **Download File Info** dialog.
   - Hold **`Alt`** while clicking any link to bypass HDM for 3 seconds.
   - Right-click any link, selection, video, or page for **Download with HDM**, **Download selected links with HDM**, **Download all links with HDM**, or **Send Page to HDM**.

---

## License

MIT License.
