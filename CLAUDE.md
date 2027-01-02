# Fjord — Claude Code Context

Fjord is a Jellyfin media frontend for Linux HTPCs: Rust + Slint (GUI) + libmpv (playback), with
Seerr (media requests) and the Bonfire/JellyProfiles plugin (household profiles). Personal project by
KalasKonrad. The UI is **D-pad/remote-first**; the long-term goal is a general media client.

**Why it exists:** Flutter Jellyfin clients embed mpv via media_kit and never call
`mpv_render_context_report_swap()`, so playback stutters on NVIDIA legacy drivers under Wayland. Fjord
uses the mpv render API: mpv renders into an OpenGL FBO that Slint composites, and `report_swap()` runs
after every frame.

## Commands

```bash
cargo run -p fjord-app                  # run the app
cargo build                             # debug build (cargo build --release for release)
cargo clippy --workspace --all-targets  # must be clean before committing
cargo test --workspace                  # must pass before committing
scripts/check.sh                        # all checks at once: both formatters, clippy, tests (changes nothing)
cargo fmt                               # format Rust (rustfmt defaults, width 100)
slint-lsp format -i crates/fjord-app/ui/*.slint   # format Slint
```

Run both formatters before committing (`cargo fmt --check` must be clean). `slint-lsp` comes from
`cargo install slint-lsp --version <Fjord's Slint version> --locked` (in `~/.cargo/bin`); reinstall it when
Slint is upgraded. Formatting-only commits go in `.git-blame-ignore-revs`.

Needs `mpv`/libmpv (`pacman -S mpv`). Optional at runtime: `yt-dlp` (trailers), `kscreen-doctor` (display sync),
`xdg-open` (the web browser).

## Where to look

| Where | What |
|---|---|
| `PLAN.md` | Roadmap: **Live-test checklist**, Pending (open work only), Issues, Deferred |
| `CHANGELOG.md` | User-facing changes (`[Unreleased]` on top) |
| `DEVLOG.md` | ~3 MB archive of dated design write-ups and bug investigations. Not auto-loaded: `grep -n '^### ' DEVLOG.md`, then read the section you need. Code comments that say "see CLAUDE.md's X section" mean **DEVLOG.md**. |
| `SLINT.md` | Slint patterns + full write-ups of every Slint gotcha below |
| `JELLYFIN.md`, `SEERR.md` | Verified API references (endpoints, params, caveats) |
| TOC header of each `.rs`/`.slint` file | What that file owns — read it before editing the file |

## Workspace

- `crates/fjord-api` — Jellyfin REST client (`client.rs`), Bonfire plugin endpoints (`bonfire.rs`), models. No Slint, no mpv.
- `crates/fjord-player` — libmpv wrapper: `Player`, `MpvRenderCtx`, `PlayerConfig` (`mpv.rs`). No Slint, no HTTP.
- `crates/fjord-seerr` — Seerr REST client + models. No Slint, no Jellyfin coupling.
- `crates/fjord-music-assistant` — Fjord as a player of a Music Assistant server: Squeezelite (slimproto + JSON-RPC;
  found by broadcast and mDNS) and MPD, both as the same `Command`s and `Report`s. And that server's own API for a
  signed-in person (`api.rs`, `events.rs`, `items.rs`: library, search, playlists, queues; `browser.rs`: signing in through
  Home Assistant). No Slint, no mpv.
- `crates/fjord-app` — the binary: `ui/*.slint` + `src/*.rs`, one module per screen/concern.

`fjord-app/src` at a glance:
- `main.rs` — entry point: setup, apply saved config, then one `wire_*` call per area — each area's `AppState`
  callbacks live in its own module (`detail::wire_detail_play`, `music::wire_queue`, …; add new callbacks there, not in
  `main()`). Shared helpers: `show_toast`,
  `session_current`/`seerr_session_current`, `close_login_screen`,
  `apply_cards_preserving_identity`, `item_to_card_item`/`items_to_model`, `strip_html_to_text`,
  `trim_last_grapheme` + caret helpers (`insert_at_grapheme`, `delete_before_grapheme`, `with_caret`…),
  `is_unauthorized`/`is_rate_limited`, `should_revalidate`, `timed`.
- `session.rs` — `reset_session_state`; `startup.rs` — `spawn_auto_login`, `push_cached_data`, screen-cache refresh/save.
  Helpers that moved out of main.rs are re-exported from it (`crate::reset_session_state` etc. still work).
- `text_field.rs` — caret editing for the hand-drawn text fields (`DrawnField`) + on-screen-keyboard ◀ ▶.
- `config.rs` — `Config { device: DeviceConfig, profiles: Vec<ProfileSettings>, active_profile_id }`,
  `FjordState` (runtime state), `BoundedCache`, load/save + migrations, per-profile cache paths.
- `keys/` — `mod.rs`: `handle_key()` dispatcher: `tiers.rs` `RAW_TIERS` first (raw-key overlays, confirms, search
  fields…, in priority order), then the key lookup, `global.rs` `GLOBAL_SHORTCUTS`, then `active_mode()` routing; `overlays.rs`
  (raw-key handlers for login, pickers, Connect Seerr, Bonfire…); `bindings.rs`
  (`Action`, `KeyCombo`, `Keybindings`, rebinding), `mode.rs` (`AppMode`, `active_mode()`), `dashboard.rs`, `library.rs`,
  `player.rs`, `text_input.rs` (on-screen keyboard opener, drawn search fields, playlist picker).
