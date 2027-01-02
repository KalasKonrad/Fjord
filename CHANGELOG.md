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

### New
- **Music from Music Assistant.** Fjord can be a player in your own
  [Music Assistant](https://www.music-assistant.io) server: pick it there, and
  songs from Spotify, radio and whatever else the server has play through this
  computer, with the music bar, Now Playing and the remote's keys as usual.
  Off by default: Settings → Integrations → "Play Music Assistant's music".
  Jellyfin's music still plays without it. After a long pause the song is
  still there, and Play goes on where it was.
- **All your music in one place.** Sign in to Music Assistant under Settings →
  Integrations, each profile with its own account there: through Home
  Assistant in the web browser, with a password, or with a token. When that
  server has your Jellyfin library too, Fjord's Music is one library: your own
  songs, Spotify and the other services together, each thing listed once and
  all of it in one queue. Home → Music has rows with what you played last, your
  playlists, radio, favorites, new albums and songs, and artists. Without an
  account, or while the server is off, Music shows Jellyfin's as before.
- **Songs and radio in the library.** Library → Music then also lists all your
  songs, to scroll, sort and search, and your radio stations, AI Radio's shows
  with their host included.
- **Search finds music, from your services too.** The search box over the music
  library now finds everything at once: artists, albums, songs, playlists and
  radio together under "All", what fits best first, and Artists, Albums, Songs …
  narrow it down. Your own music is there while you type; what Spotify and the
  others have follows about a second after you stop.
- **Search in the sidebar finds everything.** For every profile, with or without
  Music Assistant: films and shows, collections, episodes, people and music, a row
  of cards for each, and the row with the best match first. What Fjord knows
  already is there with every letter, the rest a moment after you stop typing.
- **Where your music is from.** Covers of what a service like Spotify has say so,
  your own files' have no label. The list of songs, playlists and an artist's
  songs say it of each song ("Local · FLAC 16/44.1", "Spotify"), an album's page
  once under its title, and Now Playing of the song that plays.
- **A highlight per dashboard.** Settings → Interface → "Dashboard highlight" has
  a new choice, "Per dashboard": Home, TV Shows, Movies, Collections and Music
  then each have their own.
- **Band and background together.** Another new choice for the dashboard highlight:
  the picture is as clear at the top as the band, and goes on, darkened, behind the
  rows.
- **A new calendar**, with its own place in the sidebar below Discover (the card
  "Full Calendar" in Discover's Coming Up opens it too). Each day shows its release's picture with the title and what it is: in
  theaters, streaming, on disc, or the episode. On the right is what comes out on
  the day you're on and after it, with posters and why it's there (on your
  watchlist, requested, in your library), new seasons marked. OK on a day opens
  its film or show, with several it goes into the list; Back returns to the
  calendar. It knows every episode of a running season, goes two months back,
  and has a Today button; the week starts as it does in your country.
- **Shuffle** beside Play All on an album's, playlist's and artist's page, and in
  their options menu: starts with any of the songs, not always the first. Play
  All now always plays in order, from the first.
  AI Radio's shows have it in their options menu too.
- **"Starting the playlist…"** with moving dots, from the press until the music
  plays: Music Assistant gathers all the songs of a playlist or an AI Radio show
  first, which can take many seconds.
- **Lyrics** for songs from Music Assistant too: in Now Playing and behind the
  music bar's ♪, following the song when they have times. The server looks for
  them in several places, which can take half a minute.
- **Play Similar Songs** in the options menu of a song, album, artist or playlist:
  a mix without an end, from all your services.
- **Add to Library** puts something a search found at Spotify and the like into
  your library, there too. **Remove from Library** takes it out again; your own
  files are never touched.
- The options menu also plays music next or adds it to the queue, to your
  favorites or to a playlist.
- **Put the queue in order.** In the queue panel, Right on a song leads to
  ▲, ▼ and ✕ to move it or take it out; the mouse shows them on the row it's
  over. For Jellyfin's queue and for Music Assistant's.

### Improved
- **New pages for films, shows, seasons and collections.** The picture fills the
  whole page, clear at the top right and darkened behind the rows, with a bigger
  poster and title, and the story right below the buttons. Pages of titles to
  request look the same way.
- **A show's page starts with Play**: "Continue S2:E4", with how much is left and
  when it ends. The page opens at the season you're in, at that episode. The
  button takes the place of the "Next Up" row.
- **Episodes have wide pictures** with number, title, and length or what's left.
- On a film's or episode's page, **Resume is the first button** when there's
  something to resume, with "Play from Start" beside it.
- One bright button a page: the others, and every ← Back, are quieter. Everything
  on a page starts at the same left edge. The pages of albums, playlists, artists
  and people have the same large title, without the dividing lines.
- **The player's controls are calmer and easier to read.** A large title with the
  episode below it, round buttons for playing, and a soft shadow behind it all.
  Every button is plain, only the one you're on is bright and says its name, and
  Stop isn't red any more. The same in "Up Next", "Skip" and Sync.
- **"Who's watching?" has larger pictures**, as large as the row has room for, and
  the lock of a profile with a PIN is no longer cut off. Signing in has one bright
  button, Connect.
- **Now Playing is calm and large.** A much bigger cover and title, in the middle,
  or at the left with the lyrics beside them; one row of round buttons like the
  player's, and what comes next as a slim strip at the bottom. Nothing else.
- **One line at the top of Library and Discover** instead of three: the title and how
  many, the sorting and filters, and the search field. With the remote: Up from
  the posters goes to the sorting, Right from there to the search field and, in
  Library, on to the letters. The Back button is gone there; the Back key, or
  Left at the start of the line, leads to the sidebar as before.
- **The dashboards have no title bar**, so the highlight's picture reaches the top of
  the screen.
- The mini player and the desktop's media controls name the show too when an
  episode was started from its own page.
- **Settings are calmer to read.** Playback, Subtitles & language and Interface say
  once, at the top, that each profile has its own, instead of on every row.
- **Searching your libraries is more forgiving.** The words can be in any order and
  come from the title, the artist and the album together ("song artist"),
  accents, signs and small slips don't matter ("dejavu", "acdc", a letter wrong
  or swapped), and what fits best comes first.
- **Music looks like music.** Albums, songs and playlists have square covers
  with the title and artist below, artists have round pictures: on the Music
  page, in the library, on an artist's page and in Search.
- The songs in the queue panel are lined up, and so are format, length and ♥ on
  the pages of albums, playlists and artists.
- The symbols in the round buttons (play, next, volume …) sit in the middle, not
  a little above it.
- The search box over the music library's albums also finds them by artist.

### Fixed
- **The Watchlist rows** showed only 20 titles of a longer watchlist, others at every
  start. They now have all of them, what you added last first.
- **Coming Up was nearly empty** until Discover had been opened, and then still
  missed a lot: of a long watchlist only some titles, different ones at every start,
  and not all running shows of a big library. It now has all of them.
- OK on Discover in the sidebar goes into the page, like on the dashboards.
- **Security:** when a film or song from your Jellyfin server didn't open and
  `yt-dlp` was installed, the player passed it the address, with your sign-in
  token in it. Other users of the same computer could have read it for that
  moment. `yt-dlp` is now only used for YouTube trailers.
- The libraries Fjord is built with are updated where they had known security
  holes.
- After a crash during playback, Fjord could keep the computer from going to
  sleep until you logged out. Now the block always ends together with Fjord.
- In the light theme the accent color was hard to see in the player and in Now
  Playing, which stay dark there.
- At the bigger text sizes the on-screen keyboard cut off "Space" and "Done".
- In a playlist with the same song twice, playing from the first one started at the
  last one, and everything between them was skipped.
- The log file, and the system journal when Fjord is started from the desktop, were
  full of terminal color codes.
- Search opened with only the last search's results after it had been left
  with something in the search field.
- Taking a song out of a shuffled queue shuffled the rest again.
- The library's posters fill the screen's width at every card size: with small
  cards a wide strip on the right stayed empty. And they have the right height:
  with small cards the rows overlapped, with large ones they had big gaps. The
  same in Discover's results, on an artist's page and in a collection.
- With no results in Library or Discover, Down and Back from the line at the top
  could leave nothing selected.
- Favorites did nothing in the music library, and its title said "All Artists"
  over albums and playlists too.

## [0.5.4] — 2026-12-30

A security fix. Please update.

### Fixed

- **Security:** a specially made address could make the player run a command on
  your computer, even start a program. Such an address could only come from your
  own Jellyfin server or from a trailer link, not from a normal film or song.
  All earlier versions have the problem. Addresses are now only ever opened.

## [0.5.3] — 2026-12-30

New colors from Fjord's own icon, a sidebar with everything in view, sign-in
without typing a password, and many fixes for profiles, Discover and resuming.
The full story of each change is in `DEVLOG.md`.

### New

- **Fjord's own colors:** the default look is now a deep night blue with
  turquoise, like the icon. The old gray and blue is one setting away
  (Settings → Interface → Theme → Dark gray). An accent color you've picked
  yourself stays.
- **Quick Connect sign-in:** type the server address, enter the 6-digit code in
  another Jellyfin app or on the web page, and you're signed in — no password to
  type with the remote. Works for Add Account too.
- **Key hints:** a small note in the bottom-right corner says what OK, Back and
  Menu do where you are, with the names from the remote, keyboard or game pad
  you used last. Off in Settings → Interface → Key hints.
- **The server's own libraries in the sidebar:** Settings → Interface → Library
  shows can list your libraries by their own names and in the server's order,
  instead of TV Shows, Movies, Collections and Music. Per profile.

### Improved

- **A sidebar that shows where everything is:** the four dashboards sit under
  Home and the full grids under Library, always in view. A grid shows as soon as
  the cursor rests on its entry. Browse All is now called Search.
- **Fjord keeps up with your other Jellyfin apps:** stop or finish something
  there, and the progress bars, Continue Watching, Next Up and an open page's
  Resume time follow. After a lost connection Fjord fetches what it missed.
- **One icon:** always the jellyfish on a night fjord, redrawn to be clear at
  small sizes, instead of one of six at random.
- A Home row that can't be loaded keeps what it showed instead of going empty.
- The player's Sync panel grows with Text size, and the last odd spacings follow
  the same scale as the rest.
- Jellyfin's Dashboard and Home Assistant show Fjord's real version instead of
  0.1.0.

### Fixed

- **An episode or film started from the beginning although it was half watched,**
  and stopping early erased the saved position.
- **Saving a profile took its libraries away** (Bonfire 2.0 and later). If you've
  edited a profile with an earlier Fjord, check its libraries.
- **A profile's age limit was never set.** If you've set "Max parental rating"
  from Fjord before, check it. This needs Bonfire 2.0 or later; with an older one
  Fjord asks you to update it before it saves changes to a profile.
- **An episode stood still when another program had the sound output.** The
  picture now starts, and the sound comes in as soon as the output is free.
- **The selected poster was cut off** at the edges of rows and grids, and pages
  didn't always scroll far enough to show the whole selected row.
- **The light theme had dark text on dark pictures.**
- **Back now really cancels:** a page that's still loading doesn't open later,
  and a sign-in you left doesn't switch the profile.
- **Switching profile could mix two profiles up:** Play, Not Watched, Home rows,
  Discover's search and requests, and the Seerr sign-in now stay with their own
  profile.
- **Discover:** filters and sorting work on search results; titles with a video
  from another site than YouTube open again; requested titles and watchlist stars
  are marked with a filter on, too.
- **Seerr:** Disconnect works at once, also when the server is down, and an
  expired sign-in no longer shows as "Connected".
- **Episodes vanished from Continue Watching and Next Up** for a while after you
  took the ♥ off their show.
- **Up Next's countdown was invisible with a minimized video.**
- Smaller fixes: a film's collection row shows right after the start too, Menu
  works on a show's More Like This row, only one button is lit on a film's page,
  an empty library no longer shows another one's posters, the queue panel fits at
  every Text size, the Resume button has room for its text, and "Incorrect
  password" no longer shows when the server is down.

*Range: [`v0.5.2...v0.5.3`](https://github.com/KalasKonrad/Fjord/compare/v0.5.2...v0.5.3)*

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
