# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html)
(applied loosely, since Fjord is an application, not a library with a public
API — a minor bump marks a genuine new capability pillar, a patch bump
marks further work within an already-established one; see the 0.2.x/0.3.x/
0.4.x entries below for what that looked like in practice).

Fjord didn't version its releases until 2026-07-29 — every commit before
that just carried the git-based build id (`r<commit-count>.<short-hash>`,
still logged on every startup and shown in Settings, alongside the semver
now). The versions from 0.1.0 through 0.4.2 were tagged retroactively on
that date, mapping the existing 806-commit history onto version boundaries
chosen at genuine, separately-shippable milestones (not evenly-spaced
commit counts) so this file reads like a real changelog rather than a
phase-by-phase commit dump. Going forward, new tags are cut the normal
way, at the point a version is actually released — `Cargo.toml`'s
`workspace.package.version`, a `git tag vX.Y.Z`, and a new section here
are bumped together as one step, not separately.

## [Unreleased]

- **New: Quick Connect sign-in.** The login screen has a Quick Connect button:
  type only the server address, and Fjord shows a 6-digit code to enter in
  another Jellyfin app or the web page where you're signed in (user menu →
  Quick Connect) — no password to type with the remote. It works for Add
  Account too and follows "Remember this login". If the server has Quick
  Connect turned off, the login screen says so.
- **New: key hints.** A small note in the bottom-right corner says what OK,
  Back and Menu do where you are — "OK Select · Menu Options · Back Go back" on
  a row of posters, "▲▼ Choose · OK Open" in the sidebar. It has a narrow strip
  of its own at the bottom, so it never covers anything. It names the buttons of
  whatever you used last: the remote's, the keyboard's (as bound in Key
  bindings) or the game pad's. It hides during video and over the on-screen
  keyboard. On for every profile; turn it off in Settings → Interface → Key
  hints.
- **Improved: a sidebar that shows where everything is.** Home now has its
  four dashboards (TV Shows, Movies, Collections, Music) indented below it, and
  a new Library entry holds the full grids of everything on the server — TV
  Shows, Movies, Collections, Music — always in view, which used to hide behind
  OK on a dashboard's entry (or a double-click). A grid shows as soon as the
  cursor lands on its entry (when you scroll past quickly, only the one you stop
  on is loaded); Right or OK goes in, Back or Left at the edge comes back to the
  sidebar. OK on a dashboard's entry now goes into its rows. Browse All is now
  called Search. When the window is too short for the whole list, it scrolls;
  your profile, Settings and Quit stay at the bottom.
- **New: the server's own libraries under Library.** Settings → Interface →
  Library shows can list the libraries as they're set up on the server — their
  names, in the server's order — instead of Fjord's four (TV Shows, Movies,
  Collections, Music). Each opens the matching grid; with two film (or show, or
  music) libraries, each shows only its own. A Playlists library opens the
  Music grid's playlists; books, photos and other kinds Fjord has no grid for
  are left out. Per profile; the four stay the default.
- **Improved: the last odd spacings follow the size scale.** About fifty gaps
  and paddings of 6 and 10 px (buttons, the on-screen keyboard, the player's
  panels, the sidebar, menus, card rows) are now 8 and 12 px like the rest, so
  some things sit a pixel or two further apart. The player's Sync ▾ panel now
  grows with Text size instead of cutting off its buttons from Large up.
- **New: Fjord's own colors.** The dark theme now matches the icon: a deep night
  blue with turquoise buttons, progress bars and highlights, instead of
  gray-black with Jellyfin's blue. The old look is one setting away: Settings →
  Interface → Theme → Dark gray, which brings its blue back too. The accent
  color has a new default, "From the theme"; a color you've picked yourself
  stays, and Turquoise and Blue can be picked for any theme.
- **Improved: one icon.** Fjord always has the same icon now — the jellyfish on
  a night fjord — in the app and in the app menu, instead of one of six at
  random. Its play symbol is darker and bigger, so it shows at small sizes too;
  the letters are cleaner and the jellyfish glows.
- **Fixed: the selected poster was cut off in places.** Its glow and zoom now
  have room everywhere: the first and last poster of a row, the edges of the
  library, Discover, collection and artist grids, the first and last cast photo.
  With a glow, everything on those screens starts a little further in, so titles
  and posters still line up. A collection taller than the screen now scrolls to
  the selected poster, a film, show, season or person page scrolls until the
  whole selected row is in view (a request page to its cast), and a zoomed cast
  photo or profile picture no longer covers the name below it. In a small window
  the logo above the profiles shrinks instead of sitting behind the heading, and
  Now Playing's cover shrinks further so Up Next stays in view.