- `playback/` — `mod.rs`: `VideoState`, `tear_down_player`, `play_trailer`; `start.rs`: `start_playback` (one function per
  step); `render.rs`:
  `wire_rendering_notifier` (GL/FBO); `timer.rs`: `wire_mpv_timer` (16 ms tick: one function per step — position, skip
  segments, Up Next, stall recovery, gapless, HDR/display-sync — locked steps, then `dispatch` after the lock); `stall.rs`, `hitch.rs` (brief choppiness, for the log), `queue.rs` (playlist/queue/repeat), `tracks.rs`,
  `inhibit.rs`. Submodules are re-exported, so callers use `crate::playback::*`.
- `controls.rs` (player callbacks), `stats.rs` (stats overlay), `music.rs` (music bar, queue controls/panel, lyrics),
  `music_assistant.rs` (a Music Assistant server's songs in Fjord's player: `VideoState.ma` — while `ma.playing()`, the
  player holds the server's stream and no Jellyfin item; Settings → Integrations, off by default),
  `ma_library/` (a profile's own account there: its library on the Music page, in the Music grid and in Search — instead of
  Jellyfin's or beside it, `Mode` —, pages, queue, playlists),
  `trickplay.rs` (seek-bar thumbnails from Jellyfin's trickplay images), `halo.rs` (the focus glow image around rows).
- Screens: `detail`, `series`, `season`, `collection`, `album` (albums + playlists), `artist`, `person`,
  `browse` (its rows of what a search found: `search`), `home`/`movies`/`poster` (dashboards, library grid, poster loading), `discover/` (Discover,
  RequestDetail, Calendar, Watchlist — one file per area, list in `discover/mod.rs`), `blocklist`, `settings`, `context_menu`,
  `dashboard_rows` (per-profile row order/visibility + its editor), `hero` (the dashboards' hero band).
- Accounts/profiles: `auth.rs` (login + Quick Connect, `finish_session_setup`), `profile.rs` (pickers, `switch_to_profile`,
  Bonfire sync, idle lock), `profile_edit.rs`, `bonfire_admin.rs`, `secrets.rs` (secrets encrypted at rest).
- `open_item.rs` — the item router (type → page) behind `AppState.open-detail`.
- `page_open.rs` — an item page's way onto the screen: the loading overlay, Back while it loads, a page that fails.
- `libraries.rs` — the sidebar's Library entries (Settings "Library shows": the type grids or the server's libraries
  from `/UserViews`) and one library's item ids, which `browse::refresh_library_display` narrows a grid to.
- `matching.rs` — which things a search's words mean, best first (accents, word order, typos): every search among things
  Fjord already has goes through it (`Named` + `ranks`), never a `contains` of its own.
- `ui_watch.rs` — debug log of UI-thread stalls and slow frames (`ui: event loop busy …`, `ui: slow frame …`), and a
  2 s frame trace after every screen change (`ui: trace → …`, `ui: frame #n …`, `ui: trace done …`).
- `key_hints.rs` — the key-hint pill's text (`AppState.key-hints`; its strip: `hint-bar-h`): the place from the raw tiers + `active_mode()`
  + `page_has_options` (a page's new row or button: say there whether Menu does something, and add it to the test)
  (a new raw tier needs a `tier_place` — tested), the names from the last input device and the bindings.
- `screensaver.rs` — black overlay while music plays after N minutes without real input (`ActivityClock::input_idle_for`;
  playback only refreshes the idle lock's `idle_for`). Never turns the screen off; playback keeps the inhibits.
- Integrations/platform: `seerr_auth.rs`, `ws.rs` (Jellyfin WebSocket delta sync), `prewarm.rs`, `hdr.rs`
  (Wayland color-management worker), `video_surface.rs` (video subsurface) + `dmabuf_plane.rs` (its own 10-bit
  buffers), `display_sync.rs` (kscreen-doctor mode matching), `activity.rs` (winit event tap: idle detection +
  Wayland handles + the window-state log; every fullscreen change Fjord makes goes through `activity::set_fullscreen`), `pipewire_fix.rs`, `appearance.rs` (the desktop's light/dark preference, freedesktop portal),
  `web_browser.rs` (opens a page in the person's browser: http(s) only, with the focus handed over),
  `gamepad.rs` (game pads via gilrs → the key each input stands for, through `AppState.handle-key`), `upscaler.rs`
  (Settings' Upscaler → mpv's `scale` or the bundled FSR 1 shader, `assets/shaders/FSR.glsl`, MIT), `mpris.rs`
  (MPRIS on the session bus: what's playing for the desktop; its media keys/widget/KDE Connect commands → the keys'
  callbacks; covers only as file:// URLs — a server image URL would hand the token to every D-Bus client).

## Architecture rules

### Rendering
- mpv runs `vo=libmpv` + `mpv_render_context` and never owns a window. `BeforeRendering` renders into the
  back FBO, Slint shows it as a `BorrowedOpenGLTexture`, `AfterRendering` calls `report_swap()`.
- **Two FBOs alternate every frame** — a single texture id makes Slint skip redraws.
- **Drop `MpvRenderCtx` before `Player`.**
- `Player::new()` only builds the core; `Player::load()` runs in `BeforeRendering` once the render context
  exists and `VideoState.pending_load_url` is set. Loading earlier races VO init → audio-only black screen.
- With display sync on, `start_playback` withholds `pending_load_url` and `play_start` until the display
  mode has been switched (pre-decode task, 20 s cap). Stamp `play_start` only when decode is actually
  requested — every stall/diagnostic watchdog is gated on it.
- All teardown goes through `tear_down_player`; all fresh-playback resets through `reset_video_state_for_playback`.
  It never frees a running player's render context: that makes mpv tear the video down while the UI thread waits
  (~200 ms). The player is retired (`Player::begin_retire`, an async `stop`) and the tick frees it once mpv is idle.
- libmpv2 reports a file that fails to open as `Err(Raw(code))`, not `EndFile`: `Player::poll` maps mpv's END_FILE
  codes (-13…-20) to `PollResult::Failed` — never treat those as transient (a black player screen forever).
- **Video subsurface (HDR Stage 5, `video_surface.rs`, Wayland, Settings "Separate video surface", default on):** a
  full-window child `wl_subsurface` below Slint's surface (sync mode) with its own EGL context. Each player's path
  is fixed when its render context is created; a subsurface player's `MpvRenderCtx` lives on OUR context and
  must be freed on it (`video_surface::free_render_ctx` in `tear_down_player`/`RenderingTeardown`). Slint's
  window is transparent only while `AppState.video-surface-active`; femtovg clears **before** `BeforeRendering`,
  so turning it opaque must happen in the UI path (`reset_playback_ui`), not only in the render callback. HDR
  tags the subsurface, never the window, for such a player. Every new place that shows video needs a `VideoSpot`.
  It presents one of two ways, chosen once per run: an EGL window surface (default), or — opt-in, Settings "Use
  Fjord's own 10-bit buffers" — Fjord's own GBM/dmabuf 10-bit buffers (`dmabuf_plane.rs`). Own buffers: mpv `flip_y = false`
  (buffer row 0 is the top), spot rects top-origin, `glFinish` before attach, only format/modifier pairs KWin
  advertised, linux-dmabuf `create` (async) — never `create_immed` (a refusal is fatal on winit's display).
  Whatever holds objects on winit's display is released in `quit_cleanup` while it's still connected
  (`hdr::shutdown`, then `video_surface::shutdown`) — never left to exit-time destructors (#46).
- The UI thread is mpv's render thread: what the tick and playback steps read from mpv comes from what mpv reports
  (`Player::observed()` / `video_info()` / `tracks()` / `chapters()` / `stats()`, kept current by `poll` from observed
  properties),
  never a `get_property` — that waits for mpv's core, which froze the UI 300–400 ms at every song change. Writes in
  the tick go through `set_async`. Direct getters only for one-off reads (a key press, right after Fjord's own command).
  `video_info()` is None until mpv reported the format after VideoReconfig — the event comes first.
- Always pass mpv the target's real depth (`MPV_RENDER_PARAM_DEPTH`, the `depth` arg of `MpvRenderCtx::render`;
  0 = omitted = 8) — it dithers to it.
- mpv can't learn the display's refresh rate under `vo=libmpv`: the tick's `display_rate` passes it on
  (`display-fps-override`). Without it, `video-sync=display-*` and interpolation are silently off.

### Threads and shared state
- Tokio for async, Slint event loop on the main thread. Return to the UI with `slint::invoke_from_event_loop`
  (closures are `'static + Send` — capture owned values).
- **`slint::Weak::upgrade()` silently returns `None` off the UI thread.** Anything reachable from a Tokio
  task that touches `AppState` must do so inside `invoke_from_event_loop`. This has shipped as a silent
  no-op bug several times.
- `slint::Image` and `CardItem` are `!Send`: build Send-safe data off-thread (`SharedPixelBuffer`, meta
  structs) and construct Slint types inside the closure.
- **`std::sync::Mutex` is not reentrant.** Never call something that locks `state`/`video` while holding that
  lock — it hangs with no error. Clone what you need, drop the guard, then call. An unnamed guard lives to the end
  of its statement: `(x.lock().unwrap().clone(), self.reads_x())` hangs. Same for disk I/O
  (`save_config`): clone under the lock, save after dropping it.
- Async results can land after a profile switch or sign-out: guard writes with `session_current(&state, &client)`
  (`Arc::ptr_eq`) or `seerr_session_current`. `start_playback` checks it for every Play: pass it the client you asked,
  not the state's after an await. Per-screen `*-open-gen` counters only guard against the same
  screen reopening for another item. Discover's late commits go through `discover::on_ui_while_connected`.
- A sign-in (picker, Add Account) is one `profile::SignIn` attempt (`FjordState.sign_in`): `begin` before asking the
  server, `commit` before the session changes, `cancel` on Back — an attempt that isn't current touches nothing.
- Surface errors with `show_toast(ww, msg)` (safe from any thread): "Couldn't <do X> — {short_error(&e)}", the full
  error in the log (a toast never shows request URLs). UI text: sentence case for setting names, options and form
  labels; Title Case for buttons, dialog titles and row/section titles; American spelling (Favorite, color). Counts
  go through `AppState.plural(n, "track", "tracks")` / `main::plural`; clickables get `mouse-cursor` (pointer, or text
  over drawn fields).
- **Server data never becomes a file name or program argument unchecked:** ids go through
  `config::safe_cache_name` (32 hex) before any cache path; only bytes passing `poster::is_image` are
  written as images. mpv gets an address only through `Player::command` (a list of arguments), never libmpv2's
  `command`/`playlist_load_files` (they parse it as mpv's command language: `run` starts programs); `PlayerConfig.ytdl`
  is on for YouTube trailers only (mpv hands yt-dlp every address that fails, the server's token in it).
  External programs get server-provided strings only after `--` and an allow-list
  (trailer URLs: `discover::trailer_url_allowed`). GitHub Actions in workflows are pinned to commit SHAs
  (they run on a self-hosted runner).

### Config and sessions
- Device-wide settings go in `DeviceConfig`, per-person settings in `ProfileSettings`. Access profile settings
  **only** via `Config::active()` / `active_mut()`. New fields get `#[serde(default)]`; `FjordState.config`
  is the single in-memory copy. A setting moving from device to profile becomes a `MovedToProfiles` field (read
  from an old config.json, copied into every profile once by `move_device_settings_to_profiles`).
- Caches live under `~/.cache/fjord/profiles/<user_id>/`; pass `user_id` explicitly (prefer `client.user_id`).
  Posters/backdrops are shared across profiles.
- `reset_session_state` is the one teardown for sign-out and profile switch. **Every new transient flag,
  cache, overlay, or input-dispatch state must be reset there** — Seerr-scoped caches also in
  `seerr_auth::clear_connection` / `commit_connection`, Discover's screen in `discover::reset_screen` / `clear_lists`.
- `token` and the Seerr key/cookie are AES-GCM encrypted by `load_config`/`save_config` only.
- A fixed-choice Settings dropdown is one `settings::CHOICES` entry ((stored value, label) options + window get/set)
  and a `SettingsRow { key: …; choice: true; value: AppState.settings-…; }` in settings.slint — labels, the keyboard
  list, Right-cycling and the mouse pick all come from that entry (tests check both sides). Dynamic lists (devices,
  fonts, regions…) stay `is_dynamic_dropdown`.
- A setting mirrored between config and a `settings-*` window property is one `bind!` line: `settings::DEVICE_BINDS`
  (DeviceConfig) or `settings::PROFILE_BINDS` (ProfileSettings — exactly the rows tagged `per-profile: true`, the "Profile"
  tag — or, where a whole section is, its `settings-section-per-profile` line —, which "Copy settings from…" copies; not the account rows in Profiles or Integrations' Seerr connection). Load,
  store and copy come from it (a round-trip test through a real window checks them); an on/off row is a `TOGGLES` entry.

### UI models
- Rebuild card rows through `apply_cards_preserving_identity` (mutates rows in place when ids/order match).
  A fresh `ModelRc` recreates every delegate → visible flash.
- Reuse an existing row's `poster` handle; carry every `CardItem` field (poster, `on_watchlist`, counts…)
  through every code path that writes the same model.
- Every model holding `CardItem`s must be listed in `context_menu::card_models`.
- Which buttons/sections/rows exist is decided once, in app_state.slint, and both sides read it: a page's D-pad
  list is an `out property <[ZoneSlot]>` (`detail-buttons`, `request-detail-zones`…) built from named conditions
  (`detail-btn-resume`…) — the page mounts its elements by those names, Rust's `existing_*` is `keys::stops(…)`;
  Settings rows are gated only by `AppState.settings-row-shown(key)` (Rust's `row_shown` calls it; rows/order are
  `settings::SECTION_ROWS`; tests check both); a row only for one choice of the row above sits right below it and hides;
  a feature another setting rules out stays, grayed with the reason from `AppState.settings-row-blocked(key)`. A new conditional element: name its condition there, never a
  second copy in Rust or the page. The context menu is built in Rust only (`context_menu::menu_rows` → a `for`
  in context_menu.slint; Enter and click both run `activate`).
- A card row's height is `AppState.row-h(card-h)` (title + cards + zoom room) — never `card-h + row-chrome-h` by hand;
  a focusable picture zooms with `transform-scale-x/-y: AppState.zoom(focused)` (+ `z`), and whatever scrolls it keeps
  `AppState.zoom-pad(size)` of room on every side, or anchors edge items inward (`MediaCard.zoom-anchor-x/-y`) and keeps
  the glow's `AppState.card-edge` — which is also the sidebar screens' one left edge (titles, bars, rows, grids; never
  `Theme.sp` there). On an item page a `SectionRow` gets `bleed:` = the page's side padding, a grid's sides are
  `AppState.page-edge` (the pictures then start where the page's text does). A name right below a zooming
  photo keeps `zoom-grow(size)` of distance. The card grids fill their width: columns `grid-cols(room)` (`library-cols` beside the
  sidebar, `page-cols` on item pages), cards `grid-card-w` × `poster-h` (music, `is-cover(type)`: a square cover with its title below, `card-w + cover-caption`)
  — give the `MediaCard` both —, `grid-h` / `grid-row-y`.
- A page's keyboard scroll shows the focused section whole: `AppState.scroll-to(view, top, bottom, content)` from the
  0-height anchors before it and the next one — never only its top.
- The window's bottom belongs to the bars and, above them, the key hints' own strip (`AppState.hint-bar-h`, 0 when off or
  during video): pages are `page-h` high (main.slint; StackPage and AppShell's content slot do it for theirs), a screen
  over the whole window keeps its content and bottom buttons `hint-bar-h` higher.
- The sidebar (layout.slint) and its Up/Down are one list: `browse::NavStop`/`next_stop` mirror the rows layout.slint
  shows (Home's dashboards and Library's entries, always expanded; Library's heading is passed by). Library's entries are
  `AppState.library-entries` (the four type grids or the server's libraries — `libraries.rs` sets them; each opens one of
  the four type grids, narrowed by `library-view-id`). An entry is selected only through
  `AppState.sidebar-open-nav(nav)` / `sidebar-open-grid(i)` (`i` = the entry's position) — the clicks and the keys (quick
  key steps over a grid: `sidebar-select-grid` + browse.rs's waiting grid, built when the cursor rests).
- Dashboard rows and Discover's landing rows are lists in AppState (`home-rows` … `music-rows`, `discover-rows`:
  `DashRow { title, items, discover }`, index = row number) drawn by home.slint's `CardRows` (dashboards through
  `DashboardView`); keyboard nav reads the same lists (`nav-rows()`). A new row: append it there, to the
  `*-row-order` default and to `dashboard_rows::DASHBOARDS` (Discover: `landing_row_get/_set`).

### Keyboard / D-pad
- One global `FocusScope` (`fs`) feeds `keys::handle_key()`; `active_mode()` maps `AppState` flags to an
  `AppMode` and routes to per-screen handlers. Overlays with text entry use raw-key tiers checked first.
- Contract: Enter/Right enter, Back/Escape go back, Up/Down change rows, Left/Right move within a row.
  Every button must be D-pad reachable — a keyboard shortcut alone is not enough.
- **Mouse clicks must set the same focus/zone state the keyboard path uses.**
- A focused `LineEdit` gets keys before `fs` (`fs` is a sibling, not an ancestor): handle Escape/Up/Down/Enter
  in the field's own `key-pressed`, and hand focus back with `AppState.refocus()` /
  `invoke_grab_keyboard_focus()` when a screen with native widgets closes.
- New overlay checklist: add it to `active_mode()` (or, for a raw-key overlay, a `keys::RAW_TIERS` row at its priority),
  to the ResumePlayer / music-bar / mini-player-bar exclusion lists in `keys/global.rs`, to the `sidebar-kb-active`
  exclusions, and give its `FadeGate` a `!AppState.is-playing` guard.
- Hand-drawn text fields (Discover/Browse/Library search, playlist name, join code) keep a `<field>-cursor` caret:
  edit them only through `text_field::DrawnField` (insert/backspace/delete/move) and draw them with
  `AppState.caret-text`. On-screen-keyboard edits of LineEdits go through `onscreen-keyboard-edit`.
- The on-screen-keyboard gate in `keys.rs` swallows everything but Ctrl+Q while open: every close path must
  clear `show-onscreen-keyboard` (use choke points like `close_login_screen`). Open it **only** through
  `AppState.open-onscreen-keyboard(target)` / `keys::open_onscreen_keyboard` — they honour Settings' off
  switch; on `false` the caller does its own Enter action (next field / submit).
- Clickable elements get the `PressPulse` border flash (`kb-activate-pulse`). Focus rings follow the per-profile focus
  settings through AppState helpers only: `border-color: AppState.focus-color` + `border-width:
  AppState.ring-width(focused, ta.pressed || pulse.pulsing)` + a `FocusHalo { glowing: focused; radius: …; }` child for
  rows/fields/menu entries (`max(1px, …)` with an idle border; the sidebar's: `nav-ring-width` + `sidebar: true`);
  opaque pictures/tiles/buttons/pills are a `FocusGlow` (focus.slint; screens import widgets from widgets.slint): `fill`/`ring-width: glow-ring-width(…)`/
  `ring-color`/`radius`/`glowing` instead of background/border-*/border-radius/drop shadow (a drop shadow is the whole
  shape blurred, so it floods anything see-through drawn over it); a clipped picture goes inside a FocusGlow holder.
  These helpers hide every focus while a bottom bar has the keys (`AppState.bar-focus`); the music bar's and mini
  player's own elements use `bar-focused(n)`/`float-focused(n)` + `bar-ring-width`/`in-bar: true`, and keys/global.rs
  hands them keys only while `music-bar-active`/`float-card-active` — one condition for keys and highlight.
- Every colour comes from `Theme` (theme.slint) — no hex colour anywhere else (only exception: the avatar palette in
  profile_edit.slint, which is stored data). Backdrops, OSD panels, shadows and text over images: `scrim*`, `osd-*`,
  `shadow*`, `hero-fade-*`, `text-bright`/`text-soft`; a missing role gets a new token.
- Sizes come from `Theme`'s scales too: font sizes `fs-*` (10 … 64px), corner radii `radius-sm`/`radius`/`radius-lg`
  (4/6/12px; a round thing is half its size), spacing and padding `sp-*` (2/4/8/12/14/20/32/48px) where one fits.
- Themes, per profile: night blue (the default, stored as `dark`), dark gray (`gray`) and light (`Theme.light`). The
  general tokens (`bg`, `surface*`, `text*`, `border*`, `row-*`, `accent`) switch; a new dark colour needs a value for
  both dark looks. `text-bright`/`text-soft` (white) only over pictures, video or accent fills — on a plain surface use
  `text*`.
  What lies on a poster is on dark ground in every theme: use `dark-text*`/`dark-surface*`. An item page's picture is
  veiled in the page's own ground (`PageBackdrop`, light in the light theme): the page uses the ordinary tokens.
  What stays dark in the light theme (player, Now Playing, toasts) uses the `dark-*` tokens and `on-dark: true` on its
  `FocusGlow`/`FocusHalo`/`FjordButton`/`IconCircleButton` (and `AppState.focus-color-on-dark`); the accent is `dark-accent`
  there. Their buttons are `RoundButton`s (the name shows below the selected one).

### Screens, animation, glyphs
- The full-screen pages over the dashboards (Detail, Series, Season, Person, Artist, Album, Collection, Request
  Detail/Options, Blocklist, and the calendar from Discover — the sidebar's own is nav 8) are a stack: open one with
  `keys::open_screen(&g, StackScreen::X)` (show flag + open order), never `set_show_x(true)` alone (a restore after playback is the exception). main.slint's `stack` draws
  them by `AppState.*-z` and `active_mode` gives the keys to the top one; a new page = a `StackScreen` entry + a component
  that `inherits StackPage` (size, page background, fade) mounted there by a FadeGate with `z:` and `fade:`.
- A Jellyfin item's page is opened only through the router: `AppState.open-detail(id, type)` / `open_item::open_item`
  (open_item.rs — one type → page table, unit-tested). Every page takes its title from the server's detail, never only
  from the caller (callers may know just the id).
- Whose music shows is `AppState.music-mode`, set only by `ma_library::apply_mode`: 0 Jellyfin's (no account, or its server
  is away), 1 (`music-one`) all of it from Music Assistant, which has the Jellyfin library too, so nothing is there twice,
  2 both side by side (it hasn't; then its library is a sidebar entry of its own). The Music grid with its lists
  (`ma_library::grid`) is `library-music-assistant` — never narrowed or fetched as Jellyfin's; its views are
  `library-views` (a search opens "All"), songs a list (`library-list`: `SongRow`s for the rows in view) instead of cards. Anything new about
  music has to work in all three.
- The sidebar's Search is `search.rs`: `ROWS` (their numbers are the index in AppState's `found-rows`) + `USUAL_ORDER`. A new
  kind of thing: a row there, and in `missing` when only the Jellyfin server knows it.
- Music is searched for in one place, `ma_library::find::found`: own music in the lists Fjord keeps (`shelves.rs`, at once), the
  services one request at a time (`find::want`). Never a search request of its own: Spotify answers few, and slowly.
- Music Assistant's things are ordinary items with the id `ma:<address>` (`ma_library::item_id`) and Jellyfin's types.
  Every handler that opens, plays, queues or changes an item asks `ma_library::uri(&id)` first and hands those over —
  such an id never goes to Jellyfin. Where one is from ("Local", "Spotify") is said by `ma_library/origin.rs` only.
  Requests go through `ma_library::ask` (its answer is dropped when another account is in use by then).
- An item page is a `PageBackdrop`, a `PageHeader` (poster, title, lines, buttons as its children, story) and a
  `BackButton` at `y: 16px + fl.content-y` (page_parts.slint, buttons.slint). One accent button a page, the main one, which
  the page opens on (`detail::main_button`, `series::main_button`); the others are `quiet: true`. Every "← Back" is a
  `BackButton`. Episodes are `MediaCard.wide` cards (`AppState.wide-card-w/-h`). A person's round picture is an
  `AvatarTile` (avatar.slint; its size from `AvatarSize.fit`).
- A page that loads before it shows starts with `page_open::begin` (before it sets any of its fields; it also shows the
  overlay — never `set_app_content_loading(true)` by hand), shows only if `page_open::wanted(ticket)`, and ends a failure
  with `page_open::failed` (false = cancelled: no toast).
- Free-floating overlays mount via `FadeGate` (fades in and out). Screens sharing AppShell's
  `HorizontalLayout` content slot must never be mounted two at once — dashboards switch via the sequential
  `shown-nav`/`nav-fade` mechanism in `main.slint`.
- A sidebar screen has no title bar and no Back: dashboards begin with the hero, Library and Discover with a `TopBar`
  (top_bar.slint: title, note, the pills as its children — `BarPill`/`BarGroup` —, `SearchField`; its `height` is what the
  content starts below), Search with a `SearchField`. Left at such a line's start goes to the sidebar; Down goes in only
  when there's something. Screens beside the sidebar start at `Theme.content-x` (past its 1px line), not `sidebar-width`.
- `BrowseScreen`, `LibraryGrid`, `DiscoverScreen` stay mounted and toggle `visible:` (big lists built once).
- Multiply every `animate` duration by `AppState.settings-animation-speed` (`settings-scroll-speed` for scrolling).
- Font sizes under 24px are `Theme.fs-* * AppState.text-scale` (Text size setting); a dashboard row's title + padding is
  `AppState.row-chrome-h`, not a literal 56px. A fixed width around text is `Npx * AppState.text-scale` (buttons,
  labels, menus, dialogs); fixed heights need room for +50% (badges/pills: `Npx * AppState.text-scale`).
- Icons: only glyphs covered by the bundled fonts in `assets/fonts` (Noto Sans Symbols 2/Math; Adwaita Sans
  for ♥ ✓). Pin `font-family` on icon `Text` — also when the glyph comes from Rust data into an ordinary text: a
  glyph the text font lacks makes the first frame that draws it search the system fonts (660 ms dev, ~1.4 s HTPC).
  Verify coverage with `fc-query --format='%{charset}'`.
  No U+FE0E variation selectors, no color emoji. A symbol on a button is an `IconText` (font and centring from
  `AppState.icon-font` / `icon-lift`; add a new one there and to `icons.rs`'s test).

## Slint gotchas (full write-ups in SLINT.md)
- Keyboard-scrollable lists: `Flickable` only. Don't bind `content-y` (kills mouse wheel) — compute `kb-y`
  and assign it in `changed kb-y => { fl.content-y = kb-y; }` (Slint 1.18 renamed `viewport-*` → `content-*`).
- Since Slint 1.18 focus is dropped when the focused item isn't visible (checked per key/mouse event); `fs`
  stays visible, a focused `LineEdit` that scrolls away or closes loses focus — refocus as below.
- In an `if`-mounted layout child, don't read `self.width/height` in a `changed` tracker — use `root.*`.
  A child must never size itself from its parent **Layout's** width (binding loop) — use `root.width`.
- No explicit x/y/width/height derived from `root` on a layout element inside a reusable component — use `padding`.
- A `Layout` placed directly in a plain `Rectangle` — or in a `Flickable` whose `content-height` is computed from
  it — needs `height: self.preferred-height;` (otherwise it fills the viewport, stretches, and feeds back into its
  own measurement). An unconstrained Layout fills its parent's width; it does not hug its content.
- Slint UI can be probed headless in a temporary test: `i_slint_backend_testing::init_no_event_loop()`, the real
  `MainWindow`, `show()`, `mock_elapsed_time(..)` to run `changed` handlers, `ElementHandle::find_by_element_id(&w,
  "Screen::id")` for positions — run with `SLINT_EMIT_DEBUG_INFO=1` (element ids exist only then). See SLINT.md.
- `opacity: 0` is still hit-testable (use `visible: false`). Plain `Rectangle` children are centered (set `x: 0`).
- Ternaries only track the evaluated branch — read reactive values into a `let` first.
- `changed` only watches properties on the current component — mirror `AppState` values into a local property.
- `TouchArea.moved` fires only while dragging (use `changed mouse-x/mouse-y`). `KeyEvent.repeat` is set for held keys since Slint 1.18, but never use it alone to guard a state change.
- `Timer.running = true` doesn't restart a running timer (set `false` then `true`).
- `parent` in a reusable component is its immediate parent — expose an `out property` instead.
- Element ids must be unique across the whole component, even in different `if` blocks.
- Slint strings have no `.length`/substring — do that in Rust (e.g. `trim_last_grapheme`).

## External APIs
- **Verify every endpoint and field against real source or a live server before modeling it** — the published
  docs/OpenAPI specs have been wrong many times. Record verified caveats in `JELLYFIN.md` / `SEERR.md`.
- Jellyfin models are `PascalCase`, **including Bonfire** (it runs inside Jellyfin, whatever its docs show).
  Jellyfin leaves nulls out, plugins' answers included: a value that can be null in C# is a missing key here
  (`Option` or `#[serde(default)]`), or one item without it fails the whole list.
  Seerr models are `camelCase`.
- Optional request fields: `#[serde(skip_serializing_if = "Option::is_none")]` — sending `null` has caused
  500s. Seerr user-settings POSTs replace the whole object: GET, mutate, POST.
- On a non-2xx, read the response body into the error so logs/toasts show the server's message.
- A resume position comes from `get_item_with_position` (a list request), never `get_item_detail`: `/Items/{id}` can
  have an old one (JELLYFIN.md).
- One-off live diagnostics: a temporary `#[tokio::test]` using the saved config/token — run once, then delete.
  What it finds goes into the repo only without personal data (Development workflow).
- Jellyfin auth uses the `Authorization: MediaBrowser … Token="…"` header (not legacy `X-Emby-*`).
  `DeviceId` comes from `ensure_device_id()`; two machines must never share one.

## Platform notes (HTPC: NVIDIA Pascal legacy driver, KDE Wayland)
- NVDEC stride corruption → Settings → Advanced → Video filter `auto: yuv420p/yuv420p10le`.
- HDR passthrough (opt-in) on the in-window video path (Settings "Separate video surface" off, X11, or a
  subsurface setup failure) tags the whole window as PQ/BT.2020, so UI chrome shows wrong colours while it's on.
  With the separate video surface (default on Wayland) only the video is tagged.
- Some tone-mapping curves fail to compile on the NVIDIA GLSL compiler and stall the GL thread; switch curve
  (e.g. `bt.2390`) if HDR→SDR playback freezes.
- More in `DEVLOG.md` → "Known platform issues".

## Development workflow
1. Read the relevant files (and their TOC headers), then plan.
2. Implement; run build, clippy, and tests (commands above).
3. Update the TOC header of every modified `.rs`/`.slint` file (symbols added/removed **and** behaviour changes).
4. Docs, in the same commit:
   - `CHANGELOG.md` `[Unreleased]` — user-facing summary.
   - `PLAN.md` — a `- [ ]` line under **Live-test checklist** for anything not verified live. `Pending` is
     for genuinely open work only.
   - `DEVLOG.md` — the technical narrative (root cause, what was tried, why), dated, under the relevant topic.
   - `CLAUDE.md` — **only** when a durable rule, command, convention, or module boundary changes. Keep it
     short; no dated narratives here.
5. Commit each change on its own; push only when the user is ready to test (they say so, or confirm when asked at
   the end of a piece of work) — each push that touches `crates/`/`Cargo.*`/`assets/` builds the nightly that
   `fjord-bin-nightly` installs (~8 min on the dev machine; `scripts/check.sh` runs first, and nothing is published
   when it fails). Push to the current `release-X.Y.Z` branch, never to
   `main`. Large/risky work: a feature branch off the release branch.

**No personal data in the repo or its history** — it's public, and a commit can't be taken back without rewriting
history. Never in files, commit messages or test data: server/Seerr addresses, IPs, host names, machine paths, email
addresses, real ids or tokens, people's or profile names, the user's family or household, or titles from the user's
library (films, series, episodes, songs, albums, artists, playlists) — also not when quoting a log, screenshot or
user report. Use placeholders (`<server>`, `<id>`, `UserA`, "a film", "a playlist"). Check the diff for them before
every commit.

## Releasing
`main` only receives releases; work happens on `release-X.Y.Z` (the next version), branched from `main`.
1. `cargo audit` first: update what has a fix, note in DEVLOG.md what stays and why. On the branch: `workspace.package.version` X.Y.Z-nightly → X.Y.Z (+ Cargo.lock); CHANGELOG `[Unreleased]` → a short
   `[X.Y.Z] — <date>` section (New / Improved / Fixed) + a fresh empty `[Unreleased]`.
2. Merge into `main`, tag `vX.Y.Z` (annotated) on main, push both (ask first). CI publishes the release
   "Fjord vX.Y.Z" with the tarball and that CHANGELOG section (the run fails without it).
3. After CI, on `main`: `scripts/bump-packages.sh` (sets `pkgver` in `PKGBUILD` and `fjord-bin/PKGBUILD` and
   fjord-bin's sha256 from the published tarball, after checking it was built from the tag), commit, push;
   then branch the next `release-*` from `main` and set its version to that `X.Y.Z-nightly` (a nightly must
   never report the last release's version — Settings, the log and Jellyfin/Home Assistant show it).

## Testing
- Dev machine: AMD, KDE Wayland. HTPC: NVIDIA legacy (Pascal), KDE Wayland — the primary target, tested less often.
- Unit tests play things and change settings with the real code, so what reaches the computer they run on is a no-op
  under `cfg!(test)`: `save_config`, the screen and sleep blocks (`inhibit.rs`). What must end with Fjord (such a block)
  is a connection or descriptor Fjord holds, never a child process to clean up.
- Logs: `~/.cache/fjord/logs/fjord.log` (rotated `.1`–`.10`). HTPC logs: the `HTPC logs/` symlink in the
  repo root.
- Each log starts with `fjord version: r<count>.<hash>` — compare with `HEAD` before treating it as a live repro.
- Debug output needs Settings → Advanced → Log level = Debug (or `RUST_LOG`). Log generously at `debug!` on
  async/debounced/multi-step paths — silent paths have made live bugs undiagnosable before.
- The UI can't be driven from here: say "not live-tested" plainly and add the checklist item.
- Install on the HTPC: `makepkg -si` in the repo root (`PKGBUILD` = fjord: the latest release, from source),
  in `fjord-bin/` (the same release, pre-built) or in `fjord-bin-nightly/` (the current `release-*` branch,
  pre-built by `.github/workflows/build-release.yml` on the dev machine's self-hosted runner).

## Style
- Layout comes from the formatters (above), never by hand. `anyhow::Result` throughout (the library crates too), no `unwrap()` in library code.
- `fjord-api`, `fjord-player`, `fjord-seerr`, `fjord-music-assistant` never import Slint.
- Edition 2024: nested `if let`s are let-chains (clippy `collapsible_if`); an `unsafe fn` body puts its unsafe
  calls in an explicit `unsafe {}` block with a `// SAFETY:` line.
- Every `.rs`/`.slint` file opens with a `// ── <crate> · <filename> ──` header listing its major symbols
  (one line each); long files add `// ──` markers before major functions/blocks.
