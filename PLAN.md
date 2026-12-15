# Fjord — Development Plan

## Goal

A native Jellyfin frontend for Linux built with Rust and Slint. Uses the mpv render API so mpv renders directly into an OpenGL FBO, enabling `report_swap()` for vsync feedback — the approach that avoids choppy playback on NVIDIA legacy Wayland drivers.

## Completed

Version history: [CHANGELOG.md](CHANGELOG.md) (git tags `v0.1.0`–`v0.5.2`). Implementation detail per feature: `DEVLOG.md` (dated sections). Each version's live tests are summed up in DEVLOG → "0.5.x live tests".

---

## 0.5.2 (branch `release-0.5.2`)

**Released 2026-11-21** (`v0.5.2`): game controller support and pad rebinding, the player's controls with the remote, MPRIS, a light theme and accent color, the Upscaler and HD video in 4K, Settings regrouped, and the fixes of the test week (#45, #46, the code review, the pickers' server check). Live tests: DEVLOG → "0.5.2 live tests".

---

## Live-test checklist

**Check an item off only once it has been clicked through on real hardware** — a clean build/clippy/test says nothing about whether it works. Add a line here the moment something ships "not live-tested". Ticked items are removed at the next cleanup; their story lives in `DEVLOG.md`.

### 0.5.3
- [ ] **Key hints (2026-12-15, branch `key-hints`).** HTPC with the remote: a dark pill in the bottom-right corner — on the sidebar `▲▼ Choose · OK Open`; on a dashboard row, a grid or a page `OK Select · Menu Options · Back Go back` (Settings, the calendar and the request pages without Menu); the context menu and the queue `OK Select · Back Close`; profile pickers and confirms `OK Select`. It sits above the music bar while music plays, goes away during video and while the on-screen keyboard is open, and changes within a quarter second after a mouse click. Press a letter on a keyboard → the keys turn into `Enter`, `C`, `Esc` (and `↑↓`); an arrow or OK keeps them; a game pad button → `A`, `X`, `B`; the remote again → `OK`, `Menu`, `Back`. Settings → Interface → Key hints off hides it for that profile only. Check that the remote's own Menu button is what opens the context menu (if the remote has none, the `Menu` hint is wrong — tell me what it sends).
- [ ] **Library grids wait while the cursor passes (2026-12-15).** HTPC, Log level Debug: hold Down (or press it quickly) from Home → Music over Library's four entries → the grids in between show only their name (no cards, no count), the one you stop on fills about 0.2 s later — the log has one `the cursor stopped on grid N — building it` and no `trace done (Library, …)` with a slow frame for the ones passed over. A single press still shows its grid at once; Right or OK right after a quick step goes into the filled grid (first card lit); quick steps on to Search leave no grid loading behind. Clicking an entry still opens at once.
- [ ] **The sidebar in a short window (2026-12-15).** Dev, windowed (press F), window about 1280x720: Quit is whole at the bottom of the sidebar with a little room below it; Home sits a bit closer to the logo. Fullscreen at 1920x1080 looks exactly as before.
- [x] **Quick Connect sign-in (2026-11-22).** Sign out (or + Add Account), type only the server, press Quick Connect with the remote: a code card shows; enter the code in the Jellyfin web page or app (user menu → Quick Connect) → Fjord signs in within ~2 s and lands like a password login (Remember this login respected; with Add Account the new account is added next to the others). Also: Cancel and Escape on the code card return to the password card; a wrong address says it can't reach a server; leaving a code for 10 minutes says it expired. Enter on the code card's Cancel must not request a new code.
- [x] **Sidebar groups (2026-12-13, branch `sidebar-groups`).** HTPC with the remote, and with the mouse: the sidebar always shows TV Shows, Movies, Collections, Music indented under Home and again under Library (always expanded since 2026-12-13 — nothing opens or closes as the cursor moves; only the entry in the group you're in is lit); Down walks Home's four (each shows its dashboard), OK or Right goes into the rows (no grid any more). Down from Music lands on Library → TV Shows with its grid showing (the Library heading is passed by); Down/Up walk the four grids without stutter; Right or OK goes into a grid (first card lit, no ring in the sidebar), Left on a row's first card and Back come back to the entry with the grid still there; a held Left stops at the first card. Down from Library → Music lands on Search (the old Browse All), Up from Search on Library → Music, Up from Library → TV Shows on Home's Music. The sidebar's last row (Quit) is whole at 1920x1080. Clicking Library opens TV Shows' grid; clicking a card, the search field or a sort pill takes the keys into the grid. B opens Search and lights its entry. At Huge text nothing in the sidebar is cut off.
- [x] **Quit right after a stop closes at once (2026-12-05).** HTPC, display sync on: stop a film that switched the TV (e.g. to 23.98 Hz) and quit within a second → Fjord closes as soon as the TV is back at its default mode, with no `revert_to_default (quit) timed out after 5 s` in the log; at Debug the log shows `a revert is already running — waiting for it` and `the running revert brought the display back — done`, and only one `switching HDMI-A-2 … 119.88` line.
- [x] **Window-state log (2026-12-05).** Dev, Log level Debug or Info: press F (or F11) twice → the log shows `window: Fjord turns fullscreen off (…)`, then `window: windowed at … px — as Fjord asked` (or `maximized` … `after Fjord's fullscreen change`), and the same for on. Then leave fullscreen through KDE instead (window menu Alt+F3 → More Actions → Fullscreen, or a KDE shortcut) → `window: … — not from Fjord — the desktop changed it`. The first line after the start says `fullscreen at 1920x1080 px — at start` (HTPC, Launch fullscreen on). Saving Settings logs nothing about the window when Launch fullscreen matches the current state.
- [x] **The real version for Jellyfin (2026-12-05).** After installing the nightly and starting Fjord: Home Assistant's Jellyfin integration (the Fjord device/media player) and the Jellyfin Dashboard's active session show Fjord 0.5.3-nightly, not 0.1.0 (Jellyfin may keep the old value until Fjord restarts); Settings (Client: Fjord) and the log's first line say `0.5.3-nightly (r<count>.<hash>)`. Sign-in (password and Quick Connect) and the WebSocket still work.
- [x] **Spacings 6/10 → 8/12 px (2026-11-21).** Dev, Text size Normal and Huge: every screen still looks right — nothing cut off or overlapping, a pixel or two more room in places: the sidebar, dashboards and card rows (the remote's scrolling still centers the focused card), a film/album/artist/collection page, the context menu and the playlist picker, Settings (section headers, rows), the Dashboard rows editor (✓ ▲ ▼ centered in each row), the on-screen keyboard (letters and the PIN pad), the profile picker and Edit Profile, Connect Seerr, the calendar, a request page (2K/4K buttons, tag pills), the player's controls, the Sub/Audio panels (Up/Down still keeps the focused track in view in a long list), the Sync ▾ panel (all four buttons whole, also at Huge), the music bar, the queue panel and Now Playing.

---

## Pending


## Issues


---

## Deferred / future

- **UI freezes at a 4K HDR film's first start — understood, accepted (2026-11-21).** A 150–320 ms frame when a display switch resizes the window (Slint redraws at the new size), and 330–540 ms of busy UI thread about a second into a 4K HDR film — only the first time that film plays: NVIDIA's driver compiles its tone-mapping shaders (which likely carry the film's HDR values) and keeps them in `~/.cache/nvidia/GLCache`, so the next start of the same film doesn't freeze. Both happen while the TV switches modes, so nothing visible. Only fix: mpv rendering off the UI thread — not planned. DEVLOG → "UI freezes at a 4K HDR start".
- **Pull-request checks, once outside contributors send PRs.** A workflow on `pull_request` running `cargo fmt --check`, `slint-lsp format` (diff must be empty), clippy and tests — on GitHub-hosted runners (needs libmpv from apt), **never** on the self-hosted runner, which would run strangers' code on the dev machine.
- **New HTPC GPU (user plans an AMD card, 2026-10-08).** Afterwards: Settings → Advanced → Hardware decode `nvdec` → `auto`/`vaapi`, drop the NVDEC video-filter workaround, re-check HDR and 10-bit (KWin controls the bit depth on amdgpu). Optional: pick these defaults from the detected GPU vendor.
- **Own 10-bit buffers** (`dmabuf_plane.rs`, opt-in) only help where the driver can send 10-bit but EGL windows are 8-bit — e.g. NVIDIA Ampere+ over HDMI, or Pascal over DisplayPort (see DEVLOG, 2026-10-08). If they're ever used for real: explicit sync (`wp_linux_drm_syncobj_v1`) instead of `glFinish`.
- **Layout customisation** beyond the dashboard rows (order, visibility, dragging — 0.5.2), the accent colour and the focus ring's look: needs a real layout system first.
- **IR remotes and HDMI-CEC** — untested (no receiver or CEC adapter here). The game pad (0.5.2), keyboards and anything sending media keys (MPRIS, 0.5.2) work.
- **Vulkan rendering path — blocked upstream (checked 2026-10-09).** Idea: Slint's UI and mpv's video on Vulkan instead of OpenGL ES. mpv's libmpv render API (what Fjord embeds mpv through) only offers `opengl` and `sw` — in 0.41 and in current master; an RFC adding a Vulkan render API (mpv PR #18258, July 2026) was closed unmerged. Only possible with a patched mpv until that lands. Also less gain than this entry used to claim: with an AMD card, `hwdec=vaapi` into OpenGL is already zero-copy (dmabuf import), and the GTX 1050 Ti's driver supports Vulkan, so nothing forces OpenGL either way.
- **Refactors not planned** (low gain or high churn): splitting `AppState` into several globals (every Rust access would change), `reset_session_state` (a list by nature), `main()` (setup + `wire_*` calls).
- **Windows build (possible future, discussed 2026-11-08).** The core runs there as is: Slint (winit + OpenGL/WGL), libmpv's render API (`libmpv-2.dll`), reqwest/WebSocket (native TLS → SChannel), the bundled fonts, yt-dlp (`yt-dlp.exe`). Needed:
  - **Platform gates:** the Wayland/EGL/D-Bus modules (`video_surface.rs`, `dmabuf_plane.rs`, `hdr.rs` and the Wayland part of `activity.rs`) behind `cfg(target_os = "linux")`, and their crates as Linux-only dependencies. Windows uses the in-window video path.
  - **Windows replacements:** `SetThreadExecutionState` instead of `inhibit.rs`; `%APPDATA%`/`%LOCALAPPDATA%` instead of `HOME`/`XDG_*`; a uuid crate instead of `/proc/…/uuid`; a font crate instead of `fc-list`; mpv's `audio-device-list` property instead of `mpv --audio-device=help` (better on Linux too); `windows_subsystem = "windows"` and no console window for yt-dlp.
  - **Build:** libmpv linked through an MSVC import library, `libmpv-2.dll` shipped next to `fjord.exe`. A zip from a GitHub-hosted Windows runner (never the self-hosted one).
  - **Later:** display sync via `EnumDisplaySettings`/`ChangeDisplaySettingsEx`. HDR needs a D3D11 swapchain for the video — open-ended; until then SDR (mpv tone-maps). Unsigned builds get a SmartScreen warning.
  - **Size and testing:** about 1–2 weeks to a playing SDR build; the dev machine dual-boots Windows. Frame pacing under Windows' compositor is untested.
- **Android app — Android TV and phones (possible future, discussed 2026-11-08).** Carries over: the UI-free crates (`fjord-api`, `fjord-seerr`, `fjord-player`), Slint (has an Android backend, `backend-android-activity`), mpv (libmpv built with mpv-android's scripts), the D-pad key contract and the on-screen keyboard (TV). Needed:
  - **Prototype first — decides whether it's worth it:** hardware decoding into Slint's OpenGL texture. mpv's MediaCodec → AImageReader → GL route is zero-copy, but whether it works through the render API is unverified. The CPU-copy fallback is likely too slow for 4K on TV boxes. About 1–2 weeks to get video playing smoothly in Slint on an Android TV device.
  - **Lifecycle:** the GL surface is destroyed when the app goes to the background → free and rebuild mpv's render context and FBOs, keep the playback state.
  - **Platform pieces through JNI:** keep-screen-on, app storage folders, AudioTrack output and passthrough, media keys. Frame-rate matching via `Surface.setFrameRate`; HDR passthrough needs mpv on its own surface (SDR, tone-mapped, at first).
  - **Build:** NDK + cargo-ndk, arm64 libmpv/FFmpeg, rustls instead of native-tls (no OpenSSL on Android), APK signing; sideload, F-Droid or Play.
  - **Gaps:** no yt-dlp → only server trailer files unless another extractor is found. The UI effects (glow, blurred backgrounds, card rows) may be heavy for cheap TV-box GPUs.
  - **Phones:** touch and portrait layouts for most screens — much more than the TV version. TV first, then phones.
  - **Size:** about 1–2 months to a usable Android TV app after the prototype. The Windows platform gates are shared groundwork. Needs an Android TV device (Fire TV boxes are Android too) and a phone to test.
- **Long term: a general media client** — e.g. Spotify via librespot.