- **Fixed: dark text on dark pictures in the light theme.** The titles on
  posters, and on film, show, season, collection and Discover pages with a
  picture behind them, are light now, like the story text and the details below
  them; the selected button's ring shows there too.
- **Fixed: the Resume button's text touched its edges** on a film's or
  episode's page.
- **Fixed: two buttons lit at once on a film's page.** On a film without a
  story text, Play stayed lit when you went down to More Like This.
- **Fixed: saving a profile took its libraries away.** With Bonfire 2.0 and
  later, the profile form (Manage Profiles) had no library list any more, and
  Save then gave the profile no libraries at all, even if you only changed its
  name; a new profile got none. The list is back. While it hasn't loaded, Save
  says so and saves nothing; if only the device list is missing, the profile
  keeps its devices. A profile with access to every library keeps that, also for
  libraries added later.
- **Fixed: a profile's age limit.** "Max parental rating" in the profile form
  never set a limit: Bonfire 2.0 and later refused to save, older versions
  ignored it without a word. The list now has the age ratings of your server's
  country, "Any" removes the profile's limit, and "Unchanged" (where an existing
  profile starts) leaves it as it is. If you've set a limit from Fjord before,
  check it. Needs Bonfire 2.0 or later: the versions up to 1.7.5 remove a
  profile's limit whenever anything about it is saved, even a new name, so with
  an old Bonfire Fjord now asks you to update it instead of saving. Adding a
  profile still works there.
- **Fixed: an episode began at the start again although it was half watched.**
  Now and then the Jellyfin server doesn't have the saved position when it's
  asked about one episode or film, although its Continue Watching list does.
  Fjord then began at 0:00, and stopping early erased the real position. It now
  reads the position where that list does — for playing from a poster or a
  show's page, and for the Resume button.
- **Improved: Fjord keeps up with what you watch in other Jellyfin apps.** When
  you stop something in another app, its progress bar moves on every poster in
  Fjord and it goes to the front of Continue Watching; a page that's open shows
  the new Resume time. Finish an episode there, and Next Up goes on to the next
  one, on Home and on the show's page. When the connection to the server was
  gone for a while, Fjord fetches what it missed once it's back. And a row on
  Home that can't be loaded keeps what it showed instead of going empty.
- **Fixed: episodes that vanished from Home for a while.** Taking the ♥ off a
  show took all its episodes out of Continue Watching and Next Up until Home
  loaded again, and so did starting a Next Up episode in another app for that
  episode.
- **Fixed: an episode that stood still because the sound was taken.** With
  audio passthrough, another program that wants the sound output (a video in a
  browser tab is enough) could take it between two episodes; the next one then
  stood still for several seconds or didn't start at all. Now the picture starts
  without sound, Fjord tries the output again every second, and the sound comes
  in as soon as it's free. If it stays taken, a message says so.
- **Fixed: the next episode's countdown was invisible with a minimized video.**
  "Up Next in 10s" with its Cancel button now shows above the page you're on.
- **Fixed: Menu did nothing on a show's More Like This row.** It opens the
  options there too, as on a film's page.
- **Fixed: Back while signing in to a profile.** During "Signing in…" Back
  closed the profile picker, but the switch happened anyway a moment later. It
  now stops the sign-in and the picker stays; the same goes for the account
  picker and for Add Account. Picking the wrong profile and switching again
  right away no longer shows the first one's Home rows in the second.
- **Fixed: Seerr's connection and the right profile.** Disconnect works at once,
  also when the Seerr server is down; before, it waited for the server, and
  switching profile meanwhile erased the other profile's Seerr sign-in. Closing
  Connect Seerr while it signs in now stops it. When a Seerr sign-in has
  expired, Settings says "Not connected" instead of still "Connected".
- **Fixed: "Incorrect password" with the server down.** Turning on "Remember
  this login" now says when the server doesn't answer. Bonfire group errors give
  a short reason instead of the whole request with the server's address.
- **Fixed: Discover's filters and the search.** Genre, rating, year and sort now
  apply to search results as they come in; before, they did nothing until you
  changed one while the results were showing, and setting it back to Any didn't
  bring the hidden titles back. With a narrow filter Fjord looks through up to
  ten more pages of results by itself. Clearing the search with filters on
  shows the filtered titles again instead of an empty page.
- **Fixed: titles in Discover that couldn't be opened.** A film or show with a
  video from another site than YouTube couldn't be read at all: its page didn't
  open, and it was missing from the Requested and Watchlist rows and the
  calendar.
- **Fixed: Play from the previous profile.** Pressing Play, Play All, Add to
  Queue or Play Next and then switching profile while the server was still
  answering could start the film or music in the new profile, or put it in its
  queue.
- **Fixed: Not Watched from the previous profile.** Switching profile while the
  Movies or TV Shows dashboard was refreshing its Not Watched row could put the
  old profile's row in the new one, or bring up the login screen with "Session
  expired".
- **Fixed: missing marks in Discover with a filter on.** Titles you've already
  requested now offer Edit and Cancel instead of Request there too, and titles
  on your watchlist have their star.
- **Fixed: Discover showed the previous profile's things.** After switching
  profile the last search and its results were still there, and so were the
  rows — with the other profile's requests — until the new ones had loaded, or
  for good when the new profile has no Seerr. Discover now starts empty.
- **Fixed: a film's collection was missing right after the start.** When you
  opened a film before Fjord had read the collections, the row with the other
  films of its collection didn't come. It now shows as soon as they're there.
- **Fixed: Back while a page loads.** Pressing Back during the loading circle
  could still open the actor, album, artist, collection, season or Discover
  title a few seconds later, and Play on the film or show you were on did
  nothing until you opened it again. Back now stops the page that's loading and
  leaves the one you're on as it was — also when that was another film opened
  from More Like This — and no error message comes up for it afterwards.
- **Fixed: an empty library showed the posters of the one before it.**
- **Fixed: the queue panel ran off the screen's right edge** with Text size
  Large or bigger, cutting off Clear All and the ✕ buttons.
- **Fixed: Jellyfin saw every Fjord as version 0.1.0.** Fjord now tells the
  server its real version, so the Dashboard's sessions and devices and Home
  Assistant's Jellyfin integration show the version that's actually running.
  Nightly builds now call themselves the next version with `-nightly`
  (0.5.3-nightly) instead of the last release's number — in Settings, the log
  and Jellyfin; Settings and the log also keep the exact build (r<count>.<hash>).

## [0.5.2] — 2026-11-21

Game pads, a light theme, the desktop's media keys and a player you can work
with just the remote — plus a regrouped Settings and an upscaler. The full
story of each change is in `DEVLOG.md`.

### New

- **Game controller support:** an Xbox 360 pad (or another pad gilrs knows)
  works like the remote — D-pad or left stick to move, A to select, B to go
  back, and menu, search, play/pause, seeking and volume on the other buttons.
  Its buttons show in Settings → Key Bindings and can be rebound. Pads can be
  plugged in while Fjord runs.
- **The player's controls work with the remote:** Up or Down brings them up,
  Left/Right move along the buttons and Enter presses one, so audio tracks,
  subtitles and the subtitle/audio delay can be changed with just a D-pad. OK
  pauses and resumes; Back hides the controls, a second Back stops. The volume
  moved to + and - (and the pad's right stick).
- **Media keys and the desktop's media controls (MPRIS):** Play/Pause, Next,
  Previous and Stop keys work, and KDE's media widget, the lock screen and KDE
  Connect show what's playing with its cover and can pause, skip, seek and set
  the volume.
- **A light theme** (Settings → Interface → Theme: Dark, Light or Like the
  desktop) and an **accent color** (blue, purple, teal, green, orange or pink),
  both per profile.
- **Upscaler** (Settings → Picture): Default, Sharp or FSR 1, with a SCALER line
  in the stats overlay. **HD video in 4K** (TV & display): 1080p and smaller
  video at 24, 25 or 30 fps switches the TV to 4K so the Upscaler scales it,
  while the desktop can stay at 1080p.
- **The profile and account pickers say when the Jellyfin server isn't
  answering,** and an account whose server is down isn't opened.

### Improved

- **Settings are easier to find:** new Picture and Music sections, Display is
  now TV & display, each section starts with a line saying what it's for, and
  a setting another one rules out is grayed with the reason instead of hidden.
- **Readable track names:** "English · SDH · SRT", "Spanish (Latin America)",
  "E-AC3 5.1" instead of bare codes.
- **The remote and the mouse agree:** Left reaches ← Back on every page, and
  clicking a button, poster or setting moves the remote's focus there.
- **The end-of-episode prompts** (Skip Intro, Skip / Don't Skip, Up Next) are
  one panel in one place; Up Next's "Skip" is now "Keep Watching".
- Consistent text sizes, spacing and rounded corners; empty pages say so; the
  stats overlay's color rows say what they mean; Motion interpolation shows
  when it can work; dashboard rows can be dragged with the mouse.
- A shorter pause when a video ends or the next episode starts.
- **New installs use Video sync = display-vdrop,** which is smoother than
  "audio". Existing settings stay as they are.
- A log folder on a network drive that drops out keeps its lines until it's
  back.

### Fixed

- **No desktop sound after stopping a film that switched the TV's mode**
  (HDMI audio device): the TV now switches back only once the player has let
  go of the audio device.
- **Fjord could crash while quitting** on NVIDIA after playing a video.
- **A film could play in the desktop's mode** when the graphics driver refused
  the 4K switch right after the HTPC woke; Fjord now checks and tries again.
- **The stats overlay made playback stutter** while it was open.
- **Resume on a film's page** started from where you were when you opened the
  page; the page now updates after playback.
- **KDE dimmed the screen while you used the game pad,** and a pad press didn't
  wake it.
- **Discover stuck on "Loading…"** when Seerr couldn't be reached; it now
  offers Retry.
- **A Jellyfin server that was down looked like an expired sign-in,** with the
  raw error on screen.
- Smaller remote and pad fixes from a code review: the controls bar's focus no
  longer carries into the next video, ← Back keeps its focus, pad buttons don't
  type into search fields, one focus ring while Up Next shows, and more.

*Range: [`v0.5.1...v0.5.2`](https://github.com/KalasKonrad/Fjord/compare/v0.5.1...v0.5.2)*

## [0.5.1] — 2026-11-08

Dashboards and looks you can set up yourself, a reworked music screen and
Settings, Jellyfin 12 support and smoother video. **Fjord now needs Jellyfin
10.9 or newer** (tested with 10.11 and 12.2). The full story of each change is
in `DEVLOG.md`.

### New

- **Choose your dashboard rows:** hide the rows you don't use on Home, TV
  Shows, Movies, Collections and Music, and move the others up or down
  (Settings → Interface → Dashboard rows).
- **Dashboard highlight:** the selected item shown large, with its backdrop,
  title, year, rating, length and the start of its story. As a band at the
  top, as the background, or off.
- **Choose how the selection looks:** focus ring color, thickness, line or
  glow, glow strength, what glows and transparency. The selected picture can
  zoom a little.
- **Text size and card size**, each from Small to Huge.
- **Screensaver while music plays:** the picture goes black after a set time
  but the TV stays on. A ☾ button turns it off until the music stops.
- **Now Playing background:** the song's cover, blurred, behind the screen.
- **A song's format and quality** in track lists, the music bar and Now
  Playing ("FLAC · 16-bit / 44.1 kHz").
- **An artist's tracks without an album** show under the albums on the
  artist's page.
- **Copy settings from another profile** (Settings → Profiles).
- **How long the player controls and messages stay up** can be set; the
  subtitle background box has levels from Light to Solid; Auto-open Now
  Playing has a delay.

### Improved

- **Settings is organized by task:** Playback, Subtitles & language, Display,
  Audio, Interface, Profiles, Integrations, Key Bindings, Advanced. Per-profile
  settings carry a "Profile" tag, and more of them are per profile now.
  Descriptions show in full, and error messages say what went wrong without raw
  technical text.
- **Music:** a bigger Now Playing screen with the controls under the cover, the
  music bar's controls grouped, and longer song names in Up Next.
- **Fewer freezes:** no pause at every song change, and the first visit to
  Discover and its first title no longer stop the screen for a second or more.
  Less work while a video is paused.
- **The server's disks waking up:** Fjord keeps waiting for the first file of
  the day instead of restarting the request.
- **Screens line up:** Back sits top left on every page, titles, search fields
  and rows start at the same edge, and posters fill the whole card with the
  title over them. An empty search says "No results".
- Fjord appears at once even when its log folder is on a network drive that
  isn't connected yet.
- Three packages: `fjord` (the latest release, from source), `fjord-bin` (the
  same, pre-built) and `fjord-bin-nightly` (the development build).

### Fixed

- **Video turning choppy for a few seconds now and then** with a display
  "Video sync" mode (display-vdrop/-resample/-adrop). mpv was never told the
  display's refresh rate, so those modes, and Interpolation, never switched on.
- **True 24 fps films** now get 24.00 Hz when the TV has it, instead of 23.98
  Hz with a small hitch every 42 seconds.
- **Jellyfin 12:** Skip Intro and Skip Credits work again (read from Jellyfin's
  media segments), and live updates connect on 12.2.
- The screen could go dark during long music sessions; Fjord now keeps it on
  while anything plays.
- Discover showed titles you have only in 4K as not in your library.
- Songs added to the queue never played while a playlist was on repeat.
- A song or video that took long to start began again from the top.
- Pages opened from other pages could land underneath or ignore the remote
  (e.g. an album opened from an artist page); every page now opens on top and
  Back returns to the one before. Artist pages with many albums now scroll
  with the remote.
- The remote did nothing on the account screen at startup; two things could
  look selected at once; display-sync choices picked from the opened list did
  nothing; removing a track from a playlist needed a mouse.
- A page could show a long code instead of its name, and View Details on a
  collection opened the movie page.
- "1 tracks" and similar counts; long titles cut off in dialogs.

*Range: [`v0.5.0...v0.5.1`](https://github.com/KalasKonrad/Fjord/compare/v0.5.0...v0.5.1)*

## [0.5.0] — 2026-10-14

Household profiles, real HDR, display sync and a remote-friendly keyboard,
plus a security pass. The full story of each change is in `DEVLOG.md`.

### New

- **Household profiles** with the Bonfire/JellyProfiles plugin: a "Who's
  watching?" picker, profile switching from the sidebar without restarting,
  create/edit/delete profiles (name, avatar, PIN), auto-lock after sitting
  idle, connected households (Bonfire groups) and server-admin tools.
  Accounts and profiles are separate layers, each account with its own
  "Remember this login" choice.
- **HDR passthrough on Wayland.** The video is drawn on its own surface under
  Fjord's window, so only the video is marked HDR and menus keep their
  colours (Settings → Video → HDR → "Separate video surface", on by default),
  and 10-bit video stays 10-bit on a 10-bit screen. Opt-in: "Use Fjord's own
  10-bit buffers".
- **Sync display to source:** the display switches to the video's resolution,
  refresh rate and HDR mode before the video starts (KDE, via
  `kscreen-doctor`), with default modes, an output picker and an option for
  trailers.
- **On-screen keyboard** for every text field, with ◀ ▶ keys to move the
  caret, editing in the middle of the text, and a Settings switch to turn it
  off.
- **Full keyboard/remote navigation** for login, the account and profile
  pickers, profile editing, Manage Profiles and Connect Seerr.
- **Trailer button on movie and series pages** — a trailer file on your
  server first, else YouTube (needs yt-dlp).
- **Seek-bar preview thumbnails** when the server has trickplay images.
- **Seerr Blocklist**, a **"Coming Up"** row on the Home/TV/Movies dashboards,
  and a self-tidying watchlist (watched items are removed; still-airing
  series stay).
- **Skips fade** to black instead of cutting (duration in Settings; audio
  fades too, or mutes for passthrough).
- Confirmation before Sign Out, disconnecting Seerr, clearing the play queue,
  cancelling a request and deleting a profile.
- A context menu on season tabs; "Disc N" separators on multi-disc albums;
  cast and crew on Discover pages open their person page; "CLR IN"/"CLR OUT"
  rows in the stats overlay.
- `fjord-bin`: a pre-built binary package (no Rust toolchain needed).

### Improved

- **"Not watched" on the TV dashboard** now lists series you haven't started
  and appears at once (it took up to 20 seconds).
- **Library posters appear as they load**, top of the grid first; sidebar
  tabs fade instead of cutting, and switching between them is faster.
- **Trailers:** the Trailer button checks the trailer first ("Checking…" →
  "▶ Trailer" / "No trailer"), tries other trailers when one is blocked,
  remembers results for 30 days, and restarts a trailer that hangs while
  opening.
- **Playback holds up better:** a slow drive or a short network outage no
  longer ends playback or jumps to the wrong episode.
- Repeat All works outside albums.
- Server addresses can be typed without `http://`/`https://`.
- "View Details" is the last entry in every context menu; requesting a title
  shows a single toast.
- Ten previous session logs are kept, with local-time timestamps; the Tone
  Mapping setting explains each option.
- UI toolkit updated to Slint 1.18.

### Fixed

- **Security:** a Jellyfin server (or anyone tampering with an `http://`
  connection) could make Fjord write files anywhere in your home folder.
  Sign Out now also ends the session on the server. The settings file and
  logs are readable only by you, the log no longer contains your access key,
  Fjord says when a connection isn't encrypted, and libraries with known
  problems were updated.
- Live updates now work with `https://` Jellyfin servers.
- Turning HDR passthrough off didn't fully disable it, so the Tone Mapping
  curve could be skipped.
- 4K films pausing about two seconds in; a video or trailer that wouldn't
  open leaving a black screen; audio-only black screen on the first video.
- "Skip intro" missing and chapters lost when a video was slow to start; Up
  Next and skip countdowns running while paused; Stop right after Play
  resetting the resume position.
- Multi-disc albums playing out of order; Repeat One on a single song; new
  playlists showing up late.
- Subtitle type "Hearing Impaired"/"Forced" had no effect.
- Key bindings: case and Caps Lock mattered, and rebinding got stuck or
  silently took a key from another action (it now asks first).
- Browse All ignoring the arrow keys after a visit to its search field; the
  Movies library showing no posters when Discover was opened first; the
  Discover search briefly showing "No results".
- Hard-to-see or stuck focus highlights; raw HTML in overviews and bios; "0
  episodes" for unaired seasons; settings occasionally not saving; a second
  Fjord window opening from the launcher.

*Range: [`v0.4.2...v0.5.0`](https://github.com/KalasKonrad/Fjord/compare/v0.4.2...v0.5.0)*

## [0.4.2] — 2026-07-19 – 2026-07-29

Watchlist, calendar, and Seerr data woven into the app's existing screens
instead of only living behind the Discover tab.

- Seerr Watchlist: add/remove from the Discover context menu or a
  RequestDetailScreen button, with a universal ★ badge on every card
  everywhere it appears — Discover, the Home/Movies/TV dashboards, and
  native Jellyfin library cards for items already owned.
- Release Calendar: a month-grid screen plus a "Coming Up" Discover row,
  sourced from watchlisted items, active requests, and ongoing
  (`Status == Continuing`) library series.
- Deep Seerr integration into existing native screens: Person gains an
  "Other Work" row, Detail/Series gain "Recommended", Collection gains
  "Missing From This Collection", and Series gains "Missing Seasons" with
  per-season request-status pills and a preselected Request Options flow.
- Widened the subtitle position range (50–150%, up from 50–100%) after
  confirming against the real mpv manual that 100 was never meant to be
  the screen edge.
- A long tail of real bugs found and fixed via live HTPC testing: a
  Watchlist API deserialize gap, a Coming Up row that silently never
  reached the UI (an off-thread `AppState` write that failed silently — a
  recurring failure mode this project had to learn to watch for), a
  startup self-deadlock from a re-entrant mutex lock, a watchlist star
  that never survived a screen rebuild, and the removal of all 209
  U+FE0E variation selectors across the UI as a likely source of tofu
  glyphs on the HTPC's font stack.

*Range: [`715410e`](../../commit/715410e)..[`196e642`](../../commit/196e642) (20 commits)*

## [0.4.1] — 2026-07-16 – 2026-07-18

Quality profiles, filters, and the full request lifecycle.

- Radarr/Sonarr quality profile picker and tag picker for requests.
- Redesigned RequestDetailScreen: rating badge, collapsible overview,
  Cast & Crew row, streaming-provider panel.
- Discover Filters: type, genre, sort order, rating, year, and streaming
  provider — both a filtered-browse view and a client-side pass over
  search results.
- Watch Trailer, playing Seerr's YouTube trailer links through mpv's
  `ytdl_hook`.
- Streaming Region, Display Language, and Discover Language settings
  written back to the connected Seerr account; the `seerr_enabled` toggle
  now actually gates the whole integration live.
- Full request-lifecycle context menu: View Details, Request, Edit
  Request, Cancel Request, Approve, Decline.

*Range: [`6b9d48e`](../../commit/6b9d48e)..[`715410e`](../../commit/715410e) (35 commits)*

## [0.4.0] — 2026-07-15 – 2026-07-16

Discover screen + request flow — the pivot from "Jellyfin viewer" toward
"general media client" begins.

- New Discover tab: search, plus Trending/Popular/Upcoming landing rows.
- Per-item request submission via a Request Options modal (2K/4K quality,
  per-season picker for TV).
- A "Requested" row, and opening an already-owned item redirects straight
  to its real Jellyfin detail page instead of the Seerr one.
- Every new Seerr endpoint and response shape was verified directly
  against Seerr's real TypeScript source rather than the OpenAPI spec,
  which this integration repeatedly found to be incomplete or wrong.

*Range: [`5150e9d`](../../commit/5150e9d)..[`6b9d48e`](../../commit/6b9d48e) (8 commits)*

## [0.3.4] — 2026-07-09 – 2026-07-15

Feel and consistency polish.

- Universal press/click feedback animation, working identically for mouse
  and keyboard.
- Configurable global scroll/animation speed (0–500%), `FadeGate` for
  screen exit fades, `ease-out-expo` easing.
- Bundled Inter (default UI font, user-selectable) and Noto symbol fonts,
  so icon glyphs render consistently regardless of what's installed on a
  given HTPC.
- Fjord's own client version shown in Settings, configurable seek step,
  subtitle appearance settings, per-series remembered audio/subtitle track.

*Range: [`9b27c5a`](../../commit/9b27c5a)..[`5150e9d`](../../commit/5150e9d) (29 commits)*

## [0.3.3] — 2026-06-28 – 2026-07-09

Sync hardening, playlists, and a caching/performance pass.

- Incremental WebSocket delta sync with focus safety; self-healing 404s
  for ghost items; artwork revalidation via `ImageTags` sidecars.
- Full Jellyfin Playlist API (list/create/add/remove/items), a Playlists
  library view, and an Add-to-Playlist context-menu picker.
- Auto mark-played at the credits trigger, with a rewind-revert safety
  net so skipping back out of the credits un-marks it again.
- Screen-open result caching (six caches, persisted to disk) and an
  opt-in full-library metadata/image prewarm.
- Two full-codebase code reviews. **CR10** (25 findings): a
  `Handle::current()` panic in artist/album favorite/played callbacks, a
  Jellyfin auth token leaking into playback-URL log lines, the Quit
  keybinding being silently stealable by the queue panel (now a global
  `Ctrl+Q`), a WebSocket UTF-8 panic that could kill the reconnect loop
  permanently, sign-out deleting `device_id` and settings instead of just
  auth, and Up Next resolving the next episode read-only instead of
  marking it played prematurely. **CR11** (16 findings, everything added
  since CR10 — gapless playback, the persistent queue/playlist model, Now
  Playing, Jellyfin playlists): a BoxSet card that tried to play a dead
  stream URL, a WS delta-refresh task that wasn't covered by the
  sign-out abort handle, three screens missing the post-mouse-use
  keyboard-focus re-grab, and a gapless edge case that could report a
  track as playing when it never produced audio.

*Range: [`a7fe2dd`](../../commit/a7fe2dd)..[`9b27c5a`](../../commit/9b27c5a) (130 commits)*

## [0.3.2] — 2026-06-28

Playback queue, MusicPlayerBar, gapless, Now Playing, Lyrics.

- Playback queue: Play Next / Add to Queue from the context menu, a queue
  viewer panel.
- Playlist backend with Prev/Next/Shuffle/Repeat, and the MusicPlayerBar
  bottom-bar layout.
- Gapless music playback (same mpv instance, no gap between tracks).
- A fullscreen Now Playing screen with synced lyrics.

*Range: [`a2a92fc`](../../commit/a2a92fc)..[`a7fe2dd`](../../commit/a7fe2dd) (3 commits)*

## [0.3.1] — 2026-06-25 – 2026-06-27

Music library core.

- MusicDashboard, AlbumScreen, ArtistScreen, and audio playback.
- Favorites rows on the Music dashboard, an Artists/Albums view toggle
  with full keyboard navigation, and a redesigned music sort bar.
- **CR8**: six Collections-screen bugs (a blank screen on a failed BoxSet
  fetch instead of a toast, `show-collection` surviving sign-out and
  routing keys to a null client, a stale-request race on rapid re-open).
  **CR9**: a fallback so a BoxSet dashboard card still opens correctly
  before the library grid has ever populated `all_collections`, and two
  poster-loading races that could overwrite the wrong library grid if the
  user switched tabs mid-fetch.

*Range: [`b3b1fa3`](../../commit/b3b1fa3)..[`a2a92fc`](../../commit/a2a92fc) (60 commits)*

## [0.3.0] — 2026-06-25

WebSocket real-time events, chapter navigation, Collections screen.

- Phase 41: WebSocket-driven real-time sync begins (library changes,
  favorites, playback state).
- Chapter navigation (`,`/`.` keys, seek bar tick marks, OSD) and
  sub/audio delay adjustment (`z`/`Z`/`x`/`X`), both with mouse-accessible
  panels in the player controls bar.
- A new Collections library screen, with its own dashboard rows and disk
  cache.

*Range: [`fb56b28`](../../commit/fb56b28)..[`b3b1fa3`](../../commit/b3b1fa3) (9 commits)*

## [0.2.3] — 2026-06-21 – 2026-06-25

Mini-player redesign, library grid sort/filter, error toasts.

- Floating corner mini-player bar, replacing the old sidebar-docked
  version.
- Library grid sort/filter/search with an alphabet scrubber (Phase 34).
- Error toast notifications (Phase 35).
- Two full-codebase code reviews. **CR6** (13 findings): sign-out now
  actually clears episode/collection caches, `movies_fetched`, and every
  overlay flag; `get_all_movies`/`get_all_series` paginate through a
  shared helper instead of risking a silent truncation on a large
  library; season-screen portraits load in parallel instead of trickling
  in. **CR7** (15 findings): a duplicated always-skip auto-advance path
  that raced against the natural-end fallback, Next Up's favorite flag
  hardcoded false, and several dead/backwards keyboard-nav guards on the
  season/series header buttons.

*Range: [`509f312`](../../commit/509f312)..[`fb56b28`](../../commit/fb56b28) (61 commits)*

## [0.2.2] — 2026-06-21 – 2026-06-23

Detail/Series/Season content enrichment + Person screen.

- Cast and crew portraits, a collection row and similar-items row on the
  movie detail page, collapsible Storyline sections.
- A full season detail screen, series detail UX polish (watched button,
  poster badges, season focus).
- A new Person screen (portrait, bio, filmography).
- **CR5**: post-detail-enrichment bug fixes — a cast portrait index
  mismatch, `fetch_movie_collections` not spawned on the auto-login path,
  a CastRow focus-ring visibility bug, and stale collection/similar-items
  models surviving a Back navigation.

*Range: [`e067f6c`](../../commit/e067f6c)..[`509f312`](../../commit/509f312) (99 commits)*

## [0.2.1] — 2026-06-14 – 2026-06-21

Settings matures, player UX polish, Intro Skipper complete.

- Two-pane Settings screen with live keybinding rebinding.
- Netflix-style Up Next banner, a transient volume overlay (SPDIF
  passthrough-aware), subtitle language/type preferences.
- Player UI redesign (seek tooltip, buffering overlay), per-format SPDIF
  passthrough toggles (AC3/EAC3/DTS/DTS-HD/TrueHD).
- Per-segment Intro Skipper skip modes with configurable timers.
- Three full-codebase code reviews. **CR1** (10 findings): stale
  intro/credits background tasks, a report-ordering bug, pause desync, a
  semaphore bypass, auto-login timeout handling, and a Not-Watched timer
  timestamp bug — plus a `reset_playback_ui`/`fetch_image_cached` cleanup
  pass. **CR3** (9 findings): hidden video-latency-hacks activation, a
  SPDIF warning that misfired with every format switched off,
  seek-dragging getting stuck on Wayland, and a null-deref crash in
  deinterlace-setting deserialization. **CR4** (10 findings): a
  `Player::new` error-cleanup gap, poster-loader panics not flushing
  their `JoinSet`, an Up Next countdown off-by-one, and a mid-session 401
  not redirecting to the login screen.

*Range: [`a2419c9`](../../commit/a2419c9)..[`e067f6c`](../../commit/e067f6c) (202 commits)*

## [0.2.0] — 2026-06-12 – 2026-06-14

Context menu + canonical state store.

- Right-click / `C`-key context menu: Mark Played, toggle Favourite, Play
  from Start.
- A canonical `update_item_user_state` store keeps `FjordState` in sync
  across every card model after a played/favorite toggle, instead of each
  call site patching its own copy.

*Range: [`e5d397e`](../../commit/e5d397e)..[`a2419c9`](../../commit/a2419c9) (104 commits)*

## [0.1.0] — 2026-06-11 – 2026-06-12

Proof of concept.

- The mpv render API works: OpenGL FBO compositing with Slint,
  `report_swap()` called every frame for genuine vsync feedback — the
  reason this project exists, since every Flutter/`media_kit`-based
  Jellyfin frontend skips this call and stutters on NVIDIA legacy drivers
  under Wayland.
- A minimal but real client around it: login, movie/TV library grids with
  posters, item detail pages, series → season → episode drill-down, and a
  keyboard-driven player with subtitle/audio track panels.

*Range: [`b285c38`](../../commit/b285c38)..[`e5d397e`](../../commit/e5d397e) (45 commits)*
