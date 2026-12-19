# Changelog

## [Unreleased]

## [0.6.2] - 2026-12-19

### Added

- Wayland: the seat runs on sway, set up as a kiosk compositor
  (`scripts/liteaura-compositor.sh`): the shell full screen with no borders,
  every output at scale 1 (the interface scale stays the shell's own zoom),
  no Xwayland, the keyboard from `/etc/default/keyboard`. The login screen,
  every account's session and the live session start it; there is no X
  server and no window manager any more. sway starts on NVIDIA's own driver
  too (`--unsupported-gpu`, with software cursors there).
- Screen capture on Wayland: a new crate, `shiny-wlcapture`, reads the
  screen with `wlr-screencopy` (pure Rust, shared memory, damage tracking).
  Screenshot and Capture use it on the LiteAura session and keep X11 for
  older hosts; copying a screenshot goes through `wl-copy`.
- `scripts/sway-headless.sh`: a headless sway for visual tests and the
  Capture end-to-end test, in place of Xvfb.
- The login screen can start another desktop. When GNOME, KDE Plasma, Xfce
  or any desktop with a session file is installed, a monitor icon in the top
  right corner opens a menu of LiteAura and those desktops, remembered for
  each account. `shiny-auth` checks the choice as root against the system's
  session files and starts `shiny-desktop@<user>.service`, which runs the
  desktop (Wayland directly, X11 under xinit); when it ends, the login screen
  comes back. A child's account always signs into LiteAura. New crate
  `liteaura-sessions`.
- Files: the grid view is a gallery. Subfolders sit on top as large glyphs;
  the files follow newest first under a heading per day, photos and videos
  in justified rows at their own proportions (a video wears its duration),
  documents as sheets of paper with their first page. A filter in the bar
  shows all files, only photos, only videos or only documents. The places
  start as a rail of icons that opens with their names, and with the
  monochrome icon set each standard folder wears a glyph of what it holds.
- Files: the path reads better: 14px, the folder on screen in the text
  colour. In a narrow window and on a phone only that folder is named,
  whole; a tap on its name opens its parents and its actions.
- Launcher: the search finds the settings by name, in the user's language
  or in English ("tema", "tap to click", "whisper"), and opens Settings on
  the field, scrolled into view and ringed for a moment, on the right page
  of a paged section. Plugins come first, then the settings, then the files:
  grid and mosaic switch to that order while typing. The server reads the
  settings from the Settings sources themselves, so a new setting is found
  with no list to keep.
- Icons: a third icon set, FrostedGlass (by slawomir, GPL-3.0, from the KDE
  store), in *Settings → Appearance → Icon set*: plugin icons as frosted-glass
  tiles, coloured folders, file types and trash, one artwork for the light
  and the dark theme. The converter keeps its blur, shadow and grain, drops
  the definitions nothing draws and writes an outline drawn several times
  once: 474 KB instead of 656 KB, pixel for pixel like the original.

### Changed

- Settings › Mouse & touchpad and the physical keyboard talk to sway over
  its IPC socket (`src/services/sway_ipc.rs`) instead of X11: the options
  are applied once when the session's compositor comes up and sway keeps
  them for devices plugged in later. The server no longer depends on x11rb.
- The deb depends on `sway`, `qt6-wayland` and `wl-clipboard` instead of the
  X utilities; the session unit runs `shiny-session` directly (no `xinit`).
- The live image has no X server, LightDM or matchbox: the live session is
  `liteaura-live-kiosk.service` on tty1, the same way an installed seat runs.
- The login screen and the live session take the screen over from Plymouth with
  `plymouth quit --retain-splash`, so the boot animation stays up until the
  first frame instead of dropping to a console.
- The optional LightDM path installs a Wayland session entry
  (`/usr/share/wayland-sessions/shiny.desktop`).
- Launcher: a plugin's icon is the tile itself, drawn at the full 80px (52px
  in the mosaic) with no plate, border or padding behind it. Keyboard
  selection marks the whole item, icon and name, with a soft background.
- Files: photo and video thumbnails are JPEG unless the picture has
  transparency: on eight phone photos a 512px thumbnail went from 284 KB to
  41 KB (-86%), a video's from 300-780 KB to 26-36 KB. A portrait video's
  thumbnail keeps its shape (288x512 instead of 512x910).
- Files: folder listings carry each picture's width and height, so the
  gallery lays out before its thumbnails arrive (400 photos in about 11 ms).

### Removed

- `scripts/liteaura-kiosk.sh`, the old X11 development session.

### Fixed

- Capture: a recording of a mostly still screen lasts as long as it ran.
  The finished MP4 got decode timestamps spaced at a guessed frame rate
  (a 4 s recording came out 0.8 s long), and frames a few ms apart could
  share a timestamp; the join now takes them from the presentation
  timestamps, which stay at least 1 ms apart in the encoder's own clock.
- The login screen and every session are registered with logind as Wayland
  sessions of LiteAura (`XDG_SESSION_TYPE=wayland`, `XDG_SESSION_DESKTOP=liteaura`
  in their units); `loginctl` showed them as `tty`.
- Settings > Mouse & touchpad was in English in 24 languages: its 19 texts
  are now translated in all of them, in the window and in the launcher's
  search of the settings.
- Icons: plugin icons painted with the gradients of another icon when the
  set reuses gradient names (the dock showed FrostedGlass tiles in the wrong
  colours); they now get ids of their own like every other icon, and so do
  the icon copies in the window menu and the launcher's window previews.
- Icons of a coloured set no longer take the colours of another icon on the
  same page: the ids inside each inlined SVG are made unique, so the
  Infinity folders show their own gradients side by side.
- The plugin builder's instructions in a Python chat no longer name the Rust
  build command (the line about store plugins mentioned it in every chat).
- A plugin library the server refuses (built for another host) is no longer
  tried again every ten seconds, with the same warnings each time, while its
  files stay the same.
- A plural text without a translation shows its number instead of `{count}`
  (the Updates overview read "{count} updates ready").

## [0.6.1] - 2026-12-19

### Added

- Browser: the page no longer leaves a blank where a menu covers it or along
  the edge of a window being dragged. The shell photographs the page (new
  `snapshot` view op, `viewSnapshot` capability) and the window draws the
  picture under it: a menu's round corners show the page, and while a window
  moves, is resized or slides to another workspace the picture stands in for
  the page and moves in the same frame. A picture is kept ready under the page,
  so a menu opens straight onto it. The window's resize grip shows over the
  page again. After the first picture the shell sends only the squares of the
  page that changed (or nothing, when it is still): about a tenth of the data
  for a page with a clock, none for a page at rest. A page that stays still is
  photographed less and less often (up to every 20 s). The resize grip takes
  the press when the pointer is on it, instead of the page's scrollbar. Needs
  the new shell; with an older one nothing changes.
- Desktop widgets stay under the windows in the free "Windows" layout; only
  tiles or a fullscreen window cover them. Under windows they drop their
  backdrop blur, so dragging a window over them stays smooth.
- Smoother workspace switches: the slide no longer restyles the whole app
  every frame (an unused `--workspace-p` property on the document element);
  style work per slide went from about 140 ms to 7-16 ms in a test run.
- Dragging a floating window moves its painted layer (`will-change`) instead
  of repainting it every frame: a Browser window went from 125 ms to 32-48 ms
  a frame in a test run.
- Browser: a hole that moves or grows over the page (a window, the chat
  panel) asks for no new picture while the one on hand is recent,
  and a lasting hole backs off like a still page; the picture is taken at half
  resolution (a quarter of the GPU read-back) except while the window is
  dragged; the cursor no longer stays a hand over the page after its window
  is dragged.
- Browser: a page playing a video no longer slows down the desktop over time.
  Where the app draws over a page (a menu, the resize grip, a bar's edge), the
  shell now copies the app's pixels for just that rect over the page, instead
  of rendering the whole page through a mask effect every frame. The grip made
  that happen to every page in the "Windows" layout, and the bars' edge strips
  to every fullscreen video. In a test with an animated page the page went from
  15-20 to 23-33 frames a second, with about a quarter less CPU for the shell.

### Changed

- The log line of a song render names the solver steps, the method and the
  length it was sent with, so a render can be checked against Settings → Music.

### Published plugins

- Browser 0.3.7: no more white under menus or around a window being moved or
  switched (with LiteAura 0.6.1), and the resize grip takes the press instead
  of the page's scrollbar. Works with older LiteAura too, without the picture.

## [0.6.0] - 2026-12-18

### Added

- Plugin builder: in a Rust chat, a plugin from the store opens with its
  sources, downloaded from the public repository at the commit its installed
  version was built from (only its folder and the repository crates it uses),
  so the assistant can change its engine too. Published plugins now carry that
  commit in `source.json`.
- A plugin changed with the assistant is no longer updated by the store on its
  own: the store offers its newer version as a separate action that asks first.

### Changed

- Plugin builder: a change to a Rust plugin's window or manifest only no
  longer needs a new build.

### Fixed

- Plugin builder: the checks no longer fail on the store's own plugins: an
  import named in a comment, plural forms (`.one`, `.few`…) and keys built in a
  template are understood, a badge or overlay may let clicks through, and the
  conflicts check no longer crashes on a "…" near a tool name.
- Browser: a page the assistant opens goes to a new tab, always, instead of replacing the tab you are on.

### Published plugins

- Browser 0.3.6: pages the assistant opens always go to a new tab.

## [0.5.9] - 2026-12-18

### Changed

- Songs: 16 solver steps by default instead of 32, about half the render
  time with little audible change (measured on a Radeon 5500M). Settings →
  Music now lets each user pick the steps (8 to 32) and the method
  (midpoint, or the faster Wasserstein solver), for every quality.

### Added

- Browser: each tab shows the site's icon (the one the page declares, from
  the shell's new `icon` view event, else its `/favicon.ico`). Incognito tabs
  stand out: a violet outline on the tab and a violet frame around the page,
  and they never load an icon.
- Settings: a trash button beside the model selectors in Music, Voice
  (Whisper and Qwen3-TTS) and Assistant (Ollama) deletes the chosen model to
  free disk space; it can be downloaded again later.

### Fixed

- From another device (Tailscale, the LAN), music, video and other media
  elements could not load: they cannot send the tab's token, so every
  stream answered 401 and Music said the track could not be played. A remote
  login now also sets a media-only cookie that counts just for audio, video
  and image loads.

### Published plugins

- Browser 0.3.5: site icons on tabs, a violet frame for incognito.

## [0.5.8] - 2026-12-18

### Changed

- Plugins: the server no longer installs the default plugins on its own. It
  only updates plugins already installed (and finishes a takeover by a
  plugin that replaces another). The live image ships the default apps, and
  the Debian package no longer carries `/usr/share/shiny/default-plugins`;
  everything else comes from the store when the user picks it.

- Local images and songs make room first: when the GPU or RAM is short, the
  server stops the local chat models it can start again (Strata, any setup
  with start and stop commands) and unloads Ollama's models; each comes back
  with its next request. A chat on a local model reads its conversation
  again after the render.

### Fixed

- Voice: when the chosen whisper model is missing but the small one is there,
  the page uses the small model instead of downloading tiny.

### Live image

- The ISO carries the faster-whisper tiny model (the app's default) instead
  of small: about 400 MB less, and dictation works offline with the 0.5.7
  package.
- More hardware works out of the box: printer drivers for older HP, Brother
  and Gutenprint-supported printers (and HP scanners), firmware updates
  (`fwupd`), 4G sticks and built-in modems, and Btrfs disks.
- Oorbit is no longer a default plugin: it is not in the image and a new
  account does not get it automatically; it stays in the store to be found.

## [0.5.7] - 2026-12-17

### Live image

- The ISO is built on a minimal Debian 13 (`mmdebstrap`) instead of the
  Debian XFCE live image: no XFCE, LibreOffice, Firefox or other leftovers
  (about 2 GB less). Files keep their owners and setuid bits (`sudo`,
  the D-Bus helper), which the old unpack-and-repack lost.
- The live boot menu passes `splash`, so the boot animation shows on the
  live USB too.
- Voice works in the live session without a network: the image carries
  faster-whisper with its small model (better than tiny outside English)
  and Supertonic 3, under `/opt/liteaura/voice`. The voice helpers use them when an account has no
  engines of its own; the installer removes them for "No slop" and "Text
  only".
- The default apps (Files, Word, Traveler, Browser, Mail and the others in
  the default list) are in the image, so the live session works without a
  network and an installed system has them from the first start. The store
  keeps updating them as before.

## [0.5.6] - 2026-12-17

The `v0.5.5` tag was never published; 0.5.6 is the release that carries
everything below.

### Repository address

The repository is now `askscience/liteaura`. Systems installed before the
rename read their updates from `askscience.github.io/shiny/apt/`, which GitHub
Pages does not redirect: every release now also publishes a copy there,
through the `askscience.github.io` user site, and this package moves the APT
source to `askscience.github.io/liteaura/apt/` when it is installed.

### Published plugins

Files 0.2.3 (a file dragged from Files is not uploaded again), Capture
0.2.6, Traveler 0.2.3 and Clock 0.1.6.

### Added

- The chat shows what the model is doing while it writes: the status line
  names the file and how much of it is written ("src/store.rs · 2.1k"), and
  says "Thinking…" between steps instead of the last step's "done" line. The
  builder's edit cards show the lines added and removed (+N −N), and the
  window check shows a phone and a desktop frame with a check or the number of
  problems.

- A local server that loads one model at a time can offer several: its
  start command names them (`{model:qwen4-q4,qwen4-q3,qwen4-q2}`), the
  chat's selector lists them, and picking another restarts the server with
  it on the same port once the answer in progress is done.

- A tool call that fails gets one line of correct use from the tool's own
  docs, each time; a made-up tool name gets the closest real names; a call
  that cannot be read gets the exact format and, when it shows which tool
  it meant, that tool's use, and is asked for again twice at most. It works
  for any plugin's tools, including ones added later.

- The plugin builder can look at the window it built: `plugin_dev_look`
  opens the installed window off screen at a phone's size and a desktop's
  size and lists what sticks out, what is too small to tap or cannot be
  reached, text cut off, unnamed icon buttons, errors and failed calls. The
  model fixes them and looks again.

### Fixed

- A DSML tool call whose `params` JSON carries code with raw newlines is
  mended and run; one that stays unreadable is asked for again instead of
  being run with no parameters (an empty `plugin_dev_patch`).
- The lock screen can no longer freeze for good: the kiosk shell checks every
  10 s that the app's page still answers and, after 60 s of silence, restarts
  its renderer so the app loads again, Touch Bar light included. Before, a
  page left half alive after an update staged behind the lock screen ignored
  keyboard and touchpad until the session was restarted.
- A Craft app whose AI-control download failed no longer re-installs itself
  and sends an update notification every 30 minutes: the failed release is
  remembered and only a new release, or turning AI control on again, tries
  again. The Linux package that carries the CLI may now be up to 768 MB
  (Vector Craft 0.26 is about 270 MB, over the old 256 MB limit).
- Release, catalogue and repository links point to `askscience/liteaura`,
  the repository's new name (GitHub keeps redirecting the old one).
- A plugin whose window fails to open no longer blocks the desktop: the window
  closes, a short message says so, and the builder sees the error.
- The plugin builder's checks now catch a window whose `mount()` expects a
  parameter, a class with `pointer-events: none` on elements that should get
  taps, boards and widths too wide for a phone, and a manifest written from
  memory (they hand back one to copy). A pack refused because the engine is
  not built names the tool to run. When the same call fails the same way
  again, the assistant is told to change approach, and after four times to
  stop and ask.
- A DeepSeek call written as `<invoke name="action">` with the tool name in
  a parameter is now read as that tool instead of failing.
- `tool_docs` and the one-line hints after a failed call now know the
  plugin builder's commands, quoting the builder's own docs.
- Asking for a plugin "in Rust" (or Python) no longer shows the language
  card when that language is ready: the user's own words choose it.
- The builder warns about square cells in a stretching grid with no width
  cap, which grow huge in a wide window.
- An approval or question card sent while the connection was down now shows
  up anyway: the page asks for the cards the turn is waiting on, so an install
  or a command no longer waits forever for an "Allow" nobody can see.
- The assistant no longer stops at "Now I'll write the engine…" without
  writing anything. A tool call holding code was dropped when the code had a
  brace inside a string or a Python escape like `\'`; such calls are now read,
  and a call that still cannot be read after a sentence is asked for again
  instead of ending the turn.
- A dropped connection no longer stops the assistant's work. Over a remote
  link the chat showed "network error" and the turn was cancelled; now the
  server finishes the turn, the chat keeps its working look, and it reloads
  with the full answer when the turn ends. Only Stop cancels a turn.
- The chat no longer fails with "onAsk is not defined" when the assistant
  asks a question with a card (the plugin builder's language, plan and
  choices): the streamed answer's reader now hands those cards on.

- A local server with several models starts the one the chat picked,
  not the profile's default first (a whole extra model load; the page's
  Ollama model, sent with every turn, made it start the list's first), and a
  streamed answer begins at once while the model loads, so a remote
  browser no longer gives up with "network error" during a long start.

### Changed

- Files 0.2.3: dropping a file dragged from a Files window no longer
  uploads a copy of it; only files from outside are uploaded.

- From a remote screen (Tailscale, the LAN, a public link), uploading or
  opening a file uses the browser's own picker, so files come from the
  device in hand; the machine's own session keeps the shell's picker.

- The assistant no longer greets the user or uses their name in every
  reply; the name is used only where one is needed.
- Plugins can be built from a remote connection (Tailscale, Iroh) when
  remote access to the Terminal is allowed, the same opt-in the shell
  already had.

- While the assistant works, the chat field shows no placeholder text
  (it said "Add something while it works…").

- Chat summaries are working notes under fixed headings: the goal, the
  user's open requests in their own words, rules, decisions, what is done,
  under way and blocked, the next moves, the files and the facts the work
  depends on. A new summary updates the previous one instead of adding
  notes after it, and the text is cut only as far as it must, so most
  chats are read in one go. The newest messages stay word for word by size
  (about 15,000 tokens) instead of a fixed six, and a chat with more than
  40 messages since its summary is summarized too, so nothing falls out of
  the history unsummarized. The summary also reads a short line for each tool call
  (the action and its parameters, never the output), so the paths and
  commands in it are the real ones instead of plausible guesses.

- In a long turn the older tool results are cut to their head and tail,
  five at a time, keeping the five newest whole.

### Fixed

- An idle stop no longer stops a local server that another setup's start
  command already replaced with its own model.

- The assistant no longer answers with a summary of the whole conversation
  (`<analysis>`/`<summary>` blocks) in the middle of a task: it is told to
  go on, and such replies already in a chat are no longer sent back to the
  model, which kept copying them.

- A typed answer still running behind a closed chat can be reopened with a
  tap on the voice bar: the tap was ignored until the answer ended.

- The assistant no longer ends a long piece of work with a bare "Done.".
  When it runs out of steps, repeats itself or writes a tool call that
  cannot be read, it is asked once more, tools off, to say what it did and
  what is left; an unreadable call first gets one retry.

- A local model server that is off and has no start command now says so in
  the chat (start it, or add its start and stop commands in Settings ›
  Assistant) instead of a bare "cannot reach the server". "Free the memory
  after" is also in the details of every local setup, not only in the card
  of the packaged model.

- Chat summaries written by a model that always reasons first (such as
  LFM2.5 on Ollama) no longer contain its reasoning: it is asked for
  separately, and any left in the answer is dropped.

### Changed

- With the split bar, the assistant's button is the first icon of the bottom
  dock instead of a wide pill beside it: icon-sized, with its own look,
  border and dots. It is a circle by default; Settings › Appearance ›
  "Assistant button roundness" sets its corners.

- The chat's model selector is a small line of text under the field that
  names the model in use, instead of a pill reading "Settings model".

- The local model learns which of its experts your chats use. Strata records
  the expert numbers it routes (never the text), and LiteAura turns them
  into the profile the next start fills the graphics card with, most used
  first, older use fading. On the Radeon 5500M the first answer after a start
  found 84.5% of its experts in VRAM instead of 76% and came about 5% faster.

- The local model (Qwen4 through Strata) reads 32K tokens instead of 16K:
  on the Radeon 5500M it reads prompts as fast and answers about 4% slower,
  and a chat goes twice as long before it is summarized. Installed models
  pick it up on their next start.

### Added

- Write to the assistant while it works: the chat field stays open during an
  answer, and what you type reaches the model before its next step, shown
  in the thread where you said it. A message that arrives too late is sent
  as the next question.

- The chat knows how much its model can read. The window comes from the
  server (Strata, vLLM, llama.cpp, LM Studio, Ollama), from a short table
  for APIs that do not say (DeepSeek V4: 1M tokens), or from Settings ›
  Assistant. Requests are kept inside it, and once a chat fills 60% of it
  (at most 256K tokens) its earlier part is folded into short notes, part by
  part and always in English, that the next turns start from. A small ring by the send
  button shows how full the chat is, orange once it is summarized and red
  near the end.
- A model selector at the top of the chat: every saved AI setup with the
  models its server offers, whichever one Settings has chosen. Each chat
  keeps its pick.
- Settings › Assistant: per saved setup, the context window by hand, and for
  a server on this computer the commands that start and stop it. A local
  server is started when a chat writes to it and stopped after "Free the
  memory after". "Model for summaries" picks any saved model (default: the
  chat's own); an Ollama summarizer runs on the CPU and is unloaded as soon
  as it answers.
- Settings › System › "Count this computer", off by default. When turned on,
  LiteAura tells liteaura.eu once a week that one more system is in use,
  with only the version, how long it has been installed (this week, up to a
  month, up to six months, longer) and whether it is the live ISO: no
  identifier, no cookie, nothing about the hardware. It is how the project
  can learn how many people use it, for those who agree.
- A LiteAura boot menu and boot splash. GRUB shows the brand on the left and
  the entries on the right, each with an icon: LiteAura first, then the
  other systems found on the EFI partitions (Windows, Ubuntu, Fedora and
  other distributions, started through their own loaders), an advanced
  submenu with every installed kernel, safe graphics and recovery, and the
  firmware settings when the firmware offers them. With no other system the
  menu stays hidden and Esc in the first second shows it. The live ISO's menu
  has the same look. The splash is black with a line running around the
  outline of the 9 in a short loop, never closing it, so it looks the same
  on a quick boot and a slow one; a disk password is asked on the same
  screen. Installed systems get both with this package update (one
  initramfs rebuild, once).
  `scripts/install-boot-theme.sh` puts the same look on a Debian system
  that boots with Debian's own GRUB.
- `scripts/install-t2-igd.sh` leaves amdgpu out of the initramfs: its probe
  (about 9 s on a MacBookPro16,1) held the root mount and the boot splash
  behind it. The panel runs on the iGPU, so amdgpu loads from the root
  filesystem while the system starts.

### Fixed

- The assistant's terminal commands crashed the server ("network error", then
  "reconnecting to the server"): the in-process Terminal plugin installed on
  this machine had been built a week before the server, and Rust gives no
  stable ABI across `dlopen`, so `terminal_exec` read the host's types with
  the old layout. The loader now compares an ABI fingerprint (SDK source,
  `Cargo.lock`, compiler, target) exported by every in-process plugin and
  refuses a mismatch with a clear error instead of loading it.

- A right-click on something in an app that opens its own menu (a clip in
  Capture's timeline) no longer opens the window menu on top of it.
- The assistant can draw in an open Craft app window again. Craft 0.25 apps
  (VectorCraft 0.25.3) want a control token before the live channel answers,
  and without it their tools never started, so the assistant had none while
  the window was open. Each app's port now has a random token, handed to the
  app's CLI and checked by the port, so no other local program can drive the
  window through it.
- Settings opens on Users when an administrator asks for it while the
  window is already open and the server has not yet said they are one; it
  went to Account and stayed there.
- The Parchment wallpaper says LITEAURA under the 9, where it still had the
  old name.
- The sign-in screen no longer throws "Cannot read properties of undefined"
  when the voice dots are drawn before their first step (a resize while
  asleep): an effect with no state yet draws dark.

### Published plugins

Clock 0.1.5: the alarm widget shows the whole time at 2x2, where a
12-hour time was cut to "07…"; AM and PM are set smaller after the digits.

Clock 0.1.6: the alarm widget's 12-hour time also fits on the phone and with
a wider theme font (Ink), where it was still cut to "07:0…".

Capture 0.2.6: the clip menu stays on screen. With no room under the
pointer it opens above it, clear of the dock, and scrolls when it fits
neither way; its last items (Speed, Delete) ran under the dock.

Traveler 0.2.3: on the phone the map credits and the zoom buttons move up
over the place card, where the credits' "i" hid under it.

## [0.5.4] - 2026-12-15

### Published plugins

Capture 0.2.5 (needs server 0.5.4) is a video editor: ripple, roll, slip
and slide edits, several video and audio tracks, transitions, effects
with keyframes, a Media panel and a preview rendered by the export
engine. Files 0.2.2 finds documents in a real home folder.

### Fixed

- The lock screen takes the password again after a lock over a Browser
  page: the kiosk gives the keyboard back to the app when it locks and
  when it hides a page that had the focus. The keys used to go nowhere,
  so only a restart got the desktop back.
- Files search finds documents in a real home: it walks breadth first
  and does not walk hidden folders or build output, where it used to
  spend its budget in `~/.cache` or a repo and miss
  `~/Documents/Scacchi: la partita infinita.odp`.
- Qwen4 on Strata calls tools again: its XML form
  `<function=file_search><parameter=query>…` runs as a tool call, where
  it used to show up in the chat as text and the turn ended.
- Chat titles are short and fast: two to four words in the message's
  language, asked without reasoning and capped at 16 tokens. A title
  took 10 to 25 s on a local model and sometimes answered the message
  instead ("mi chiamo claude").
- The assistant knows the time zone: the prompt names it next to the
  time, where a model used to guess it from the user's language and got
  the time in Tokyo wrong by six hours.
- The assistant keeps answering in the user's language after English
  search results or history: both prompts now close with the reply
  language by name, where a short message like "Assurdo" used to get an
  English answer.

### Added

- A local assistant model for the 16" MacBook Pro and other machines with
  an AMD RDNA1 Radeon (8 GB): Settings › Assistant › Local model installs
  the Strata engine package (`liteaura-strata-rdna1`, built for gfx1010
  against Debian's ROCm with the patches that make it fast there),
  downloads Qwen4-35B-A3B from Hugging Face (about 35 GB, checksummed,
  resumable; files already on disk are reused) and converts it. The engine
  starts when the assistant first needs it and frees RAM and VRAM after an
  idle time the user picks. The installer offers it on such machines.
- The Strata engine package is built by GitHub Actions on a release tag,
  next to the LiteAura one (Debian 13, its ROCm packages, cached on
  `packaging/strata` and the build script), and published in the same apt
  repository and on the GitHub Release.
- Capture's editor has a Media panel: imported files wait there with a
  thumbnail, length and use count, and drag onto any video or audio track
  (overwrite, Ctrl to insert) or below the last track for new ones. Files
  drag in from the Files window too. `,` and `.` insert or overwrite the
  selected item at the playhead on the targeted tracks; a video's separate
  sound sources take a track each, made when missing. The shared timeline
  takes drops from outside (`acceptDrop`, `onDrop`).
- Capture's editor gets the cutting tools of a video editor: razor
  across all tracks, ripple delete, ripple trim, roll, slip, slide,
  close gaps, lift and insert, duplicate, freeze frame and reverse. A
  video brings its sound as a linked audio clip that moves and cuts with
  it, and unlink separates the two. Tracks can be added, renamed, moved,
  locked, muted and soloed.
- Capture clips take effects with keyframes: position, scale, rotation
  and opacity, crop and flip, colour (brightness, contrast, saturation,
  gamma, temperature, `.cube` LUT), chroma key, blur, sharpen, vignette,
  volume curves and gain. Cuts take transitions (dissolve, dip to black
  or white, wipes, slides, zoom, circle) on picture and sound.
- Capture's preview is rendered by the server with the export's own
  graph: a paused or scrubbed playhead shows the exact frame, playback
  plays 2 s pieces of picture through Media Source Extensions and 10 s of
  sound in Web Audio. Pieces are named by the hash of what they show, so an
  edit re-renders only what it touched; proxies (960 px) make a piece take
  about 0.15 s. A bar under the ruler shows what is rendered. HTML
  graphics, stabilized and denoised copies are prepared once and shared
  with the export.
- Capture's timeline has the tools of a video editor: Selection, Razor,
  Ripple, Rolling, Slip and Slide (V C B N Y U), snapping, multi-select
  moves, J/K/L, In and Out points (the export renders only that range),
  Ctrl+K, Shift+Delete, copy and paste, Ctrl+D for a dissolve. Track heads
  mute, solo, hide, lock and rename; the clip inspector has Motion with
  keyframes, Colour, Effects, Audio and Transitions sections.
- Capture listens before it edits sound: `normalize` brings clips to
  -16 LUFS, `duck` lowers the music while the voice speaks, both stored as
  plain gain and volume keys.
- The shared timeline gains editing modes (razor, slip, slide), group
  moves, a render bar and a settable head width; `disclosure` is a new
  shared section that opens and closes. New icons: cursor, ripple, roll,
  slip, slide, unlink, diamond, magnet.
- Settings › Assistant › Thinking picks a level: off, low, medium or
  high. An OpenAI-compatible endpoint (Strata, DeepSeek, llama.cpp)
  gets it as `reasoning_effort`; Ollama takes on or off. The chat's
  brain button switches between off and the last level.
- Settings › Assistant keeps saved setups: the save icon stores the
  current provider, endpoint, API key and model under a name, the list
  switches back to any of them, the trash icon removes one. Typing a new
  endpoint no longer loses the old one. Keys stay on the server.

### Changed

- The assistant sends a chat as the conversation it is: earlier turns as
  user and assistant messages, then each tool call and its result
  appended to the same request. The last messages sent are kept per
  chat in the database (`agent_transcripts`, migration 017, deleted with
  the chat) and sent again word for word on the next turn, also after a
  restart, so a server with a prompt cache reads only the new message. With Strata on the Radeon
  5500M a step after a tool takes about 1 s to read instead of 15, and
  the seven-turn benchmark went from 359 s to 220 s; on DeepSeek most of
  each request is a cache hit.
- What changes each turn (the time, the desktop, the history) moves out
  of the assistant's system prompt and into the user's message, under
  "## Context". The system prompt stays the same from turn to turn, so a
  local server or a cloud API can keep it cached.
- The assistant's prompt carries the tool docs as an index: the rules
  whole, one line per tool with an example call, and for each plugin
  when to use it. The full docs arrive the first time a tool is used, or
  when the model asks for them with the new `tool_docs` action. The
  prompt shrinks from 17.6K to 7.1K characters with no plugin active and
  from 52.9K to 13.6K with five, so local models answer much sooner and
  cloud models cost less. Focused plugins keep their docs whole. The
  `ai.tool_docs` preference set to `full` brings back the whole docs.
- The core skill no longer repeats the long-form document rules, which
  the prompt already states once.

## [0.5.3] - 2026-12-10

### Published plugins

Word 0.2.0, Studio 0.2.0, Reader 0.1.4, Tasks 0.1.7, Music 0.1.9, Scan &
Print 0.2.1, Files 0.2.1 and Traveler 0.2.2 report what a child does for
the trophies. On a server without trophies they behave as before.

### Added

- Family, seventh part: trophies, only on a child's account (Settings ›
  Account › Trophies). 41 trophies in ten groups reward things done, never
  time on the computer: the age steps and birthdays, signing out before
  the time is up, stopping before bedtime, letting a blocked page be, free
  days and quiet weekends, rested eyes, printing a drawing, a strong
  password, saying thank you, seasons, and six hidden surprises. No
  streaks, no reminders to come back, no rankings. A night sky lights a
  star for each day stopped early. The parent gives trophies of their
  own from the Family pane (24 pictures, a name, a message, suggestions,
  Undo, give again with one tap) and sees the child's only if the child
  shares them. Every 20 minutes of use a notice suggests resting the eyes.
- Family, seventh part, plugins: Word, Studio, Reader, Tasks, Music, Scan &
  Print, Files and Traveler report what the child does for the trophies
  (a long story, a song, finished books, a whole list done, radios from
  five countries, a scan, a tidy-up, routes, places, continents, the whole
  Earth). The assistant marks a finished safe-online quiz and a plant or
  animal named from a photo (`family_milestone`, a child's account only).
- Family, seventh part, rewards: trophies unlock gradients in Appearance,
  a Night sky widget (a child's account only) lights a star for each day
  stopped early, seven stars joining into a constellation, and the login screen shows a parent's newest trophy with
  its message under the child's name for a week.

### Changed

- An update never reloads the interface while it is in use. A new version
  of the interface (a package upgrade) or of an open plugin waits, without
  a notice, until the screen is locked or the page is out of sight and
  nothing is playing. On the computer the shell prepares the new version
  in a second view behind the lock screen and swaps it in: the lock screen
  stays on the whole time, no start-up logo, no flash.

### Fixed

- The lock screen still opens with the password while the server is older
  than the interface (an update in flight).
- A bar that steps away under windows (intellihide) no longer stays up over
  a window that has just opened: the check ran while the window was still
  animating in. Over a Browser page a bar left up took every click meant
  for the page.
- A bar brought up from the edge over a Browser page steps away again when
  the pointer goes back to the page. The shell now tells the app where the
  pointer is over a page, which sends the app no pointer events of its own.
- With the bar split in two, the voice bar in the bottom dock shows over a
  Browser page like the icons next to it, instead of staying under the page.

### Security

- Opening LiteAura from another device (Tailscale, Iroh, the LAN) always
  asks for the password. A remote sign-in now gets its own short-lived
  session, kept only for that browser tab and closed after 8 hours idle;
  the machine's own long-lived sign-in and its cookie are never accepted
  from another device. Browsers already signed in remotely sign in once
  more.
- The screen lock is held by the server. Reloading the page, or the app
  reloading itself, no longer opens a locked screen: until the password
  is given, every call but the lock's own is refused (`423 locked`). The
  computer and each remote device lock on their own.

## [0.5.2] - 2026-12-10

### Published plugins

Videos 0.1.4, Feeds 0.1.4 and Music 0.1.8 (explicit content hidden on a
child's account) install on earlier servers too; they learn that the
account is a child's only from this release's server.

### Added

- Family, sixth part: the social media laws were rechecked against the
  official texts. In force: Australia (16), Brazil (16, the account linked
  to a parent), Malaysia (16), Turkey (15) and Greece (15, from 1 January
  2027). The United Kingdom moves to planned (its regulations still need
  Parliament's approval) and Portugal to proposed; Italy and Austria are
  listed as proposals. A guide for parents, children and plugin authors is
  in `docs/core/family.md`.
- Family, fifth part: the interface. Settings › Users › Add offers three
  types, Standard, Administrator and Child; a child is created from the
  month and year of birth and the country. Each child has a Family pane:
  age and band, apps with their age ratings, kinds of websites, always
  blocked and always allowed sites, family DNS, daily time and bedtime,
  the assistant, the country's social media law with its source, parental
  consent where the law allows it, and the last 7 days. Exceptions (more
  time, a site, an app, social media, no bedtime) are given there for an
  hour, for today or always; the child's screen has no button to ask. On
  the child's side Settings shows only personal sections, a toast warns
  five minutes before the end and a full screen without buttons says the
  time is up or it is bedtime.
- Family, fourth part: every plugin declares an OARS age rating
  (`[content_rating]` in `plugin.toml`); copies installed before that use
  the server's built-in table. Process plugins learn at the handshake that
  the account is a child's: Videos and Feeds hide podcasts marked explicit
  and Videos offers no YouTube, Music hides radio stations tagged adult. The
  social media age laws ride in the signed plugin catalogue and the weekly
  refresh keeps the newest checked copy, so a law change needs no release.
  Published: Videos 0.1.4, Feeds 0.1.4, Music 0.1.8.
- Family, third part: a child's web filter in the LiteAura shell. Sites in
  the blocked categories (open lists from UT1 and the Block List Project,
  refreshed weekly by `liteaura-family-lists.timer`), the parent's blocked
  sites and, below the country's age, social networks open a "Blocked by
  the family settings" page; proxies and VPNs are always blocked. Google,
  Bing and DuckDuckGo searches are made strict, YouTube runs in Restricted
  Mode and names resolve through a family DNS over HTTPS. Adults are not
  affected.
- Family, second part: the server applies a child's rules. Apps without an
  age rating, unsuitable for the child's age or hidden by the parent are
  gone (with their assistant tools and files); social apps follow the
  social media age law of the child's country (`packaging/family-rules.json`,
  shipped in the package: the countries whose law is in force
  from its date, others listed as planned or proposed), unless the
  parent consents where the law allows it. System changes (network,
  Bluetooth, display, remote access, plugin installs, model downloads)
  are refused. The assistant gets fixed instructions for the child's age,
  no shell or system tools and strict safe search, or is off if the parent
  says so. New routes for parents (`/api/users/:name/family…`) and for the
  child's screen time (`/api/family/me`, `/api/family/tick`).
- Family, first part: child accounts in `shiny-users-helper`. An
  administrator creates an account of kind child with month and year of
  birth and country; it never gets administrator rights, printer
  administration or network changes, and starts with rules for its age
  band (apps, web categories, daily time, bedtime). Rules and screen time
  live in root-owned files the child cannot change. New ops to read and
  change the rules, give exceptions for an hour, today or always, count
  screen time and show the last 7 days. The login screen refuses a child
  at bedtime or with no time left, in the 26 languages.
- Settings › Users, shown only to administrators: the list of people's
  accounts with Administrator and You badges; add an account (name,
  suggested user name, password, administrator), change a password, rename,
  grant or remove administrator rights and remove an account, keeping or
  deleting its home folder. A padlock unlocks the page with the
  administrator's password for 5 minutes (`POST /api/users/unlock`); a
  wrong password shows inline and never signs out. Settings › Account gains
  Change password for everyone. On phones the actions wrap under each name.
  The `liteaura` package ships the account helper and the units;
  `liteaura-seat enable`, the installer and an upgrade of a system with
  the login screen on enable `shiny-users.socket`.
  New shared `formDialog` in `web/ui` for dialogs with several fields and
  inline errors. Translated into the 26 languages.
- Account management, first part: `shiny-users-helper`, a small root
  helper for the coming Settings › Users page. It creates people's
  accounts (with the printing, scanning, sound and LiteAura groups),
  changes passwords, names and administrator rights, and removes accounts
  with or without their home folder. Only administrators (the `sudo` group)
  change accounts and each change needs their password; it never removes
  the last administrator or the caller's own account.
  `scripts/install-linux-auth.sh` installs it; `scripts/test-users-helper.sh`
  tries the real commands in a throwaway Debian.
- Server routes for it under `/api/users` (`docs/api/users.md`): who may
  manage accounts, the list, and create, password, administrator, name and
  remove. A wrong password answers 403, so it never signs you out; the web
  client's `ApiError` now carries the server's `code`.

## [0.5.1] - 2026-12-10

### Published plugins

Scan & Print 0.2.0, Browser 0.3.4 and PDF 0.3.9 need LiteAura 0.5.1
(`min_host`): printing, the shared print dialog and the print notifications
come from this release's server.

Traveler 0.2.1 (the steady position and the gliding arrow) installs on
LiteAura 0.5.0; the server's filter (`POST /api/gps/smooth`) comes with
this release (0.5.1); on 0.5.0 the window draws the GPS reports as before.

### Added

- Printing and scanning on the system, for the coming Scan & Print plugin:
  the live image installs CUPS (driverless printers), ipp-usb, avahi and
  SANE with sane-airscan, the `liteaura` package recommends them, and the
  live account, the installed account and `install-linux-session.sh`'s user
  join the `lpadmin` and `scanner` groups, as does any account made later
  with `adduser` on the live image and installed systems.
- Printing from LiteAura: a print service in the server (CUPS over IPP,
  new `crates/shiny-print`, routes under `/api/print`) and one shared print
  dialog with a page preview, printer state (out of paper, offline, ink
  low), copies, pages, colour, paper and two-sided printing. The Browser's
  Print now opens it (Save as PDF keeps the old copy in Downloads) and PDF
  has a Print button. See `docs/api/print.md`.
- Scan & Print, a new plugin (`plugins/scanprint`): finds driverless
  printers on the network and USB, adds them with one click (admins),
  makes one the default, pauses, renames, removes and prints a test page;
  the Queue holds, releases, cancels and prints jobs again. Printing now
  notifies when a job is printed, fails, or waits on a paper jam, no
  paper, an open door, no ink or an offline printer, and the notification
  opens that job. The live image and the `liteaura` package add
  `libnss-mdns` so printers named `name.local` can be added.
- Scan & Print scans: pick a scanner (network ones through sane-airscan,
  cameras never), the glass or the feeder, colour, grey or black and white
  and a resolution; preview the glass and drag a frame around the part to
  scan; scan several pages, reorder or delete them, and save them into
  Documents/Scans as one PDF or as JPEG or PNG images. A scan runs in the
  background and can be cancelled; unsaved pages wait until you come
  back. Devices lists the scanners too.
- Scan & Print 0.2.0 adds a Printer widget (status, ink, active jobs and a
  Scan button) and assistant tools: list printers and jobs, explain why a
  print did not come out, print a file after you confirm on screen, and
  scan a document into Documents/Scans. Store page with screenshots.

### Changed

- The phone's home screen shows only your widgets: the fixed recent-files
  list under them is gone (Files' Recent widget does the same, if you want
  it). With no widget yet the page offers Add widgets, which opens the list.
- Traveler's position no longer trembles or jumps: the server steadies every
  GPS report (a Kalman filter weighted by each report's error, bad reports
  and impossible jumps dropped, the position and heading held while
  standing still), during navigation the arrow stays on the road until a
  real detour, and it glides between positions. New `POST /api/gps/smooth`.

### Fixed

- Zooming with two fingers on a touch screen (Traveler's map, games,
  photos) no longer opens the right-click menu: menus come only from one
  finger held still, never during a pinch or just after it.
- A button or segment label no longer wraps onto two lines in any language
  ("A piedi" made Traveler's travel modes taller): labels stay on one line,
  rows of controls wrap whole controls, and a label with really no room
  ends in an ellipsis. One rule in the shared UI library for every window.
- On a phone the list of widgets to add scrolls under a finger again (the
  rows blocked touch scrolling, which only dragging on a desktop needs).

## [0.5.0] - 2026-12-10

### Published plugins

Traveler 0.2.0, Music 0.1.7, Videos 0.1.3 and Mail 0.2.1 need LiteAura
0.5.0 (`min_host`): the map window's server routes (directions, vector maps,
guidance, GPS), the folder picker, playing on after the window closes, the
widget playing without the window and the resizable columns come with this
release. Calendar 0.2.0, Contacts 0.1.5, Tasks 0.1.6, Files 0.2.0 and Capture
0.2.4 were published before it and work with 0.4.9 too.

### Added

- Traveler is now a full map window, laid out like the other apps: Explore,
  Directions, Trips and Saved in the bar, a search with suggestions, a side
  panel beside the map (a pane over the map on a phone).
  - The map has a Light, a Dark and a Colour style (OpenFreeMap vector maps,
    served through the server and cached); Automatic follows the theme.
  - Directions by car, bike or on foot, up to three routes fastest first,
    roads to avoid, and every step written in the interface language
    (Valhalla).
  - Turn-by-turn navigation: the next turn and its distance in a banner,
    time and distance left with the arrival time, a camera that follows and
    turns with you, spoken directions, and a new route by itself when you
    leave the planned one. The guidance runs on the server.
  - Nearby places by category, saved places, trips with their recorded
    route, and the assistant's plans and guides.
  - The position comes from the phone's own GPS on a phone and from the
    computer's GPS (gpsd) on a computer, or from a place set by hand.
- `GET /api/gps` gives the computer's GPS fix; `/api/map/directions`,
  `/api/map/vector/*` and `/api/navigate/guide`, `/progress` and `/stop`
  are new server routes.
- New icons in the shared catalogue for turns, roundabouts, ramps, arrival,
  position and routes.
- The Music widget plays without the Music window: play, pause, previous and
  next drive Music's own player, picking up the last queue or station.
  Opening Music then finds the same song playing.
- Closing the Music window while a song plays no longer stops it: it keeps
  playing under the widget.
- Mail's folder rail and message list can be dragged wider or narrower; the
  widths are remembered. Any window can do the same with the new
  `resizeHandle` from the shared UI library.
- The + for music and video folders, with the field empty, opens the small
  Files window to choose a folder (a folder mode of the shell's file picker).

### Changed

- Without gpsd the server no longer invents a position (the walk round
  Paris is gone): the window says that no GPS is available.
- Nearby places only ask Overpass for an allowed place kind, nearest first.
- The old core map, its navigator overlay and the saved-places menu in the
  top bar are gone; everything lives in the Traveler window.
- A window with panes no longer slides its closed panes out when it first
  opens in a narrow size.
- The Plugins window has its own icon (four tiles with a plus) instead of the
  puzzle piece, and the Installer has one too (a drive with a down arrow), in
  the plain and the Infinity icon sets.

### Fixed

- A notification about one thing opens that thing: new mail opens the
  message (several open the inbox), a calendar reminder the event, a task
  reminder the task, a birthday the contact, Capture's "Video exported" the
  file in Files. Files can now be asked to show a file selected in its folder.
- Tooltips follow the theme instead of Qt's yellow box: the theme's
  colours, rounded corners and a hairline border, with a short fade.
- Choosing from a drop-down list on a web page in the Browser (a sign-up
  form's country) restarted the whole of LiteAura: the native list crashed
  the shell (a Qt 6.8 bug). Every page's lists now open inside the page.
- A card saved by the assistant (a trip from Traveler) no longer shows as a
  button above the dock during other tasks: saved cards live only in the
  Traveler window.

## [0.4.9] - 2026-12-09

### Published plugins

Keyboard 0.1.4 needs LiteAura 0.4.9 (`min_host`), whose shell draws the word
suggestions over the keys and has Settings → Keyboard. Capture 0.2.3 and
Oorbit 0.8.1 were published before this release and work with 0.4.8 too.

### Added

- A new Plugins window, a software centre: Explore, Installed and Updates as
  tabs in the window bar (with the number of updates), search and a menu.
  Explore opens on featured apps over their screenshots, the categories as
  tiles, cards picked from the catalogue and the Craft apps. Installed shows
  the count, what is on and the space used, the updates waiting and every
  app in a list with its switch and menu. An app's page has its screenshots,
  a row of facts (signed, size, version, category, status), the description
  and what is new in that version.
- Every catalogue plugin has a store page: two or three real screenshots
  and a short list of what changed in its version, in all 26 languages,
  next to its localized description. Store pages are published on their own,
  without a new plugin version, and the server checks each against the signed
  catalogue before showing it.

- Keyboard: word suggestions over the keys, in all 26 languages of the
  interface. Three words, the likeliest in the middle: tap one to put it in.
  It completes the word you are typing, fixes slips (grazei → grazie,
  prechè → perché, tambien → también, zolw → żółw, спосибо → спасибо) and
  learns the words you use, names included. When the word typed is clearly
  a slip, space corrects it; Backspace right after puts back what you typed,
  and the keyboard leaves that word alone from then on. Nothing you type
  leaves the computer, and password fields get no suggestions.
- Keyboard dictionaries are downloads: only the one for the interface
  language comes on its own (once, so one you delete stays deleted); the
  others you download or delete in Settings → Keyboard. Each is a few
  hundred KB.
- Keyboard: a layout for every interface language (Czech, Polish, Danish,
  Swedish, Finnish, Estonian, Dutch, Portuguese, Hungarian, Croatian,
  Slovenian, Romanian, Lithuanian, Latvian, Irish, Maltese, Ukrainian,
  Bulgarian and the rest), and a long press on a letter offers its accents
  (e → è é, z → ż ź, s → ș). The language key goes through the layouts you
  chose only.
- Settings → Keyboard: the on-screen keyboard (on or off, layouts,
  suggestions, correct with space, dictionaries) and the physical keyboard
  of the computer (layout, repeat delay and rate, kept when a keyboard is
  plugged in).

### Fixed

- With the bar split in two, the window menu at the top follows the window
  you click, also beside another tiled window and inside a web page or game;
  before, it stayed on the window opened last or disappeared. The windows
  keep their places.
- Oorbit from the plugin catalogue came without its game, so its window
  stayed empty: the publish workflow now exports the Godot project
  (Godot 4.7.2 and its web templates) before packing it.
- Capture's timeline thumbnails failed on ordinary recordings (limited-range
  video, or a short clip with a single keyframe): they now come out of both.
- Keyboard suggestions: while the letters typed still start real words, they
  are completed before they are corrected ("fre" gives free and fresh, not
  "are"; "bre" gives break and bread).
- Desktop widgets reload when the shell comes back to the front, so a note
  or an alarm renamed elsewhere shows its new name at once instead of after
  the next periodic reload.
- Oorbit: a city's name hides near the edge of the planet instead of
  showing only its last letters, and the planet's dark rim follows the very
  ground it outlines (it was a coarser copy, which the bumps of the mountains
  could cross).
- The notification counter next to the bell was cut off by the round
  button, so its number could not be read; it now shows whole. On a phone,
  where the bell is a tile of the control centre, it sits inside the tile's
  corner.
- Browser opened from another device (over Tailscale or any ordinary web
  browser): pages did nothing, because only the LiteAura session can draw
  them. They now open in a new tab of that browser; if it blocks the popup,
  a link to the page appears instead.
- Keyboard: Shift typed lower-case letters on the Latin layouts; it types
  the capital now. On a touch screen, typing into an empty editor (Notes,
  Mail) works from the first letter.
- Videos and Music home: in a large window the thumbnails no longer vanish
  and the page stays usable. The labels on shelf cards each blurred what was
  behind them, which made hundreds of compositor layers and ran the page out
  of tile memory; they are now a plain dark pill.
- A hidden bar or dock (autohide, intellihide) comes back only when the
  pointer rests on the very edge of the screen (4 px, was 28): it no longer
  slides over the buttons at the top of a window while you reach for them.
- Settings: the voice bar's animated preview stops while it is out of view.
  It ran sixty times a second for as long as Settings stayed open, on any
  page.
- Capture: the screen preview and the level meters pause while the window
  is not shown (another workspace, minimised). They kept grabbing the screen
  twice a second and reading the audio levels eight times a second.
- Plugins window: the app's 3D icon moves once when it appears and then
  rests. Its endless idle animation kept the CPU warm for as long as the
  window was open.

## [0.4.8] - 2026-12-08

### Published plugins

These need LiteAura 0.4.8 (`min_host`), whose notifications open what they
are about and land in the notification center: Calendar 0.1.9, Capture
0.2.2, Clock 0.1.4, Feeds 0.1.3, Files 0.1.9, Screenshot 0.1.3, Tasks 0.1.5
and Updates 0.1.4.

### Added

- Notification center: a bell in the top bar keeps your notifications,
  with a count of the unread ones. Its list groups them into Today and
  Earlier; tap one to open what it is about, remove one with its x or clear
  them all. On a phone the bell is in the control centre and the control
  button shows a dot when something is new.
- Notifications open what they talk about: a reminder opens Tasks, a feed
  item opens the article, a recording opens it in Capture, a finished upload
  opens its folder, an update notice opens Updates.
- Do not disturb, in the notification center: banners stop popping up but
  keep landing in the list. Alarms still ring.

### Changed

- The phone's window switcher is a 3D carousel: swipe sideways through your
  windows, tap one to open it. Swipe a card up to close it, down to put it
  in focus for the assistant. While you drag, the edge you are heading for
  tells you what will happen: red with an x at the top, the focus colours
  with the eye at the bottom.
- The phone's home screen has two pages side by side under a search that
  stays on top: Home, with your widgets and recent files, and Apps, with
  every app; swipe between them, the dots show where you are. Typing shows
  the matching apps and the results at once.
- Search results are cards, on the desktop too: photos, videos and
  documents show a preview, every card says where it comes from and when
  it changed, with the passage that matched. Apps are found by their name
  in your language.
- Swiping to the next workspace from the last one makes a new workspace,
  but only one and only when the one you leave has windows: from an empty
  workspace the swipe goes back to the first, so you never pile up empty
  workspaces. A swipe that springs back creates nothing.
- The workspace bar shows three numbers at a time, with arrows to scroll
  through the others instead of the + and − buttons; choose how many in
  Settings → Desktop. New and Remove workspace stay in the desktop's right
  click menu and on Alt+N / Alt+Shift+N.

### Fixed

- Touchpad gestures work again after closing and reopening the lid: the
  shell looks for the touchpad again when it goes away on suspend or comes
  back as a new device.

## [0.4.7] - 2026-12-08

### Published plugins

These need LiteAura 0.4.7 (`min_host`), which carries the shared widget
pieces: Browser 0.3.3, Calc 0.1.8, Calculator 0.1.6, Calendar 0.1.8, Capture
0.2.1, Clock 0.1.3, Contacts 0.1.4, Editor 0.1.1, Feeds 0.1.2, Files 0.1.8,
Happy Walk 0.1.1, Hello 0.1.2, Impress 0.1.9, Mail 0.2.0, Monitor 0.1.3,
Music 0.1.6, Notes 0.1.3, Oorbit 0.8.0, PDF 0.3.8, Photos 0.2.2, Reader
0.1.3, Recorder 0.1.3, Screenshot 0.1.2, Studio 0.1.9, Tasks 0.1.4, Terminal
0.1.1, Traveler 0.1.4, Updates 0.1.3, Videos 0.1.2, Word 0.1.9.

### Added

- Widgets for 25 more plugins, in every language: Mail (unread and the latest
  messages, a new message), Contacts (favourites as round tiles), Feeds
  (headlines), Browser (bookmarks and a web search), Notes (one note written
  and ticked right on the desktop, or the latest notes), Files (recent files
  and the free space), Reader (the book you are reading), Photos (a photo
  frame: all photos, an album or this day in past years), Word, Impress,
  Calc, Editor and PDF (recent documents with a preview of the latest),
  Recorder (a big record button and the last memo), Screenshot (screen,
  region or window), Capture (start, stop and watch a screen recording),
  Terminal (favourite commands and their output), Clock (the next alarm,
  timers you can pause), Updates (waiting updates and the install button),
  Calculator (a working calculator), Happy Walk and Oorbit (your game and
  one tap back into it), Studio (latest projects and the last render),
  Traveler (where you are and how far you went today) and Hello, the
  example widget for plugin authors.
- Shared widget pieces in the UI library: a big number, round tiles, a big
  round action, fitting rows to the card, loading a widget's stylesheet and
  the whole recent documents widget. A widget hears about its own settings
  changes (`config(next)`).
- Files answers `GET /api/files/space` (free and total space of the home's
  disk) and Photos filters `/api/photos/items?day=MM-DD` (taken on this day
  in any year), for their widgets.

## [0.4.6] - 2026-12-08

### Published plugins

These need LiteAura 0.4.6 (`min_host`), which lists plugin widgets:
Music 0.1.5, Videos 0.1.1, Calendar 0.1.7, Tasks 0.1.3 and Monitor 0.1.2,
each with its desktop widget.

### Added

- Desktop widgets: live cards on the desktop, under the windows, and on the
  phone's home screen above the apps. Right-click the desktop (press and
  hold on a phone) and choose Edit widgets: drag widgets in from the widget
  panel, move them, resize them within the sizes each one allows, remove
  them. The layout can be the same on every workspace or different on each,
  saved by workspace number. First widgets: clock and weather, Music (what
  is playing, with its controls), Videos (continue watching), Calendar
  (today), Tasks (open tasks) and Monitor (CPU and memory). Plugins offer
  widgets with `web/widgets.json` and `web/widget.js`
  (docs/core/widgets.md).

### Fixed

- The window menu bar no longer throws when the window is resized while its row is being rebuilt.

## [0.4.5] - 2026-12-08

### Published plugins

These need LiteAura 0.4.5 (`min_host`): Music 0.1.4, and the new Videos
0.1.0, which takes over from YouTube (new accounts get Videos instead).

### Added

- A Videos plugin: one player for the
  videos in your Videos folder and for free, legal streaming from the
  Internet Archive (public-domain films, cartoons, documentaries, classic
  TV), PeerTube, Wikimedia Commons and NASA. It groups episodes into shows
  with the next one to watch, resumes where you stopped, keeps Watch later
  and your own lists, shows subtitles (files beside the video, tracks inside
  it, a source's captions), goes fullscreen, and makes a playable copy with
  ffmpeg of files the desktop cannot play as they are (MKV, AVI, HEVC). The
  assistant can play, control and find videos. Video files opened in Files
  play in it.
- Videos also finds TED talks, video podcasts
  (search, a shelf of active shows, any feed you paste, subscriptions) and
  YouTube: search, a personal home with your topics and "up next", learnt
  from what you watch and search and kept across restarts. Your history
  from the YouTube app comes along once. YouTube videos play in YouTube's
  own player; it replaces the YouTube app, which is removed once Videos is
  installed. The window opens on a home: chips, a hero banner of picks and
  shelves from every source.
- Music opens on a home too: a hero banner of trending tracks, then shelves
  of recently played and newly added albums, stations and trending music.
  The player is now a floating bar over the content, hidden while nothing
  plays; on a phone it is one compact row (cover, title, play, next) that
  opens the full controls with a tap.
- The shared window library (`web/ui`) has `heroBanner`, `shelf` and
  `shelfCard` for media homes.

## [0.4.4] - 2026-12-08

### Published plugins

These need LiteAura 0.4.4 (`min_host`): Browser 0.3.2.

### Added

- With the dock split in two, Settings > Appearance has a Window menu
  setting: off, one item with the window's name (as before), or a menu
  bar as on a Mac, with the window's name, its sections and each of its
  actions in a row; an action with a menu of its own opens it under the
  row.

### Fixed

- A split dock's two halves come back on their own: the pointer at the
  bottom edge brings back only the bottom dock, at the top edge only the
  top one.
- The server no longer fails to start when two plugins serve the same
  route, as when the old Image plugin is still installed beside Photos,
  which replaced it: the plugin loaded later keeps the route and the
  other is logged and skipped.
- A browser video in fullscreen: the player's controls and its exit button
  work again (the strip kept open at the screen edge no longer blocks
  clicks on the whole page), Escape leaves fullscreen, no white line shows
  at the edges, and a split bar's bottom dock no longer slides up over the
  video.

## [0.4.3] - 2026-12-07

### Published plugins

These need LiteAura 0.4.3 (`min_host`): Browser 0.3.1, Calculator 0.1.5,
Calendar 0.1.6, Capture 0.2.0, Contacts 0.1.3, Files 0.1.7, Impress 0.1.8,
Mail 0.1.9, Monitor 0.1.1, Music 0.1.3, PDF 0.3.7, Studio 0.1.8, Word 0.1.8,
YouTube 0.1.4.

### Added

- Browser: Netflix, Disney+, Prime Video and other protected streaming
  work. LiteAura downloads Google's Widevine module by itself as soon as
  there is a connection (it cannot be shipped in the system), checks it
  and keeps it up to date; it works from the next start of the shell. A
  Protected content (DRM) switch in the browser menu turns it off.
- Music: in Discover the artist of a track opens their tracks. The name in
  a row is a link, and the track menu and About page have Go to artist.
  Audius and Jamendo show the artist's picture and tracks, most played
  first; for the Internet Archive the name is searched.

### Changed

- Every plugin window follows the same layout as Music, Clock and Reader:
  sections in the window bar as a switch with icons, then the search, then
  icon actions with at most one labelled button, and no page titles or
  counts in the body. Calendar, Calculator, Capture, Impress, Word, PDF,
  YouTube, Monitor, Browser, Mail, Contacts, Files and Studio were brought
  in line; the docs say the interface is shared and name the references.

## [0.4.2] - 2026-12-07

### Added

- The launcher's search finds more than plugins: the files and folders of
  your home, and your notes, as you type, grouped by where they come from.
  Picking a result opens it where it belongs: a file in its app, a folder in
  Files, a note in Notes on that note.
- A new Settings > Search section decides what the search may look
  in: the whole search on or off, files (off, names, or names and contents),
  hidden files, folders to leave out, and each plugin (off, titles, or titles
  and contents). By default only names and titles are kept, never contents.
  What you turn off leaves the index at once, and the index stays on this
  computer.
- Plugins can offer their items to the search (`search` in `plugin.toml`,
  `RegistryBuilder::search` and `shiny_plugin_sdk::search` in the SDK). Notes
  is the first.
- More plugins join the search, each opening on the item you pick: contacts,
  calendar events, tasks, Word documents, spreadsheets, presentations, PDFs,
  books with their highlights, voice memos with their transcripts, photo
  albums and places, playlists and saved radio stations, Studio projects,
  trips and diary entries, and browser bookmarks (never the history or
  passwords). Mail takes part too but starts off: you turn it on in Settings.
  A trip picked in the search shows its route on the map.

### Fixed

- Letters typed while the launcher is still opening are no longer lost: they
  go into its search field.
- Plugin names read the same everywhere: the search results and settings and
  the notifications no longer translate some of them (Calendario, Contatti)
  while the dock shows the others as they are; PDF is spelled PDF.
- In the launcher's results, an item whose title already shows the typed words
  keeps its subtitle (an event's date, a file's folder) instead of a passage,
  and subtitles carry dates, numbers and signs rather than English words. On
  phones the search field no longer slides out of view when results arrive.

### Published plugins

These need LiteAura 0.4.2 (`min_host`): Browser 0.3.0, Calc 0.1.7,
Calendar 0.1.5, Contacts 0.1.2, Files 0.1.6, Impress 0.1.7, Mail 0.1.8,
Music 0.1.2, Notes 0.1.2, PDF 0.3.6, Photos 0.2.1, Reader 0.1.2, Recorder
0.1.2, Studio 0.1.7, Tasks 0.1.2, Traveler 0.1.3, Word 0.1.7.

## [0.4.1] - 2026-12-07

### Added

- **Window menu in the split top bar.** With the top bar split (status on
  top, apps in the bottom dock), the free left side of the top bar shows the
  focused window's icon and name. A click opens a menu with that window's
  sections, its search, every action of its window bar (also the ones a
  narrow window folded into "More"), then Full screen and Close. It is read
  from the window itself, so every plugin has it without changes.
- **The plugin bar works like a dock.** It no longer lists every installed
  plugin: it shows the ones you keep there, and a plugin with an open window
  joins it after a separator and leaves when the window closes. "Keep in the
  bar" is in the right-click menu of the launcher and of the bar's icons, and
  in each plugin's page in the Plugins window ("In the bar"). Until you
  change it, the bar keeps Browser, Files, Terminal, Mail, Calendar, Music,
  Notes and Word (the installed ones).

### Changed

- Photos and Image are one plugin. Photos 0.2.0 includes the photo editor
  that was Image: "Edit" in the viewer opens the picture in the editor, over
  the Photos window, and Back returns to the viewer. Pictures opened from
  Files and images made by the AI open in the Photos editor, without being
  added to the library. The editor's tools and routes keep their names
  (`image_*`, `/api/images`), and documents made in Image are still there.
  Image is retired on its own: Photos replaces it on the next update.

### Fixed

- **Menu headings are no longer cut in half.** In a menu taller than the
  space it is allowed (right-click menus on a plugin, document menus, Calc's
  popups, the top-bar menus), the browser squeezed the small-capitals
  headings to a sliver and showed only the top of the letters. Menu rows now
  keep their height and the menu scrolls instead.

## [0.4.0] - 2026-12-06

### Changed

- **Plugin windows share one layout**, the one Music already had: the
  window bar holds the sections, then the search, then the actions, and the
  body starts with the content. Clock, Feeds, Notes, Reader, Recorder,
  Screenshot, Tasks, Photos, Contacts and Mail lose their big page titles
  and count labels; their searches and view switches move into the window
  bar. In a narrow window the bar's search shrinks before any action folds.
  The rule is written in docs/core/ui-components.md (Window layout), and the
  responsive test flags a page title in a window body. Every window bar has
  the same inset, and its sections stay on one line. Published plugins:
  Calendar 0.1.4, Clock 0.1.2, Contacts 0.1.1, Feeds 0.1.1, Mail 0.1.7,
  Notes 0.1.1, Photos 0.1.1, Reader 0.1.1, Recorder 0.1.1, Screenshot
  0.1.1, Tasks 0.1.1.

## [0.3.9] - 2026-12-06

### Added

- **Local models and plugins pick the Radeon on their own**: with the panel
  on the Intel GPU, Vulkan and OpenGL programs got the Intel GPU first. The
  server now exports the discrete GPU once at start (`DRI_PRIME`,
  `MESA_VK_DEVICE_SELECT`), so every plugin, local model and script it
  starts uses the Radeon when it needs a GPU, with no per-plugin setting.

## [0.3.8] - 2026-12-06

### Added

- **16-inch MacBook Pros run cool at rest**: on MacBookPro16,1 and 16,4 the
  installer moves the internal panel to the Intel iGPU, so the Radeon drops
  from about 14 W to 4 W at idle and the CPU idles near 50 °C instead of
  70 °C. The Radeon is still there for games and local models. The panel
  comes back on its own after the lid is opened. Existing installs: run
  `sudo scripts/install-t2-igd.sh` from the repository and reboot.

### Fixed

- **Idle desktop no longer heats the machine**: the assistant's dot grid
  (voice bar and Touch Bar) used to run a faint wave forever, repainting the
  desktop page a dozen times a second and keeping the shell grabbing the
  Touch Bar page fifteen times a second. At rest the grid now holds a still
  frame and its loop sleeps until the voice, a tool step or a settings
  change wakes it.
- **The Touch Bar is only told about real changes**: the desktop sent it a
  fresh snapshot on every mutation of the dock's DOM, even when the bar's
  content was identical, and each one made the bar repaint and the shell grab
  it at frame rate for most of a second. Identical snapshots are now dropped.
- **The voice model is no longer loaded twice at boot**: two concurrent
  voice preparations each loaded a Vosk model, the second leaking the first
  (100-250 MB in the desktop page). A second caller now shares the one in
  flight.
- **Less idle work on the desktop page**: the top-bar clock and the status
  icons are written only when they change (a same-value write repainted the
  blurred bar and woke the dock observers every second); the once-a-minute
  session refresh no longer reapplies an unchanged appearance and background
  (a whole-page restyle), no longer takes a high-accuracy GPS fix (which woke
  geoclue every minute) and only announces the dock when it changed.
- **Capture's top-bar chip polls every 15 s at rest** instead of every 4 s,
  and not at all while the page is hidden.
- **Bluetooth no longer pushes an event every 3 s**: change detection for the
  panel services compared snapshots that each carried a fresh `updated_at`,
  so nothing ever compared equal. The timestamp is now left out.
- **Qwen3-TTS runs on demand**: the server no longer starts it at boot; the
  first synthesis that asks for it starts it, and it stops after 15 minutes
  without one (it held ~275 MB and a context on the discrete GPU while unused).
  Settings still reports it ready when its model is downloaded.
- **Plugins idle more cheaply**: Studio stops after 10 idle minutes (freeing
  its audio caches) and closes its AudioContext when its window closes; Music
  scrolls a long title only while playing and keeps its now-playing report
  running after the window reopens; the Clock suspends its audio when a ring
  ends; Mail's IMAP IDLE wakes once a second instead of four times; the Files
  drive watch polls every 10 s instead of 4 s. Published as Studio 0.1.6,
  Music 0.1.1, Mail 0.1.6, Clock 0.1.1, Files 0.1.5 and Capture 0.1.9.
- **The wake-word model loads when it is first needed**: with Whisper as the
  speech engine, the Vosk model for the wake word was loaded at boot and kept
  for the whole session (100-200 MB in the desktop page). It now loads on the
  first long-press (a moment of warming up) and is freed after 10 minutes
  unused.
- **Unused plugin processes stop after 90 seconds**: every process plugin is
  started at boot to learn its tools and routes, and the on-demand ones then
  waited their full idle stop (10 minutes) before going away. A process that
  has not served a request yet now stops after 90 s; one in use keeps its own
  idle stop.

## [0.3.7] - 2026-12-05

### Added

- **Plugins can push notifications** (`POST /api/notify`, SDK
  `host::notify`): a process plugin shows an alarm, a timer or a reminder on
  the user's desktops the moment it fires, instead of waiting for its top-bar
  module to poll. The server names the plugin from a per-process token,
  checks sizes and rate-limits each plugin; desktops get it on the `notify`
  event topic, dedupe it by key, ring alarms and timers, and open the
  plugin's window on click. Plugins with an idle stop can ask to be started
  again at a given time (`host::wake_at`). Clock rings, Tasks reminders and
  Contacts birthdays, Calendar reminders and Feeds alerts use it on servers
  that list `plugin-notify` in
  `/api/system/version`, and keep polling on older ones. Tasks and Contacts
  open the task or contact another app asks for (`plugin:focus`).

- **A catalogue plugin can take over from another** (`replaces` in
  `plugin.toml`): the server installs the successor where the old plugin is
  installed, carries each user's activation over and removes the old one.
  Older servers ignore the field. Music uses it to replace Radio.
- **Shared `autocomplete` control** in the UI library: a text field with
  suggestions (async source, keyboard navigation, avatars), first used by
  Mail's recipients.
- **Icons for the new plugins** in every icon set (monochrome and the
  coloured Infinity light and dark).
- **LiteAura shell: find, zoom and print inside web pages.** The Browser's
  find (Ctrl+F, Ctrl+G), zoom (Ctrl+Plus, Ctrl+Minus, Ctrl+0) and print to
  PDF (Ctrl+P) now work natively in pages. While a page has the focus the
  shell keeps these keys and the Print keys from the page and hands them to
  the desktop, so Screenshot's shortcuts work there too. The key set can be
  changed by the web UI (`setShortcuts`).
- **Plugin improvements**, published as Browser 0.2.9, Calc 0.1.6,
  Calculator 0.1.4, Calendar 0.1.3, Files 0.1.4, Image 0.1.3, Impress 0.1.6,
  Keyboard 0.1.3, Mail 0.1.5, PDF 0.3.5, Studio 0.1.5, Word 0.1.6 and
  YouTube 0.1.3. Mail, Editor and Music need server 0.3.7 (Mail and Editor
  changes ask for approval there).
  - **Calc**: several sheets per workbook with formulas across sheets
    (`=Data!B2`); cell formatting and number formats; sort by several
    columns, an autofilter, frozen rows and columns; column, bar, line, area
    and pie charts on the sheet. Opens and saves .xlsx as well as .ods. New
    functions (VLOOKUP, HLOOKUP, INDEX, MATCH, XLOOKUP, SUMIFS, COUNTIFS,
    TODAY, DATE, TEXT, TEXTJOIN and more, with Italian names). The grid
    grows to 10,000 rows by 200 columns with virtual rendering; new tools
    for sheets, formatting, sorting, filters, charts, freezing, xlsx import
    and export. .xlsx and .csv open in Calc from Files.
  - **Impress**: pictures on slides (from Files, AI pictures, drop or paste)
    with picture layouts; tables, free text boxes and shapes you can drag,
    resize and stack; undo and redo for every edit, including the
    assistant's. Export to PDF (one page per slide, as the editor shows it)
    and to .pptx; import .pptx as well as .odp. A faster deck list and an
    autosave that sends only the changed slides. New tools for pictures,
    tables, shapes, export and import.
  - **Calendar**: recurring events (daily, weekly on chosen days, monthly,
    yearly; interval, end date or count) editable for one occurrence, the
    following ones or the whole series. Multi-day events, coloured calendars
    you can rename and hide, week, day and agenda views next to the month,
    also on phones. Drag events to another day or time and resize them.
    Several reminders per event, fired by the plugin even with the window
    closed. Import and export .ics, and two-way CalDAV sync (Nextcloud,
    Fastmail, Radicale, iCloud with an app password).
  - **Calendar shows tasks and birthdays**: tasks from Tasks, with a
    checkbox to tick them, and birthdays from Contacts, with the age, appear
    in every view as two calendars you can hide.
  - **Clock popover**: shows the next alarm from the Clock plugin; the clock
    chip gets a small dot when one is due within a day.
  - **Image**: crop with free or fixed ratios, draggable handles and a
    straighten dial; resize by pixels or percent (Lanczos). Non-destructive
    undo and redo saved with each picture (Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y).
    Editable text boxes with installed fonts, freehand brush, marker and
    highlighter, arrows and shapes, an eraser. Save a Copy as JPEG, PNG or
    WebP into Pictures. The assistant can crop, resize, add text and shapes,
    undo, redo and export (`image_edit`, new `image_export`).
  - **Word is the app for writing**: find and replace (Ctrl+F, Ctrl+H) with
    match case and whole word; comments with replies and resolve; footnotes
    and endnotes that survive .odt, .docx and PDF; New from template (blank,
    letter, invoice, report, notes); quieter autosave (3 s, plus on blur and
    hide, unchanged saves skipped). New tools `doc_find`, `doc_replace`,
    `doc_comments`, `doc_comment`, `doc_footnote`, `doc_templates`,
    `doc_import`.
  - **PDF opens, reads and annotates PDFs only.** Writing new documents and
    `pdf_create` are gone (the PDF and Word plugins must be updated
    together). Documents written before stay listed, open read only, can
    still make their PDF and move to Word with Open in Word (`pdf_to_word`).
  - **Mail**: conversations (threaded list and reader), reply all without
    your own addresses, correct In-Reply-To and References. Rich-text compose
    (HTML plus plain text) with per-account signatures, quoted replies, and
    drafts saved locally and to the server's Drafts folder. Star, mark unread,
    move, archive and delete to Trash, with a Starred view and filters. One
    IMAP session per account with IDLE (polling fallback) and incremental
    CONDSTORE sync: new mail arrives without a manual sync. FTS5 search. New
    tools `mail_mark`, `mail_move`, `mail_archive`, `mail_delete`,
    `mail_reply`, `mail_drafts`, `mail_thread`.
    To, Cc and Bcc suggest recipients as you type, from Contacts and from
    addresses already seen in mail.
  - **Browser**: find in page (Ctrl+F with a match count), page zoom
    remembered per site (Ctrl +/-/0) and print to PDF, with matching tools.
    Native find, zoom and print inside the page need a newer LiteAura shell;
    until then find and zoom fall back to page scripts.
  - **Terminal**: scrollback search (Ctrl+Shift+F), font size and colour
    palettes saved per user, and split panes (right or down, each its own
    shell) with keyboard focus switching.
  - **YouTube**: local watch history, a play queue that advances when a
    video ends, and playlists, from card menus and tools.
  - **Files**: compress to .zip, .tar.gz or .tar, extract archives safely
    (zip slip, size and bomb guards), browse an archive read only, and pin
    favourite folders to the sidebar.
- **New plugins in the catalogue**.
  New accounts get Music instead of Radio.
  - **Music replaces Radio**: one player for your own music library and
    internet radio. It scans `~/Music` and folders you choose and reads tags
    and covers from the files; missing details and covers come from
    MusicBrainz without touching the files. Albums, artists, songs, genres,
    folders, a queue with shuffle and repeat, playlists, favourites, recently
    played, near-gapless playback and media keys. Radio keeps everything and
    adds favourite and recent stations. Audio files opened
    from Files play at once with the queue carrying on after them; files
    outside the music folders stay out of the library views. Tools
    `music_*`, which also take a file or folder path.
    **Discover**: free, legal music from Audius and the Internet Archive
    with no setup, and from Jamendo with your own client ID entered in Music
    settings (shown masked, sent only to Jamendo). Streamed tracks share the
    queue, favourites, playlists and history, and suggestions follow your
    desktop language. Tracks whose licence allows it download into
    `~/Music` with the licence in their tags. Tools `music_discover` and
    `music_download`.
    Radio and Discover open straight onto a grid you can play: popular
    stations of your country or trending tracks of the last source used,
    with one row of chips above it (country, popular, favourites, source)
    and genres and moods behind a filter button. On phones there is one
    Back.
  - **Monitor**: CPU per core with clocks, memory and swap, GPUs (amdgpu,
    Intel, NVIDIA through nvidia-smi), temperatures and fans, disks, network
    and battery, with live charts. A Processes view with search, sorting and
    a tree; End or Force quit after a confirmation, with a server-side guard
    that protects LiteAura, the session, system and other users' processes.
    It shows which local AI runtimes are running and how much video memory
    they hold. Tools `monitor_status`, `monitor_processes` and `monitor_kill`
    (always confirmed on screen). It reads only while the window is open or a
    tool asks.
  - **Notes**: markdown notes with live preview, clickable checklists,
    #tags with a tag filter, colours, pin, archive and a 30-day trash.
    Full-text search (SQLite FTS5, accents ignored, highlighted passages).
    Pictures pasted into a note are stored with it; export to Markdown or open
    in Word; import .md and .txt. Phone layout, and tools for the assistant to
    create, search, read, update, tick, tag, pin, archive, delete, restore,
    export and import notes ("segnati che…", "prendi nota").
  - **Clock**: alarms, timers, stopwatch and world clock. Alarms and timers
    are scheduled by the plugin process and ring on any open screen even with
    the window closed (Snooze, +1 min, Stop). The world clock searches about
    230 built-in cities and every time zone. Tools `clock_alarm`,
    `clock_timer`, `clock_world` and `clock_time_in` ("timer 10 minuti",
    "svegliami alle 7").
  - **Tasks**: lists with colours and icons plus the Inbox; tasks with due
    date and time, priority, checklist and repeat rules; Today, Upcoming,
    Overdue and Completed views, completion with undo, drag to reorder or move.
    Quick add understands English and Italian ("buy milk tomorrow 9am !high
    #shopping"). Reminders are fired by the plugin process and shown as
    notifications with Done and Snooze. Tools for the assistant ("ricordami
    di…"), and `/api/tasks/due` lists tasks in a date range for the calendar.
  - **Contacts**: an address book with photos, labelled emails, phones and
    addresses, groups, favourites and accent-insensitive search with an A to Z
    index. vCard 2.1/3.0/4.0 import and 3.0/4.0 export, duplicate suggestions
    with merge, and optional two-way CardDAV sync with encrypted passwords.
    Birthdays for the calendar with an optional reminder, a name and email
    search route for mail, and thirteen `contacts_*` tools ("scrivi a Marco"
    looks up the address first).
  - **Editor**: a plain text and code editor with tabs, line numbers and
    syntax highlighting (JS/TS, Rust, Python, JSON, HTML, CSS, Markdown,
    shell, TOML, YAML, SQL, C and more). Find and replace with regex, go to
    line, word wrap, font size, Markdown preview, recent files, phone layout.
    Safe saving: unsaved-changes guard, detection of changes on disk, atomic
    writes that keep line endings and encoding; files of several MB stay fast.
    Tools `editor_open`, `editor_read`, `editor_write`, `editor_patch`,
    `editor_find`, `editor_list_open`.
  - **Screenshot**: the whole screen, a region dragged over the frozen
    screen, or one window, with an optional 3, 5 or 10 second delay; Print,
    Shift+Print and Alt+Print work with the window closed. A quick editor
    (crop, arrow, rectangle, highlighter, pen, text, pixelate, undo); copy,
    save to Pictures/Screenshots, open in Image. History of recent shots and
    tools for the assistant (taking one always asks first). X11 sessions only.
  - **Photos**: a photo and video library for the Pictures folder, added
    folders and plugged-in cameras, with incremental scanning and EXIF dates,
    cameras and GPS. Timeline by day, month or year in a fast grid,
    Favourites, Videos, Recently added, a restorable Trash and albums. Places
    on a map with city names from OpenStreetMap (can be turned off). A
    full-screen viewer with zoom, swipe, slideshow, video, lossless JPEG
    rotation, an info panel, export and Edit in Image. Tools `photos_*`.
  - **Reader**: EPUB, plain text, markdown and CBZ comics from `~/Books`,
    from Files or imported. Paged or scrolling reading with themes that
    follow the desktop, font, size, spacing and margins, contents, search and
    a progress bar. Remembers the place in every book; bookmarks, highlights
    with notes and export to markdown. Tools `reader_*` can read or summarise
    the current chapter without spoilers.
    **Discover**: find and download free e-books from Project Gutenberg,
    Standard Ebooks' newest releases and OPDS catalogues you add (a Calibre
    server, a library; the password is encrypted and only sent to that
    catalogue). Books in your desktop language come first, with lists such
    as classics, poetry or children's books in that language. Downloads go
    to `~/Books` without overwriting, join the library with their cover and
    open. Tools `reader_discover`, `reader_download`, `reader_catalogs`.
    **Read aloud**: the book is read with the voice chosen in Settings, like
    an audiobook. The sentence being read is highlighted and followed, a tap
    jumps there, chapters run on and the saved place follows the voice. A
    compact player has previous and next sentence, speed and a sleep timer,
    with lock screen and media keys. Tool `reader_read_aloud`. While a book
    is open the library's actions leave the window bar and the title keeps
    its room on phones.
    **arXiv**: search papers by keyword or author, browse and follow
    categories, read an abstract and copy its BibTeX. A paper is saved from
    arXiv's HTML version with real formulas, figures and sections into a
    Papers shelf, works offline and can be read aloud. **PDF reflow**: a PDF
    (an arXiv paper without HTML, or any PDF opened in the Reader) is turned
    into a flowing book inside the Reader itself, with PdfCraft's layout
    code built in, so the PDF plugin is not needed; the original stays one
    tap away. Discover is one search field and one row of chips for every
    source; wide formulas and tables scroll sideways. Tools `reader_arxiv`,
    and `reader_open` with `reflow`.
  - **Recorder**: voice memos recorded in the window with a live waveform,
    level meter, pause and a choice of microphone. Audio is uploaded every
    second, so a crash loses at most a second. A library with search over
    titles, tags and transcripts, rename, tags, delete to the Files trash,
    waveform scrubbing, playback speed, trim, and export or conversion to
    MP3, WAV, M4A and more with ffmpeg. Transcripts from the desktop's Whisper
    with clickable timestamps and copy to Notes. Tools `recorder_*`; the
    assistant can get a recording ready but only you can start it.
  - **Feeds**: news through RSS, Atom and JSON Feed with site
    autodiscovery, folders, OPML import and export and one-tap suggestions
    per language. Background refresh with conditional requests and backoff,
    full-text search and a configurable retention. A three-pane reader that
    stacks on phones, with unread counts, stars, clean articles, optional
    full text and keyboard navigation. Podcasts play in the window with
    resume, speed, an Up next queue and downloads to `~/Podcasts`; optional
    per-feed notifications. Tools `feeds_*` and `podcasts_*`.
- **Happy Walk: a livelier town** (the plugin is not published yet).
  - One size of cube for everything: houses, trees, cars and people are all
    built of the same 4 cm voxels. The models are now recipes in Rust
    (`game/src/models.rs`), meshed when the game is built, with a coarser
    version for far away. The Python script and the `.vox` files are gone.
  - Villas: detached houses in gardens behind a hedge and a gate, in the
    residential and green parts of town.
  - Day and night: a day of eight minutes. At night windows, lamps,
    headlights and stalls glow, and the street lamps near the character
    light the street.
  - The character's own bike (B) and car (M), also from three icons under
    the map.
  - New cars in the traffic: police cars, a limousine, a sports car.
  - A round map in the corner. It turns with the character and shows where
    to go (the office, the scene, the suspects not yet questioned), the way
    being walked and what is on in town. A tap enlarges it.
  - Things going on in town, different every day: concerts on a stage in
    the evening, morning markets, street musicians, open-air cinema in the
    parks at night, and marches with placards and a banner. Cars wait
    for the march to pass.
  - Performance: the 4 cm cubes first cost about a quarter of the frame rate.
    The city now draws lots at three levels of detail by distance (4, 8 and
    16 cm), keeps night lights in the same mesh as everything else and hides
    lights that are off. Daytime is back to 60 frames a second in the test
    browser; a concert or film at night runs at 55-57.
  - Screenshots in the plugin's documentation (`docs/screenshots/`).
  - Ambulances and fire engines in the traffic. Now and then one of them, or
    a police car, comes by with its siren on: beacons flashing (lighting the
    street at night), faster, down the middle of the street. The other cars
    pull over to the kerb and let it through, also at crossings.
  - The police at the crime scene: a car parked by the kerb with its
    beacons on, and an officer to question. The officer tells what was found
    there and gives a lead (someone who may have seen the culprit, an alibi
    to check), never the answer. Cars swerve round the parked car.
  - A reward in euros for every case solved, more for harder cases, shown in
    the notebook with the money earned so far.
  - The character's home, near the office. Its bike and car wait there:
    the character gets on only next to one, and gets off wherever it likes,
    leaving the ride there (a car left in the street goes to the kerb). The
    map shows home, the office, the bike and the car.
  - Car parks: lots with two rows of bays, parked cars, a pay machine and a
    P sign, also marked on the map.
  - A click or tap on a person of the case, or on the officer, walks the
    character up to them and opens the chat.
  - Zebra crossings halfway along some blocks, many with traffic lights. Cars
    stop at red and for anyone crossing; sirens go through red lights but
    stop for people. Some streets have bike lanes, with the cyclists riding
    in them.
  - Passers-by no longer walk through each other: they step aside or wait,
    keep behind slower walkers, stop at shop windows and cross the street
    at the zebras (at the green man where there are lights).
  - Parks with a pond: a wooden footbridge over the water, lily pads and
    reeds, goldfish under the surface, a mallard with her ducklings,
    pigeons that fly off when the character comes near, a squirrel and
    gulls circling overhead. The map shows the water.
  - Sounds, all made in the browser: steps that sound like what they are on,
    horns, a bicycle bell, sirens, quacks, pigeons, birdsong by day and
    crickets at night, the town's hum, the car's engine and a till for the
    reward. A speaker button beside the wardrobe's turns them off.
- **Walk, bike and car icons** in the shared icon library (`ui/walk`,
  `ui/bike`, `ui/car`).
- **Split dock: top and bottom set apart.** With the dock split in two,
  Settings → Appearance now has a hiding mode (never, autohide, intellihide)
  and a size for the bottom dock of its own, next to the top dock's. A profile
  from before keeps the same values for both halves.

### Changed

- **No bottom action bar on phones.** Windows no longer repeat their actions
  in a row of icons along the bottom of a phone screen: the actions live in
  the window's top toolbar, the rest in its More menu, and the content reaches
  the bottom edge. Actions that were only at the bottom moved up: Image's
  Crop, Text and Draw, Impress's Add slide, Monitor's Refresh, Clock's add
  button and Editor's menu. Players (Music, Feeds podcasts, Reader's read
  aloud) stay at the bottom. The shared `actionBar` component is gone, and
  the responsive harness fails a window that shows a bottom action bar on a
  phone.

### Fixed

- **Recent files in the launcher open in Files** when the app for their type
  is not installed, instead of doing nothing.

- **No long dashes** in the desktop texts and in Browser, Keyboard,
  Calculator, PDF, Studio, Terminal, YouTube, Word, Installer and Files, in
  every language.

- **The assistant asks before changing mail or files through the new
  tools.** Moving, archiving and deleting mail (`mail_move`, `mail_archive`,
  `mail_delete`) and writing files from the Editor (`editor_write`,
  `editor_patch`, not a dry run) now show the approval card, like
  `file_write` and `mail_send`; a send that completes a draft names it.
- **Files open in their app.** Text and code files open in the Editor,
  `.ics` in Calendar, `.vcf` in Contacts and `.epub` in Reader; without that
  plugin installed the preview opens as before (also for Browser downloads).
- **Fewer dashes in Settings.** The option labels and hints that used long
  dashes now read with colons, commas, parentheses or full stops, in every
  language.
- **The profile picture shows on the machine's login screen.** A picture set
  in Settings → Account reached only the sign-in list of the same browser
  profile; with Linux accounts the list always showed initials. A session now
  serves the picture from its own database, and publishes it with the
  account's look (`PUT /api/greeter-look`, validated as a base64 JPEG, PNG or
  WebP of at most 512 KB) so the greeter, which runs as another account, can
  show it too. A new picture is published as soon as it is saved.

## [0.3.6] - 2026-12-04

### Added

- **The top bar can be split in two.** Settings → Appearance → Top bar
  position has a new choice, Split: the clock, the weather and the status
  chips stay along the top edge, while the plugin tray, the Plugins button
  and the voice bar move to a dock centred on the bottom edge, the way a
  menu bar and a dock share the screen. The pieces are moved rather than
  copied (`web/js/hudDock.js`), so every menu, click and the Touch Bar
  mirror keep working, and any other position puts them back where they
  were. Both halves hide and come back together, from either edge, with
  autohide and in a fullscreen window, where the window gives up both bands
  while they are revealed so neither covers the app's own toolbars; the
  desktop leaves room for both bands, and every bar style (rail, isles, strip, capsule) draws the dock.
  Phones keep their single status bar.

- **Intellihide for the dock.** Settings → Appearance → "Hide the dock" now
  offers Never, Always (back at the edge, the old autohide) and Intellihide:
  the dock steps away only while a window covers it and comes back as soon
  as nothing does. On a split dock each half decides on its own, so a window
  against the top edge hides the status bar and leaves the apps dock up.
  Opening, closing, moving and resizing windows are followed as they happen,
  the edge still summons a hidden dock, and existing autohide settings carry
  over.

- **Fullscreen video in the Browser.** A video's own fullscreen button
  (YouTube, Vimeo and any other player) now works: the page fills the
  screen, the Browser window going fullscreen around it with its tab strip
  and toolbar out of the way. The player's button, Escape, the top-bar
  bubble or switching tab bring everything back, and a window that was
  already fullscreen stays so. Pages used to refuse the request silently
  because the shell never answered it. Browser 0.2.8 needs this release
  (`min_host = "0.3.6"`) for the updated shell, which takes over at the next
  session start.

### Fixed

- **The dock no longer sticks over Browser pages and web apps.** With
  autohide, or around a fullscreen window, a dock summoned at the edge stayed
  up once the pointer moved down onto a Browser page or a web app, most
  visibly right after restoring a window from fullscreen: those pages send
  the app no pointer events, so the last position read on the way out kept
  the dock up. Leaving the app's own page now counts as moving away. The
  other way round, a hidden dock over a Browser page could not be brought
  back, because the page covered the screen edge; a thin strip along that
  edge now stays open while the dock is hidden.

## [0.3.5] - 2026-12-03

### Added

- **Happy Walk, a voxel detective story (in development, not published).**
  The foundations of a third-person walk through a pastel voxel city where
  the character is moved only by voice and answers back: a Bevy game built
  for the web and framed in a window (`plugins/happywalk/game`), a bridge to
  LiteAura's own speech recognition (Vosk with a restricted vocabulary and
  partial results), language model and voice, and a log of how long every
  link of that chain takes. On top of that, the first playable piece: a
  fixed neighbourhood of cube buildings, a voxel character in separate
  blocks that walks, turns, changes pace and stops on spoken commands
  (Italian and English, acted on from partial results; the keyboard does the
  same for testing), and bumps into buildings, lamp posts and the hedge with
  a jolt and an ironic line, spoken and shown in a bubble. The lines are
  written by the language model chosen in Settings (the user's
  OpenAI-compatible endpoint, or Ollama with the answer constrained to the
  expected shape), from what the player said, what happened and a short
  memory of earlier moments; a sentence that is no command goes to the model
  too, which may answer with one of the orders. A fixed line is said only
  when the model is off or late. The look is voxel: every model is a
  MagicaVoxel file on one pastel palette, written by a script
  (`plugins/happywalk/tools/make_assets.py`) and meshed greedily with soft
  ambient occlusion; the neighbourhood has shops with awnings, trees,
  benches, planters and lamp posts, the character is a small round figure
  in a beanie, and the sky turns slowly from day to evening. The city is
  endless and grown from a seed: districts, lots of homes, shops, parks and
  squares, and named places (the bakery, the newsstand, the park), loaded
  around the player as it walks. Passers-by walk the pavements and answer
  when greeted or walked into; cars and bikes drive the streets and always
  stop for the character, with a hoot. Naming a place ("vai al forno")
  sends the character there by itself along the streets, and errands (buy
  bread, fetch the paper, a walk in the park) come five to a round. The
  last seconds of play are always recorded and "clip" keeps them as a video
  with sound; a bump gets a close slowed look and the character looks back
  at the camera as it speaks. Houses have balconies with pots, shutters,
  climbers, chimneys and roof gardens, in a manner of their own in each
  district, and shops have their wares outside. Commands exist in Italian,
  English, Spanish, French and German. The character is the player's to
  dress: a wardrobe opens at the first game (skin, height, hair, beard,
  glasses, hat, clothes, scarf, shoes, backpack, each with its colours, and
  a button for a random look), and every passer-by is a person of its own
  made the same way from the city's seed, no two alike, cyclists included
  (with their hands on the handlebars and their feet on turning pedals).
  Cars come in four kinds (hatchbacks, a taxi, delivery vans, an ice-cream
  van), with turning wheels, a driver at the wheel and a horn of their own.
  Each player names their town in the wardrobe, and the name is the city:
  the same name, the same town. The wardrobe is a studio with a podium
  before a painted town. A mystery generator writes fair, levelled cases
  (absurd crimes, suspects, traces, sightings, alibis) for the detective
  story the game is becoming, and the cases can be played: someone reports
  the crime, a question mark marks the scene, suspects wait by their places
  and answer questions (from the notebook or freely by voice) as the model
  plays them, and an accusation closes the case with a confession or an
  escape. A notebook beside the game shows the clues and works without a
  microphone. Cases are met on the way: after a couple of errands, someone
  who needs help waits on the pavement along the way to the next one, an
  exclamation mark over their head, calls out as the character comes near,
  and tells their story when reached; afterwards the notebook sends the
  character back to the errands. The city is drawn in far fewer pieces:
  each chunk is one mesh, far chunks use coarser models, nothing beyond the
  fog is drawn, and the shadow map is smaller. The sun now really lights the
  city: a second light, meant for the wardrobe, kept every shadow on and the
  sun off, and a strong ambient light had made up for it, flat and washed
  out. With one light the sun is warm, the shade blue-violet, trees and
  buildings cast shadows, and the palette is fuller (deeper pastels, a
  darker asphalt, the fog farther off).
  The character has a personality of its own (theatrical, a proud citizen
  with grudges against lamp posts and a weakness for bread), each line is
  asked from a different comic angle, and the model is told concretely what
  happened (what was hit, how often, the hour, a mood that builds up).
  Then the game was redesigned as a detective story with ordinary controls.
  Taken out: the character's lines and every spoken voice, the always-on
  voice commands, the errands, the fixed stand-in lines, the character's
  personality file and its comic angles; passers-by no longer speak, they
  stop and hop when bumped or greeted. The character now walks with the
  keys (arrows or WASD, Shift to run), a joystick on touch screens, or a tap
  on the ground that sends it there along the streets, and it slides along
  walls instead of stopping at a graze; only people give a jolt. Doors open
  onto rooms built on the spot and thrown away on leaving: the detective's
  office, shops and homes, seen from the open front like a doll's house,
  while the city outside waits. The game starts in the office, where a
  client comes in and tells what happened; every suspect waits in a shop or
  home of their own, which the notebook lists with the distance and a
  button to walk there. Next to someone the notebook becomes a chat, typed
  or dictated with a microphone button (free speech, only while it is on),
  and the language model answers as that person with the whole
  conversation as history; after a first answer the notebook notes what
  showed. A right accusation makes the culprit confess in their chat, and
  back at the office the next client comes. Tried in a headless browser
  against a stand-in model, not yet with the real model or a microphone. See
  `plugins/happywalk/docs/README.md`.
- **Shared UI: `swatches`.** A row of colours to pick one from, with roving
  keyboard focus like `segmented` and a "none" choice
  (`web/ui/components/choice.js`).
- **Plugins: a web game is built when its plugin is published.** The
  publish workflow runs `plugins/<name>/scripts/build-web.sh` when a plugin
  has one, and CI tests the Happy Walk game and checks that it compiles for
  the web.
- **Plugins: `publish = false` keeps a plugin in development out of the
  catalogue.** Until now a new plugin directory on `main` was published by
  its first push; with this line in `plugin.toml` it is neither offered nor
  packed.

### Changed

- **Sign-in and lock screens: nothing moves while nobody is there.** The two
  blurred accent glows that drifted behind the gate are gone: they were
  barely visible, and animating them kept the compositor drawing sixty
  frames a second, about a third of a core for as long as the sign-in screen
  was up. The lock screen's swipe hint now stops after 30 seconds without
  input and starts again on the first touch, key or pointer move.

### Fixed

- **Sign-in: the login screen no longer resets itself while you type.**
  After a sign-out or an expired session the app's timers (the minute
  session refresh, the top-bar chips) kept calling the server and being
  refused. Each refusal showed "Session expired — sign in again" once more
  and drew the sign-in screen again, clearing the password being typed, so
  signing in only worked when typed quickly. Expiry is now announced only
  when there was a session to lose, and a sign-in screen already on display
  is left as it is.

- **Terminal: links printed by a CLI open in the Browser.** xterm already
  made OSC 8 hyperlinks clickable, but its fallback is a JavaScript confirm
  followed by `window.open()`, which the kiosk refuses, so Claude Code's
  login URL went nowhere. The terminal now hands those URLs to core's link router,
  so they open in the user's link-handler plugin (the Browser by default),
  exactly like a link clicked anywhere else.

- **Browser: sign-in popups keep their opener, so Google login finishes.**
  A page that opens a sized window (Google and Apple sign-in, OAuth consent)
  used to become a Browser tab, which lost `window.opener`; Google's
  `gsi/transform` shim then waited forever on a blank page. Such requests now
  open a real popup over the page with the same profile and opener, and close
  themselves when the flow hands the credential back. Plain `target="_blank"`
  links still open as Browser tabs.

## [0.3.4] - 2026-11-25

### Fixed

- **Touch Bar: the shell no longer runs out of memory while the bar
  animates.** Every picture grabbed from the bar's page was kept alive
  forever by its own "ready" handler, which leaked about 13 MB a second at
  the ambient rate until the kernel killed the shell. Each grab is now freed
  as soon as its picture has been read.

## [0.3.3] - 2026-11-23

### Changed

- **One place for every update.** The Updates window is gone: the Plugins
  window's Updates section shows the system, Ollama and the apps together,
  and the top bar's update chip opens it. An overview ring shows how far the
  whole update is (or how many updates wait), with the size to download, the
  download speed and time left, how many packages are installed, the package
  being worked on and one "Update all". Every package has its own row whose
  line fills as it downloads and installs, with its size and state. The
  numbers come from the Updates plugin, which now asks apt beforehand what it
  will download. The system's update history joins the install activity.

### Fixed

- **Installer: its progress ring no longer breaks other windows' bars.** It
  registered a page-wide `--p` that stopped every other `--p` from being
  inherited — the Plugins window's download bars included.

## [0.3.2] - 2026-11-23

### Changed

- **Browser: offering to save a login no longer reveals the saved
  password to the window.** The plugin says whether a login a page kept is
  new, changed or already saved, with the rule it saves by; which saved
  logins are the site's own (and may be filled unasked) is its call too.
- **Radio searches like the assistant.** The station grid and the
  now-playing artwork come through the plugin (the same Radio Browser search
  the assistant uses, and the User-Agent MusicBrainz asks for) instead of the
  window calling those services itself.
- **Mail: the provider list is the plugin's.** The add-account form no
  longer falls back on its own, older copy of the provider servers.
- **Updates: a package cut off mid-install counts as failed for the
  assistant too**, as the window already showed it.
- **Impress: slides are stored the same way whoever writes them.** The
  plugin keeps every slide's layout, animation and text fit valid on save
  (the assistant's slides included); the window takes the lists of themes,
  layouts and animations from the slide specification the export uses.
- **Word: the page you type on is set from the export's own styles.** The
  plugin computes the page's fonts, sizes, spacing and colours from the
  document styles the export uses, instead of the window keeping a copy of
  them; and inserted pictures are prepared by the same rules as the
  assistant's (a transparent picture stays transparent).
- **Capture: caption and style edits are single operations.** Moving,
  resizing or retyping a caption and changing your style guidelines or its
  lock no longer send the whole project back; the AI can move a caption too,
  and can never unlock a style you locked.
- **Installer: the account fields follow the same rules while you type and
  at the review.** A computer name starting or ending with a dot and a
  letters-only password are refused by both; so are the username `root` and
  a `:` in the full name.
- **Installer: the disk step knows what the last step will refuse.** Which
  disks can be erased, which partitions can take the system and which EFI
  partition is reused are decided by the installer's Rust and sent with the
  disk list; the helper validates with the same rules. A disk holding macOS
  or a partition in use (encryption, LVM, RAID) is no longer offered for
  erasing only to be refused at the review.
- **Studio: what you see is what plays.** Euclidean rhythms play where the
  grid draws them (the kick of `e4` was three sixteenths late); a macro knob
  moves its targets by the documented amount, once; WaveMe offers every
  module the engine has (Delay, Reverb, Chorus included) with their real
  ports, ranges and twelve waveforms; automation lanes list the track's
  sends and inserts and no longer master controls the renderer ignores. The
  factory presets come from the engine (the assistant can see them) and
  twenty of them no longer set parameters that do not exist.
- **PDF: page numbers on an exported document are stamped once.** The
  plugin adds them in the same step as the export (one undo instead of two);
  without the print engine the numbers were drawn twice.
- **Calc (the spreadsheet) computes in Rust and reads Italian.** Formulas
  are computed by one engine in the plugin, the same for the window, the
  assistant (which now reads each formula's result) and the `.ods` export
  (which now carries the results). `2,50` is two and a half, not 250;
  `1.000` is a thousand; `0,1+0,2` shows 0,3; `10%` and `€ 5` count as
  numbers. Errors say what went wrong (`#DIV/0!`, `#VALUE!`, `#CIRC!` for a
  formula that refers to itself), explained in the status line. New
  functions: IF, ROUND, ROUNDUP/DOWN, IFERROR, AND/OR/NOT, SUMIF, COUNTIF,
  AVERAGEIF, COUNTA, MEDIAN, PRODUCT, MOD, POWER, SQRT, ABS, INT, text
  functions; `;` separates arguments and the Italian names (SOMMA, SE,
  ARROTONDA…) work. The grid gains Delete, Ctrl+Z / Ctrl+Y, Ctrl+C / X / V
  (formulas move their references), range selection with the sum, average
  and count of it, F2, arrows and Tab that confirm and move, resizable
  columns, numbers aligned right with thousands grouped, long text running
  over empty cells, and the save time in the interface language's clock.
- **Calculator behaves like a pocket calculator.** It takes the keyboard
  (digits, operators, Enter, Backspace, Escape) while it is the window in
  front; `%` is a percentage (`50+10%` is 55, `200×15%` is 30); `2π` and
  `3(4+1)` multiply; `±` flips the sign of the number being typed; a bracket
  left open is closed at `=`; the answer shows, muted, while you type. A
  DEG/RAD switch in the bar sets the angle unit (degrees by default, so
  `sin(30)` is 0.5); the deg/rad keys gave way to `10ˣ` and `∛`. Errors are
  said in your language ("Non si può dividere per zero").
- **Calculator: the typed numbers are readable.** The expression above the
  result was tiny grey capitals; it is now in the same face as the result,
  sized with the window, a step smaller. It and the history show `×`, `÷`
  and `−` as the keys do, instead of `*`, `/` and `-`.
- **A quieter search field everywhere** (Files, Mail, Browser, Radio,
  YouTube, Studio, the Plugins window): a soft pill in the grey of the window
  bar's buttons, the magnifier a small glyph at its start instead of a black
  disc at its end. Selected, it turns to the window's surface with a thin
  ring in the accent colour; the clear button shows only while there is text.

### Fixed

- **Word: a narrow window keeps the page.** Below 560 px a window on a
  desktop turned the sheet into a strip as tall as the text (a short
  document looked like a white band, not a page). The page now stays in
  proportion, zoomed to the window; only a phone reflows the text.
- **Word: saving the Design dialog no longer sets 5 mm margins.** Margins
  the user had not touched were saved as the 5 mm minimum on every side,
  in the editor, the preview and the exported files.

## [0.3.1] - 2026-11-22

### Added

- **The assistant can ask before it acts.** Three new core actions show a
  card in the chat and wait for the answer, in the tool cards' own look:
  - a **question** (`ask_user`), with suggested answers and a text field;
  - a **plan** (`plan_propose`): the steps the assistant intends to take,
    with Approve, Ask for changes and Cancel. Only Approve approves it;
  - the **Python / Rust choice** that opens the plugin builder in a chat
    (`plugin_dev_start`): each language says whether this machine is ready
    for it and, if not, what is missing.
  By voice there is no card: the assistant asks aloud and the next message
  answers. A plan read aloud is approved by a plain yes and cancelled by a
  plain no; anything else is taken as changes.
- **The assistant builds plugins.** Asked for a new app, it opens the plugin
  builder in the chat and works with a fixed set of core commands, never the
  terminal: it creates the plugin from a working template, writes its
  sources, checks them (manifest, window, translations, migrations, clashes
  with other plugins), compiles the engine, packs the `.tar.gz` and installs
  it. Errors come back with their file and line, the compiler's included.
  Nothing is written before the plan is approved, the install asks for
  consent, and none of it works over a remote connection. Each step shows as
  a card in the chat. See [the plugin builder](docs/plugins/builder.md).
- **Plugins in Python or in Rust.** The user chooses on a card. A Python
  plugin needs nothing but the Python that comes with LiteAura: its engine is
  one file using the standard library and a small kit that speaks the plugin
  protocol; it is checked, started as a test and installed in seconds. A
  Rust plugin is compiled, like the bundled ones.
- The builder also works on **installed plugins** (not the store's apps, nor
  the system's own): it opens one, changes its window, skill and
  translations, and installs the changed copy for the account; puts the
  previous version back; uninstalls on request. It can try a plugin's tool or
  route and read the errors its window reported in the page.
- **Choosing Rust installs what the machine lacks.** The package now ships
  the plugin SDK (`/usr/share/shiny/plugin-sdk`) and recommends `gcc`. When
  the Rust compiler is missing, choosing Rust on the card downloads it into
  the user's home with `rustup`, checked against its published checksum; when
  the C compiler is missing it is installed with `apt-get`, after asking for
  the administrator password on a card that hides it and never stores it.
- The language chosen for building plugins belongs to the conversation: it is
  asked once per chat, kept when the chat is reopened, and another chat
  chooses on its own. The plan and its state are kept the same way.
- `POST /api/agent/answer`, the `ask` stream event and the `ask_cards` request
  flag ([chat & agent API](docs/api/chat-agent.md)).

## [0.3.0] - 2026-11-22

### Added

- **The Touch Bar is a Shiny surface (T2 MacBook on Linux).** The kiosk shell
  now draws a page of the app on the bar instead of leaving it to `tiny-dfr`'s
  fixed row of keys, so it is animated and it follows the desktop:
  - the assistant button is the dock's own: the same field of dots, with the
    effect and the reactions picked in Settings → Appearance, and the same
    gestures (one tap opens the chat, two listen, a hold is the wake word);
  - the window in front puts its own controls on the bar. Settings lists its
    sections, the plugin manager its sections and Refresh; any other window
    gets its menu entries, and every window gets full screen and close. A
    window's surface module opts in with `touchBar()` (same entries as
    `contextMenu()`);
  - brightness and volume are sliders: slide a finger along them (a tap on
    volume mutes). Volume wears the dock's icons (muted, silent, one per
    level) and brightness goes all the way down to the backlight off;
  - a tap on the battery or the clock opens its menu on the screen;
  - a swipe scrolls the bar, with inertia; holding Fn shows F1–F12;
  - the bar dims after a minute without input and goes dark after four.
- **Settings → Touch Bar → Dock on the Touch Bar** moves the whole dock
  onto the bar and frees its place on the screen: apps, workspaces (with the
  button that adds one), network, Bluetooth, battery, and the weather next to
  the clock. Chips show a name or a percentage only if the dock does
  (Settings → Appearance). Updates, clipboard, theme, Settings, Plugins and
  the session (lock, suspend, restart, power off) are behind one button that
  opens a menu on the bar itself; it lights up when updates are waiting. The
  workspace switcher keeps a fixed place on the bar, and it and the
  assistant's button leave the screen. Offered only on a machine whose
  shell draws the bar.
- The assistant's dots keep their grain when the interface is scaled up: the
  grid is sized in device pixels, so a zoomed dock shows the same fine dots
  as the Touch Bar instead of larger ones.
- **Voice bar colour: Aurora** (Settings → Appearance), now the default: the
  plate of the assistant's button on the Touch Bar, for the one in the dock.
  A colour chosen before stays as chosen.

### Changed

- **A dock that hides itself gives its band to the windows.** With autohide
  on (Settings → Appearance) the desktop is framed by the gap alone; the dock
  comes back over the windows when the pointer insists at its edge, instead
  of the windows keeping an empty band for it.
- `sudo scripts/touchbar/install-touchbar.sh` now hands the bar to the shell:
  it grants the `video` group the bar's touch surface, the internal
  keyboard's Fn key and the bar's backlight, and keeps `tiny-dfr` from
  starting.
  `--classic` keeps the bar with `tiny-dfr` and installs the row of keys,
  which was redrawn: one icon set of our own, grouped buttons, a clock and
  the battery, and F1–F12 on Fn (it showed the stock media keys, which
  repeated the row and left no way to reach the function keys).

### Fixed

- **Touch Bar: the bar no longer goes missing after some boots and resumes.**
  Its display driver (`appletbdrm`) sometimes leaves the display without a
  driver, and then nothing can draw the bar. The installer adds
  `shiny-touchbar-heal.service`, which re-attaches the display at boot and
  after every resume; the shell picks the display up when it appears.

## [0.2.10] - 2026-11-21

### Security

- **`shiny-auth` (the root password helper) is stricter about its callers.**
  Every account that signs in can reach its socket, so an account can now
  check only its own password; checking another account's password and
  starting a session on the seat are reserved to the login screen
  (`shiny-greeter`) and root. Before, any signed-in account could test other
  accounts' passwords and, by failing on purpose, keep someone (or, through
  the global limit, everyone) from signing in for a minute at a time. The
  login screen also gets its own global attempt budget.
- `shiny-auth` reads at most 8 KB per request within one deadline and serves
  at most 32 connections at once: a caller could make it read an unbounded
  line into memory (hundreds of MB) or hold any number of threads open by
  sending a byte every few seconds. Names it logs are stripped of control
  characters (a username with a newline could forge a log line), and its
  unit caps memory (128 MB) and tasks (64).

### Changed

- **Plugins are published on their own.** A plugin's archive is built and
  added to the signed catalogue when its `version` in `plugin.toml` goes up
  on `main` (`publish-plugins.yml`), not with a server release: only that
  plugin is built. Raising the version is now the act of publishing, so
  work in progress stays on `main` without a version change. The catalogue
  moved to the rolling `plugins` GitHub release.
- A plugin version can state the oldest server it works with (`min_host` in
  `plugin.toml`). The catalogue keeps the previous version for older
  servers and each server takes the newest one it can run. Servers up to
  0.2.9 keep reading the catalogue of their release on Pages, unchanged.
- Browser 0.2.6, Calculator 0.1.2, Calendar 0.1.2, Capture 0.1.7, Files
  0.1.3, Keyboard 0.1.2, Mail 0.1.3, Oorbit 0.7.10, PDF 0.3.3, Radio 0.1.2,
  Studio 0.1.3: rebuilt with the lighter plugin runtime (two threads, no
  fsync per commit on the write-ahead log); no change of their own.

- The database uses SQLite's write-ahead log. The server and every plugin
  process share one file, and a write in one of them (a mail sync, the
  browser history) used to block the reads of all the others. Commits no
  longer wait for an fsync each (`synchronous=NORMAL` on a WAL database): a
  power cut cannot corrupt the file but can lose the last commits. The
  switch happens at start-up and is never fatal; at shutdown the log is
  folded back, so `shiny.db` alone is a complete copy after a clean stop.
  While the server runs, `shiny.db-wal` belongs with it
  (docs/core/data-and-auth.md).
- Plugin processes run two runtime threads instead of one per CPU core (all
  plugin code runs on the plugin's single thread anyway): about 250 fewer
  idle threads with every plugin loaded on a 16-core machine.
- A plugin process is reached as soon as it listens: the server looked for
  its socket every 15 ms, now after 1, 2, 4… ms.
- Image 0.1.2: a dial being dragged renders over a reduced copy of the
  picture, no larger than the window shows it (about 60 ms a step instead of
  140 on a 1600×1200 picture); releasing the dial renders and saves at full
  size as before. Rendering no longer reads the original upload (as large
  as the picture itself). The pixel buffers moved to the end of the table
  row (migration 009): the gallery list and every render used to walk both
  buffers of every picture to reach the small columns after them.
- Calc 0.1.4: a committed edit updates the cells that changed instead of
  rebuilding the whole grid (up to 10,000 cells, three listeners each).
- Traveler 0.1.2: the diary looks up one place name per ~100 m of track
  instead of one per GPS point (each lookup is a request plus Nominatim's
  one-second pause, so a day spent mostly in one place took minutes).
- YouTube 0.1.2: every search shares one HTTP client, so the home page's
  searches reuse the connection instead of a TLS handshake each; a full
  search cache drops its expired entries instead of everything.
- Word 0.1.3: converting a document on open and on every autosave runs off
  the plugin's thread, so a long document no longer holds up its other
  requests.
- Impress 0.1.4: the presentation list lets SQLite count the slides instead
  of reading and parsing every deck's whole content.

### Fixed

- Image 0.1.2: the brightness dial did nothing. The dial sends its value as
  a decimal number and the engine only read whole numbers.
- The session script rewrote `~/.config/shiny/env` at every login, dropping
  every setting but `SERVER_PORT`. It now replaces only that line.
- `scripts/switch-to-process-plugins.sh` keeps the catalogue settings
  (auto-update off, the repository's archive key) in a systemd drop-in, so
  they survive logins and the script runs once.

## [0.2.9] - 2026-11-17

### Security

- Iroh: the remote marker (`x-shiny-remote`) is now stamped by the server-side
  proxy. It used to be added only by the client proxy, so a modified client
  that left it out was treated as the local machine.
- Plugin install, uninstall, rescan and store install are local-only
  (loopback peer and no remote marker): a signed-in remote or LAN client can
  no longer load native code into the server. Accounts cannot be created
  through a tunnel, and the Linux account list and the kiosk session token
  are refused over Iroh/Funnel as well as the LAN.
- The server refuses requests for a foreign `Host` (DNS rebinding) and binds
  `127.0.0.1` by default. **Set `SERVER_HOST=0.0.0.0` to keep serving the
  LAN, and `SHINY_ALLOWED_HOSTS` for a custom reverse-proxy domain.**
- Assistant approval: a call such as `{"command": 1, "cmd": "…"}` skipped both
  the safety guard and the prompt while the Terminal still ran `cmd`. The
  gate and the tool now use the same command. `file_write`, `file_move`,
  `file_delete`, `mail_send` and `mail_save_attachment` ask for approval too
  ("allow for this chat" covers them).
- Terminal: `remote.allow_terminal` is checked on every Terminal route (it
  was only checked when a session was created) and for the assistant's
  `terminal_exec` on a remote turn.
- Files: `/api/files/raw` is sandboxed and serves HTML, scripts and XML as
  plain text, so a file in the home can no longer run script on the app's
  origin.
- Chat: a remote image in an assistant reply becomes a link instead of
  loading on its own (it could carry data out in its URL).
- Login throttling: tunnelled traffic has its own bucket and can no longer
  lock the local kiosk out; oversized usernames cannot grow the limiter.

- Voice: a gated call in a spoken turn is asked aloud and runs when the next
  spoken message is a plain yes (it used to be refused). Typed messages do not
  answer a spoken question.
- Login screen and sessions: the launchers check that the port is answered by
  the server they started (a challenge against a secret in the account's
  private runtime directory) before showing it. Another local account sitting
  on the port could otherwise pose as the login screen.
- `/var/log/shiny` is sticky, and a session never writes to a log that is a
  symlink or belongs to someone else; new session logs are private.
- Bluetooth: the agent confirms only pairings started from the Bluetooth
  panel. It used to accept any pairing a nearby device asked for.
- Kiosk: a browsed page can no longer end the session by posting the exit
  message; the Alt+Q / Cmd+Q shortcut still works there.
- Installer: locale, keyboard, timezone, full name and password are checked
  before they are written into the new system, and only one install runs at
  a time.
- Plugin names are plain identifiers (letters, digits, `.`, `_`, `-`); a name
  such as `*` could stop the server from starting.

### Added

- Process plugins: a plugin can run as its own process (`runtime = "process"`
  in `plugin.toml`, `bin/<name>` instead of a library). It talks to the server
  over a private socket with a versioned protocol
  (`crates/shiny-plugin-protocol`), so a plugin built for an earlier release
  keeps working with later servers, and a crash costs only that plugin: the
  server restarts it, and leaves it stopped after repeated crashes. The same
  `impl Plugin` serves both runtimes; `shiny_plugin_sdk::process::run` is the
  whole `main`. About 5 MB of memory per idle process, 13 ms to start.
- Plugin catalogue: every release publishes one `.tar.gz` per process plugin
  and a signed `index.json` (Pages, `/plugins/`). The Plugin manager's new
  **Apps** section installs, updates and removes them; archives are checked
  against the SHA-256 in the index, the index against the archive key with
  `gpgv`. Without a network the section waits; with no catalogue published
  for the version it says so. The server installs this account's default plugins once and keeps
  catalogue plugins up to date in the background (`SHINY_PLUGIN_AUTO_UPDATE=0`
  turns that off). Details in `docs/plugins/process-plugins.md`.

- Oorbit 0.7.6: models made in Blender, a planet that draws only what you
  can see, and wonders to find. Trees, rocks, bushes, ice, cacti, the
  buildings of the first three eras, people, eight kinds of animal (deer,
  boar, goat, sheep, fox, camel, crab, penguin), birds, carts and boats are
  low-poly models, one Blender script and one `.glb` file each
  (`plugins/oorbit/blender/`, `game/models/`). Each has a near level and a
  simpler far one. Up close the ground fills with grass, flowers, berries,
  mossy stones and scarecrows. People swing their legs and arms as they
  walk, animals walk and wag their tails (on the GPU), and every animal now
  walks head first. Ten wonders hide on the planet: a fairy ring, an
  ancient oak with a little door and a swing, a wreck, a cave with eyes in
  the dark, a totem, a whale that surfaces and blows, a stone head, an
  igloo, a giant's bones and a fallen star. They glint when you come close,
  and a click finds them and tells their story.
- Oorbit 0.7.7: a living planet. The sun goes round once a planet day: the
  far side is night, where windows, fires and lanterns glow and fireflies
  rise over summer meadows. The seasons show: blossom in spring, gold and
  red leaves in autumn, bare trees and snow coming down from the poles in
  winter. Each season has its festival halfway through, at six in the
  evening: flowers, sun, lanterns and stars, plus the planet's birthday and
  the harvest and games the events throw. The people light a bonfire on a
  meadow near the home, dance round it, put up a maypole, bunting, feast
  tables and lanterns, and set off fireworks after dark. A festival eats
  food, makes culture and lifts the mood while it lasts; without enough food
  it is called off, and the people are sad. The top bar shows the season,
  year, time and the next festival.
- Oorbit 0.7.8: villagers with a name. A small cast (three, up to eight as
  the planet grows) with a trade and a character arrive, fall in love,
  marry under a flower arch with the village dancing, have children, grow
  old and die; the ones with a story to tell, and the notable people, leave
  a stone or a statue near the home. Now and then the Chronicle tells a
  little story about them, picked by their character (a goat on the roof, a
  burnt pie, a snoring neighbour, a quarrel and the peace after it). On the
  planet they stroll among the houses with their trade's hat and their name
  over their head; clicking one, or their name in the Society panel, opens
  their card with their family and latest stories. The cast is only story:
  the economy and its pacing are unchanged.

### Changed

- Every plugin except terminal, updates and installer is a process plugin,
  and the Debian package ships only those three: the others come from the
  catalogue (`/usr/share/shiny/default-plugins` lists what a new account gets,
  installed on first run). Plugin versions bumped accordingly.
- `scripts/stage-plugin.sh` lays out one plugin for the package, the archives
  and `scripts/install-plugin-dev.sh` alike.

- `take_query`, `take_path` and `as_int`, copied into ten plugins, live in
  the plugin SDK; the seven copies of the host panels' loopback check are one
  helper. Unused dependencies dropped (`semver` in 16 plugins; `argon2`,
  `aes-gcm`, `getrandom` in Browser; `tokio`, `reqwest` in Traveler).
- Docs: the environment-variable reference and the crate map list what was
  missing.

### Fixed

- Start-up: a system plugin overridden by a copy in the user's plugin
  directory is no longer loaded first and replaced a moment later. That ran
  its `on_load` twice and, for a process plugin, started a process only to
  stop it. If the user's copy does not load, the system copy is still the
  fallback.

- Oorbit: the seasons' colours on trees and bushes were drawn from a
  pattern fixed in space, so they changed while the planet turned; they now
  belong to the planet. Before the server has the calendar the window shows
  plain summer instead of a mix of spring and winter.
- Oorbit draws far less: the props are split into patches with a near and a
  far mesh, the patches behind the planet are hidden, and the near meshes
  show only where details are big enough to see (about 70 000 triangles for
  the whole planet instead of 270 000). People, animals, birds and rain
  beyond the horizon are no longer moved or drawn, finding the cell under a
  point no longer scans all 642 cells, and the game's scripts take about
  half the time per frame. Animals, carts and boats no longer move
  sideways.
- Oorbit's `preview-seed.py` works again (it plays the planet with the
  simulation's own steady player).
- The Vosk model download no longer blocks a server worker for its whole
  duration.
- Live update: the page's event streams end when the server starts draining,
  so a swap no longer waits out the ten-second deadline for them.
- The running binary is fingerprinted at startup, so an upgrade installed
  before the first version check is still offered.
- Registration decides the first admin in one statement; a lost username
  race is a 400, not a 500.
- A plugin that fails to load half-way no longer has its library unmapped
  under it.
- ODS import clamps `number-columns-repeated` / `number-rows-repeated`.
- `file_read` reads only the part it returns and refuses non-regular files.
- Updates: a long job keeps the end of its log (where the error is).
- Craft MCP: writes to a CLI are bounded, and `tools/list` paging is capped.
- Child processes started to stop TTS and to start Ollama are reaped.

## [0.2.8] - 2026-11-16

### Added

- Impress 0.1.2: what you see is what the .odp holds. The stage, the
  thumbnails and the show now draw each slide from the same description the
  .odp writer uses (`odp_spec.rs`): the same boxes on the 16:9 page, fonts,
  sizes, line heights, colours, accent rules and backgrounds, so a deck
  opened in LibreOffice looks like it did in the editor. Text that does not
  fit its box shrinks, and the file gets the same size. The .odp itself is
  more complete: `styles.xml` with the page size and master page, background
  gradients as page fills, bullets as real lists in the theme's colour,
  speaker notes, and bodies with several lines. Editing works as before. The
  approach (one fixed page geometry for editing and export, shrink on
  overflow) follows DeckCraft (MIT/Apache).

- Settings has a **Mouse & touchpad** section: tap to click, natural
  scrolling, pointer speed, disable while typing, secondary click (two
  fingers or corner) and scrolling (two fingers or edge) for touchpads;
  speed, acceleration, natural scrolling and left-handed buttons for mice.
  The options are the libinput driver's, set on the X server directly
  (`/api/pointer`), remembered in `~/.config/liteaura/pointer.json` and
  applied again when a mouse is plugged in or the session starts.
- Files 0.1.1: USB sticks, SD cards and external disks appear under the
  places, with an eject button. A drive is opened as soon as it is plugged
  in (it can be turned off in the window menu) and a notification offers to
  show it; a drive that is not mounted opens when picked. Moving files
  between the home and a drive works, and deleting on a drive asks first and
  is permanent, since a drive has no Trash. Mounting uses udisks2, which the
  package now recommends; without it, drives that are already mounted can
  still be browsed.

- Plugins can be **hybrid** (`kind = "hybrid"` in `plugin.toml`): a native
  plugin with tools and routes whose window is its own framed web page, served
  like a Craft web app. This is what lets a game made with Godot run in a
  LiteAura window while its rules and the assistant's tools live in Rust.
- Oorbit 0.2.0, a slow planet game you can play: found a planet in one of
  four climates, then watch its people grow through the Stone, Agricultural
  and Bronze ages in real time. Choose what to study, build on its 32 tiles
  (each building has its own little model), decide where people work, and
  answer the events that come up. The Chronicle tells what happened while
  you were away. The planet is drawn as low-poly 3D in soft pixel art, under
  a starry indigo night or a lavender dusk, and the window works on a phone.
  In English and Italian.
- Oorbit 0.3.0: the first visit is lively. New settlers arrive with some
  knowledge and work up to nine times faster in their first hours, so the
  first discovery comes after ten minutes and the first buildings within the
  hour; the first three eras now take about two weeks instead of three. In
  the window, resources keep counting up, construction and research count
  down, the planet refreshes the moment something finishes, and little
  people walk around the inhabited tiles.

- Oorbit 0.4.0: planets have 72 tiles (12 pentagons and 60 hexagons) and
  look rounder; a planet saved with 32 tiles keeps everything it had and
  gains new land. Zoom in with the mouse wheel, a trackpad pinch or two
  fingers: up close the picture gets sharper, down to single pixels. The
  Society panel can start the planet over (two presses).

- Oorbit 0.5.0: all ten eras. After the Bronze Age come the Classical
  Age, the Middle Ages, the Renaissance, the Industrial and Electric Ages,
  the Neon Age (megatowers, neon strips, rogue AIs) and the Orbital Age,
  which ends with the orbital station. Each era brings its discoveries,
  buildings with their own little models, events and colours, and a full
  planet takes about two months. Old buildings can be demolished to make
  room.
- Oorbit's neighbours: three planets with their own personality (generous,
  trader, prankster) send gifts, ideas, visitors, pranks, trade offers and
  messages, and answer the ships you send from the dock. Ships cross the sky
  as what their era sails with, from seeds on the wind to rockets, and get
  faster and bigger with every era.
- Oorbit test tools (temporary): a fast-forward panel moves your planet's
  clock on by an hour, six hours, a day or three days.
- Oorbit 0.6.0: a new planet of 642 cells with continents, seas and beaches.
  Biomes fade into each other instead of meeting at a hard line, mountains
  are part of the ground, and trees, rocks and buildings stand on the land
  where they are (no more floating peaks). Zoom goes down to the surface,
  where the camera tilts to the horizon, and a double click flies over a
  cell. The village grows outward from its home: new buildings go next to
  the old ones. Planets from earlier versions are reborn on the new land and
  keep their era, discoveries, people, stock and buildings.
- Oorbit 0.6.1: an active game. Point at a forest, a hill, a meadow or the
  sea by the shore and a crew goes to work there; crews walk back to the
  village with their load ("+3 wood"), cells thin out while they are worked
  and grow back at rest, and buildings rise from their footing while
  builders work on them. The work sliders are gone: whoever has no crew
  thinks and makes culture. While you play, an hour of the planet lasts a
  minute; while you are away, the planet runs at half speed.
- Oorbit 0.7.5: weather and feelings. Buildings no longer stand on a
  platform: each one sits on the slope of the ground under it. Clouds drift
  around the planet in the far view, form and melt away, and never stick
  out of its outline. A storm is now a dark thunderhead of stippled
  particles that rolls in towards a colony, churns over it with rain and
  lightning, thunder rumbling a moment later, and moves on once the event is
  answered; rain and gusts are heard while it is in view. People on screen
  show what they feel with a coloured dot over their heads: the planet's
  mood, fear under the storm, and their opinion of the player's choices.
  Ships between the planets show only in the far view.
- Oorbit 0.7.4: little things alive. Hunters chase a deer across their
  cell (arrows fly, muskets smoke, a spear is thrown), it falls and they
  carry it home; wild animals run off when people come close. Fishers
  stand at the water's edge with a line and a float, and fish jump with a
  splash; boats at sea do the same. Woodcutters and quarrymen swing at a
  tree or a rock and chips fly (leaves fall too), gatherers stoop over the
  bushes. Birds are smaller and finer (body, head, beak, beating wings):
  flocks of songbirds fly from wood to wood and settle on the treetops,
  gulls rest on the water by the coast, and both take off when people come
  near. Smoke rises from hearths and chimneys. New sounds: an axe, a
  splash, wings.
- Oorbit 0.7.3: Laura and a livelier planet. Laura, the chronicler, tells
  in a few lines what happened lately, written by the assistant's AI in the
  voice you pick (historian, village gossip, grumpy grandpa, scientist) at
  the top of the Chronicle; the game never waits for her, and with the AI
  switched off the Chronicle reads as before. Wild animals roam the free
  land (deer and boars in the woods, goats on the mountains, foxes on the
  ice, camels in the desert) and flocks of birds circle over the forests.
  Hunters carry spears, then bows, then muskets; gatherers baskets, fishers
  rods on the beach and nets at sea, woodcutters axes and quarrymen picks.
  Events that happen somewhere show what they are: a storm cloud with rain,
  lightning, a burning sun, a traders' cart, an explorers' boat, a falling
  meteor; the event dialog can be closed to answer later from the cell.
  Goals and Research open with what the next era takes, step by step
  (each discovery, the monument and what it still lacks), and every goal
  says how to reach it. The closest zoom keeps a few more pixels. Fixed
  the stray streaks across the sky: the window no longer resizes its
  crowds of little models on every refresh (WebGL drew leftovers).
- Oorbit 0.7.2: sound and richer models. The planet has sound: the hum of
  space from afar, and coming down to the ground the sea, birds over the
  forests, voices over the towns and crickets on the meadows, mixed by what
  the camera looks at; effects for taps, building, hammers on the sites,
  discoveries, the new era, finds and boats fade with their distance from
  the middle of the view and are silent on the far side. A button on the
  left mutes it, and the window remembers. The sounds are synthesized by a
  script (`plugins/oorbit/scripts/synth-sounds.py`). Trees have trunks
  (conifers, broadleaves, palms by the sea), houses gable roofs, doors and
  lit windows, the first eras' buildings more detail (round huts, a fire
  pit with logs, trilithons, fenced fields and pastures with sheep, mine
  frames), people have heads, carts wheels, and boats a hull and a sail;
  fishing crews go out in a boat.
- Oorbit 0.7.1: more to do while playing. Things turn up on the land for a
  few hours (berries, lost goats, a crate washed ashore, a meteorite, wild
  horses, a wreck, old ruins): tap one and the people bring it home at
  once; a marker on the edge of the window points at the ones on the far
  side. Some events happen on a cell (lightning in a forest, a storm on the
  coast, traders on the plains) and the camera flies there. Help a building
  site and the thinkers finish it in half the time, at the cost of a pause
  in research. A new Goals panel always has three small goals with a
  reward. Sea routes are now a boat between two cities on the shore; the
  jetty is gone.
- Oorbit 0.7.0: the land runs out and the first session moves. Stone,
  clay and ores come out of deposits that end for good (a worked-out quarry
  shows as a pit), forests thin as they are cut and take days to grow back
  (plant trees to speed them up), and meadows and fish rest before they
  give again. Crews take at most three quarters of the workers, so someone
  always thinks; the window shows what one more crew costs in knowledge. A
  crew whose cell is built on moves to the nearest cell like it. Watching
  the planet now counts as playing, so it never slows down for idleness
  while you are there, and a first session reaches the Agricultural Age in
  about twenty minutes.
- Oorbit 0.6.2: cities. From the Agricultural Age a colony founds a new
  city on free land five cells or more from the others, and new buildings
  go up within four cells of a city. Link a colony to the capital with a
  road over land (laid cell by cell, carts travel on it) or, with a jetty in
  both cities, a sea route that boats sail. A colony with no way to the
  capital works at 60%; every linked colony adds 5% to knowledge and
  culture. Every city carries its name and its banner. Also fixed a dark
  streak across the sky, a villager drawn far off the planet.

### Changed

- Oorbit draws far less: one mesh for all the planet's props instead of
  hundreds of small ones, the palette pass at the low resolution only, at
  most 30 frames a second, almost nothing (and no refreshes) while its window
  is off screen.
- Web apps can ship precompressed files: the core sends `file.gz` or
  `file.br` to browsers that accept them. Oorbit's 40 MB game engine now
  downloads as about 10 MB.
- Oorbit's simulation (`crates/oorbit-sim`): the rules of the first three
  eras (Stone, Agricultural, Bronze) with people, mood, seasons, discoveries,
  buildings, monuments, events and named notable people. A planet left alone
  overnight catches up exactly as if the computer had stayed on, slows down
  when nobody plays, and never loses what it built. It is not in the window
  yet.

## [0.2.7] - 2026-11-12

### Fixed

- PhotoCraft 0.23.1 from the Craft store stayed on "Loading" and asked to
  reload: its web build imports a file from a folder where the release
  does not ship it. The store now fills such gaps when it installs an app,
  so the app starts.

## [0.2.6] - 2026-11-12

### Added

- Capture 0.1.5: the assistant can give a video a voice. It writes the lines
  and the local voices read them: one narrator, or a podcast or dialogue
  with two or three characters, each with their own voice (Supertonic, or
  Qwen3-TTS when installed). The lines land on the voice track and the
  assistant gets each line's time, so captions and graphics follow the
  voice. A video can now be made of voice and graphics alone.
- Capture graphics can use three.js for 3D (a solar system, a product
  turntable, a molecule): the library ships with the plugin, and WebGL
  renders in software when exporting, with no GPU needed.

### Changed

- The assistant's guide for Capture graphics no longer steers towards
  slide-like presentations: any form a browser can draw is open, from
  kinetic type and charts to canvas, shaders and full-screen 3D scenes.

### Fixed

- A window moved to another workspace was missing when the desktop switched
  there: the switch animation slid it out with the old workspace and hid it,
  until a click on its dock icon. It now slides in with its new workspace.
- The traveler map showed "API KEY REQUIRED" on every tile: CARTO basemaps
  now need a key. The map draws OpenStreetMap's own tiles, which need none;
  the dark theme is the same map with its lightness inverted. The server
  fetches the tiles (`/api/map/tiles/:z/:x/:y`) and keeps them in
  `~/.cache/shiny/map-tiles` for two weeks, as OSM's tile usage policy
  asks: loaded straight from the page, OSM blocked them ("Access blocked").
- Capture exports with a long or heavy graphic failed with "render timed
  out": the time limit now grows with the number of frames.
- The export progress stayed at 0 % while graphics rendered, which is most
  of the time for a 3D scene; it now moves with every frame.
- Exported graphics sometimes repeated a frame (a stutter), and single
  frames (thumbnails) could show the graphic at the wrong time.
- The assistant's voice and export requests worked only with the exact
  parameter names; the usual variations are accepted now.

## [0.2.5] - 2026-11-09

### Added

- Capture, a new plugin for screen recording, live streaming and video
  editing with the assistant:
  - Record the whole screen, a region (free, 16:9, 9:16 or 1:1) or one
    window, which is followed when it moves or is resized. A webcam bubble
    floats above every window; drag it anywhere, resize it, and shape it
    from square to circle, mirrored, with an accent border. The microphone
    and the desktop sound are kept on separate tracks, with level meters.
    Pause, markers, and a recording chip in the top bar that stays visible
    with the window closed. Notifications wait until the recording ends, so
    they never end up in a video.
  - Go live on YouTube, Twitch, Kick, Facebook or any RTMP server, several
    at once from one encode; a platform that drops reconnects on its own
    without stopping the others or the recording. Only the stream key is
    needed, and it is stored sealed.
  - Light on the machine: only the parts of the screen that changed are
    grabbed and converted (AVX2), unchanged frames are not encoded at all,
    and the GPU encodes. An idle 1080p recording costs about 1% of one core.
  - An editor for any video, sound or picture: a timeline with thumbnails
    and waveforms, split, trim, speed, fades, placement and rounded corners,
    captions, cutting by selecting lines of the transcript, export to
    1080p, 720p, 4K, vertical 9:16, square or GIF.
  - The assistant edits with the model chosen in Settings: proposals you
    accept, reject or refine, or "Edit everything" with a goal and
    guidelines. Its graphics are free HTML (titles, animated explainers,
    presentations) that keep one style from graphic to graphic until you ask
    for something different. Recording or going live is never started by
    the assistant without your confirmation.
- Shared UI: a timeline, time scales, a waveform and a level meter in
  `web/ui`, extracted from Studio; Studio's meters, waveforms and pinch zoom
  now use them.
- Shared crates `shiny-vault` (sealing, used by Browser and Capture) and
  `shiny-dsp` (loudness and waveform peaks, used by Studio and Capture).
- Whisper sidecar: `POST /stt/transcribe` returns word timings for a block of
  audio (Capture's editor transcribes recordings with it).
- Notifications have a quiet mode (`setQuiet` in `web/ui`): banners are
  held while something records the screen and shown afterwards.
- A plugin page served with a `sandbox` Content-Security-Policy keeps its own
  policy and can be framed by the app (an opaque origin with no access to the
  app); every other response still gets the app's policy.

### Fixed

- Capture 0.1.1: the preview is no longer empty before recording. It shows
  the screen, the chosen window or the region live, twice a second, so you
  see what will be recorded before pressing Record. The placeholder icon no
  longer covers the picture, and on a phone the preview keeps a 16:10 shape.
- Capture 0.1.2, tested end to end on a recorded window:
  - The editor's Export menu and clip menu, and the recording chip's menu in
    the top bar (Pause, Add marker, Stop), opened invisibly and could not be
    used. They now appear.
  - Undo in the editor did nothing after the first change, and pressing it
    again redid the change. It now goes back one change at a time.
  - Exports at 1080p, 720p and 4K cropped a recording whose shape is not
    16:9 (most windows), cutting its edges and the captions at the bottom.
    They now show the whole picture with bars; Vertical and Square still
    fill the frame.
  - The assistant's Capture guide now names every Capture tool (status,
    recordings, projects, import, transcription, proposals, export), so the
    skills check passes again.
- Capture 0.1.3, tested as a YouTuber would: a recorded tutorial with a
  Supertonic voice-over, transcribed by Whisper and edited by the assistant
  (DeepSeek):
  - Transcripts no longer repeat a word that falls on the edge between two
    30-second blocks ("trasporti" followed by "Sporti").
  - Cuts no longer leave an empty 40 ms clip that flashes a frame.
  - The assistant keeps its graphics clear of the captions and moves or
    fixes a graphic in place instead of adding a second copy.
- Capture 0.1.4: the preview stayed empty and nothing could be recorded on
  the installed system. The server runs as a systemd user service without
  `DISPLAY`, so Capture found no screen; it now finds the local X display
  itself (`/tmp/.X11-unix`), and the session script hands `DISPLAY` and
  `XAUTHORITY` to the user services before starting the server.
- Calc 0.1.2: typing on a selected cell kept only the second key onwards
  ("Voce" became "oce", "=SUM(...)" lost its "="). The first key now stays.
- The assistant no longer crashes its turn ("That one slipped") when a
  model's reply has a character like "€", an accented letter or an emoji
  right after a "<", as generated HTML often does.

## [0.2.4] - 2026-11-08

### Changed

- New defaults: the accent is black on the light theme (Dusk) and white on
  the dark one (Ink), with the matching monochrome gradient, instead of
  orange, and both themes open on the Lattice wallpaper. Colours anyone
  already picked stay as they are. The Dusk wallpaper is gone; a desktop
  that used it shows Lattice.

### Fixed

- Live session: changing the interface scale in Settings no longer fails with
  "Permission denied". The boot scripts that prepare the live account created
  `~/.config` and `~/.local` as root, so nothing in the account could write
  its settings there.
- T2 Macs: the Wi-Fi and Bluetooth firmware found in macOS is now installed.
  The renaming step used a command of get-apple-firmware that only exists on
  macOS, so the firmware was found but never put in place.

## [0.2.3] - 2026-11-08

### Changed

- T2 Macs: the live image and installed systems get the T2 kernel and the
  T2 userspace from the T2 repository, which installed T2 Macs keep, so
  `apt upgrade` brings new T2 kernels. Every machine set up by the
  installer boots the newest installed kernel, with no menu and no wait
  (`liteaura-update-boot`, run by the kernel hooks after each update).
- T2 Macs: Wi-Fi and Bluetooth firmware is read at boot from the Mac's own
  macOS (read-only), or from a copy on its EFI partition, and the installer
  carries it to the installed system, so erasing macOS keeps Wi-Fi working.
  The installer says whether it was found; without macOS, `get-apple-firmware`
  can fetch it later. Installer 0.1.2.

## [0.2.2] - 2026-11-08

### Fixed

- Voice: the small "Thinking…" bubble above the voice bar is gone. The
  voice bar's dots already draw every step, and the text chat shows the step
  in its own pending bubble. The empty pill a voice turn still left above the bar
  is gone too.
- Text chat: the thinking, chats and close buttons and the message field
  have an almost solid plate with a blur, so the conversation scrolling
  under them no longer shows through and blurs their labels.
- Appearance: the White accent picked on Ink no longer turns orange on Dusk.
  White cannot be read on a light canvas, so the light theme replaced it with
  its own orange default whatever colour had been chosen. A neutral accent
  now becomes the other theme's neutral (White on Ink, Ink on Dusk), and the
  stored choice comes back when you switch again.
- Browser 0.2.3: the start page's news no longer repeats itself or keeps you
  waiting. One article came back once per topic (the topics were searched
  separately and never compared) and the topics themselves were words of that
  same article's address, so the shelf was one story from every outlet. Now a
  story appears once (same address, or the same headline in other words), each
  publisher gets at most two cards, each page of the history counts once, and
  topics drawn from the same pages count as one; code hosting and AI-chat
  addresses are no longer topics. The shelf shows what arrived within 2.5 s and
  the rest fills in for the next visit, and news past ten minutes old is shown
  at once while it refreshes in the background.
- Plugins: an updated plugin now really runs its new code without a server
  restart. The reload reopened the library from the same path, and Linux
  handed back the copy already loaded, so the old code kept running while the
  server reported the new version.
- Plugins: a plugin's routes no longer wait for each other. Every request to a
  plugin ran one after another on its worker, so a slow one (a news search
  waiting on the network) held up the rest, down to saving a bookmark. They now
  run concurrently, still on the plugin's single thread.
- After login, the top-bar menus (power, battery, Wi-Fi), the browser's
  suggestions and the Craft apps took up to a minute to load. Chromium opens at
  most six connections to the shell's server, and each live feed held one for
  good: one per top-bar icon plus one per open Craft app, which filled them all,
  so every other request waited in line. All the live feeds now share a single
  connection (`GET /api/events`), leaving the rest free.
- Login is lighter. The speech engines (Supertonic, faster-whisper) still
  start with the server, in parallel with the desktop, but at a low CPU and
  I/O priority, so building the desktop gets the machine first. The session
  script no longer starts a second copy of them at full priority (which also
  ignored the AI switch). The session log now records when the desktop is shown
  and when voice is ready.
- Browser: a link or bookmark opened from a new tab's start page now opens
  in that tab, instead of in another new tab beside it.
- Browser: saving a bookmark now says whether it worked, and a failure is
  written to the session log with its reason.
- Browser: history was no longer saved and the home page had no news. The
  plugin wrote visits into its renamed history table, but the development
  install had copied the library without the migration that creates it. The
  plugin now creates the table itself when it is missing and moves the old
  history into it, and `scripts/install-plugin-dev.sh` copies migrations too.
- Browser: a page no longer goes blank while a menu is open over it (the
  Browser's own menus or a top-bar menu such as the battery one). The shell
  keeps the last masks that cut menus out of the page, and once it held more
  than 24 it evicted one at random, often the mask just made for the open menu.
  It now always drops the oldest.
- Browser: pages no longer get Chromium's automatic dark mode, which inverted
  their colours. They are told the system theme instead, Ink as dark and Dusk
  as light, through `prefers-color-scheme`: a site with its own dark style uses
  it and every other site looks as its author made it. Chromium reads this only
  when it starts, so after a theme switch pages follow from the next start of
  the shell.

### Changed

- Installer 0.1.1: the wording is plain and calm in every language, since
  the installer can erase a disk. Playful titles ("Make yourself at home.",
  "Ready for the one-way step.") now say what each step is, and leftover
  development text that made the real install look like a simulation is
  gone ("destructive engine not wired", "UI preview"). The install on the
  live ISO is real; a test mode exists only when the installer service is
  started with `--dry-run`, and it is called "Test mode". Typing the disk
  serial is no longer required: ticking the confirmation is enough, and the
  installer service still checks the disk's model, serial and size against
  a fresh probe before writing.
- Closing the text chat no longer stops the assistant. The answer carries
  on behind the closed panel with the voice bar's dots showing the work, and
  reopening the chat shows it where it stands, still streaming. Stop (or
  Escape while the chat is open) still abandons it. If the answer needs you
  to allow a command meanwhile, the chat stays closed: a notification offers
  to open it and the voice bar's ring breathes slowly until you answer.
- Windows no longer get an accent-coloured border when active. A coloured
  frame now means focus mode only (the palette frame of the eye button); the
  active window shows by its title and by stacking.
- Focus mode has a new entrance: a glowing comet laps the window from the
  bottom-left corner, the palette frame settles in behind it, and an accent
  bloom around the window settles into a soft glow that stays while the
  window is in focus.
- Focus mode and bring to front are no longer translated alike. In Italian
  the focus mode is now "focus" ("Metti il plugin in focus"), and every
  other language was checked: focus mode, bring to front and activating the
  next window each have their own wording. The English status of the AI
  raising a window now says "Bringing the window to front…".
- Kinetic motion no longer draws a line under the focused window's title;
  the focused title stays at full strength and the others dim.
- The Sound, Wi-Fi and Bluetooth menus now look like the Battery menu. Each
  opens with its state as one big value (the volume, the Wi-Fi signal, the
  connected device's battery) with the glyph and the switch at its right and the
  details in small capitals under it. The footers are gone: Scan and Test
  sound are icon buttons at the end of the section they act on, and the
  network in use is no longer listed twice (its row carries Disconnect and
  Forget).
- The top bar is now called the dock everywhere, since it can sit on any
  screen edge.
- The power menu (lock, sleep, restart, power off) is titled Session instead
  of Power, which read as electricity in Italian ("Alimentazione") and other
  languages.
- Browser 0.2.2: the address bar completes what you type. Typing `you` fills
  in `youtube.com` (Enter goes there, the next letter replaces it), and a short
  list under the bar offers matching bookmarks, visited pages and past
  searches, with arrow keys, Enter and Escape. New route
  `GET /api/browser/suggest`.
- The shell's file dialog (Open… in the web apps, the wallpaper and plugin
  upload pickers) is redrawn. Names no longer run into the next row: they wrap
  to two lines and end with an ellipsis, and the grid no longer depends on the
  Files window's styles. A path bar with a breadcrumb replaces the bare path,
  folders come first, videos show a still, the footer names the picked file,
  and the selection wears an accent ring with a check. On a phone the dialog
  is a bottom sheet with icon buttons; on the wearable face it fills the round
  screen with two columns and round actions instead of collapsing to a broken
  strip.
- Files quick look: the file keeps no frame or background but now has rounded
  corners (images, video, PDF pages, slides). The video player is new: a
  floating glass control pill with an accent play disc, a filled seek track, a
  volume level that slides out of the speaker, a full-screen toggle (also on
  double-click) and a big play button while paused, in place of the accent
  gradient bar over a black box.
- Debug builds are much smaller: the workspace keeps only file and line
  tables (backtraces still show `file:line`) and dependencies carry no debug
  info. `target/debug` had grown past 200 GB with full debug info on every
  copy. For a debugger session, build with `CARGO_PROFILE_DEV_DEBUG=true`.
  The getting-started guide also shows how to prune old build artifacts with
  `cargo-sweep`.

## [0.2.1] - 2026-11-07

### Added

- The README's tour video covers all three faces of LiteAura: the desktop
  (the assistant writing a document and a budget, the three window layouts,
  the overview, the themes), the phone and the wearable face. The recording
  scripts are in `scripts/readme-tour/`.

- A wearable face, for a watch but available on any screen (Settings →
  Desktop → Wearable): your wallpaper under the assistant's dots, now spread
  over the whole screen — semi-transparent, fading out in a circle, moving
  with the effect you chose — and a large clock with the date and the weather.
  No window ever opens: plugins work in the background and the assistant
  answers by voice, always listening for its name. One button changes the
  wallpaper, the AI model, the theme and the animation, or turns the face off.

- The voice bar is now a grid of dots that fills it edge to edge and moves
  with the assistant: with the voice while it listens and speaks, with the
  tools while it works. Settings → Appearance → "Voice bar effect" picks
  how: Glyph (the default — a dot-matrix display where the voice scrolls by
  and each tool draws its own little mark), Equaliser, Ripple or Fireflies,
  with a live preview beside the choice. "Dots react to" picks Voice, Tools
  or Both. "Voice bar style" keeps the top bar's plate by default (the dots
  in the theme's text) and gains Dark (light dots) and Light (dark dots),
  whatever the theme; "Voice bar colour" shows with the Accent style, for
  the accent or every accent at once.

- On a phone every window now reads like a phone app. A window's panes — a
  list and what it opens, a detail and its editor — come one at a time: the
  detail slides in over the list and a round back arrow, Escape, Android's
  Back or a swipe in from the left edge brings the list back. An action is
  an icon: buttons that carried words show their icon alone, round and
  finger-sized, and the few that have no icon are small; the OK and Cancel
  of every dialog are two round icons. The window's title bar is gone on a
  phone — the screen belongs to the app — and its Close and Focus buttons
  moved to the window switcher's cards, round on a plate, next to the
  app's icon. Back now closes what is open on top (a pane, a sheet, a
  dialog, the switcher) before it leaves the window. Windows may add a
  bottom row of icon actions for the thumb (compose, new, upload).
  All of it comes from the shared UI library (`paneStack`, `actionBar`,
  the back registry and the phone button policy), so every window and
  plugin gets the same behaviour; Plugins and Chats were the first to move
  onto it.

- Around the phone's apps: the home screen's icons wear a badge for what
  waits inside (unread mail, updates to install); a list pulled down past
  its top reloads (Plugins first); the window, the bottom bar and the chat's
  composer lift above the soft keyboard where the browser does not resize
  the page for it; and Settings → Appearance → "Window titles on a phone"
  puts the title bars back for whoever wants them.

- Calendar on a phone: the month fills the window and a day opens as its own
  pane over it, with Back returning to the month; wide windows keep the month
  and the day's events in one column. Today, New event, Edit, Cancel and Save
  are icons, and a bottom action bar puts New event under the thumb. The old
  rule that squeezed the day's events to a third of the window is gone.

- Files reads like a phone app: the toolbar is the window bar, the places
  become a strip above the folder when the window is narrow, and the bottom
  row carries New folder and Upload. One tap opens a file on a touchscreen, a
  long press opens its menu, and Select lets you tick several files before
  acting on them. The share dialogs' buttons are icons on a phone, and the
  quick look's arrows no longer need a mouse.

- Updates on a phone: every action is its icon, with the number of pending
  updates as a badge on the install button, and the package versions sit
  under each name instead of being squeezed beside it. Details opens the
  update log as its own page with a Back button; in a wide window the log is
  a column beside the list, and the same button hides it again.

- Settings reads like a phone app: the list of sections is the first
  screen, a section slides in over it with a Back arrow and its name in a
  slim bar, and the "At a glance" summary opens from an info button there.
  Every action in Settings is an icon on a phone; the profile name and photo
  now save as soon as they change, so the Save button is gone. The layout
  switch (Tiling, Columns, Windows) shows icons.

- Mail on a phone works one pane at a time: the folders sit in a strip
  across the top, the message list is the floor and an open message slides
  in over it, closing with Back, Escape or a swipe from the edge. Every
  button in the window, the composer and the account manager is an icon on
  a phone, and a Compose button sits along the bottom within thumb's reach.

- YouTube reads like a phone app: the search pill, Home and Refresh share
  one row with the window controls, and on a phone or in a narrow window
  playing a video slides the player in over the grid, with Back, Escape or
  a swipe from the edge returning to the results. The "Up next" row follows
  the player there, and the old text Back pill is now an icon.

- Word reads like a phone app. On a phone the formatting tools live in a
  bottom sheet behind one button in the bar, so the window keeps a single
  toolbar row; a tap on a tool applies it to what you had selected and tucks
  the sheet away. The outline slides in over the page from a list button in
  narrow windows and on phones, with Back to return, and picking a heading
  jumps to it. Every action in the bar and the Design dialog is an icon on a
  phone.

- Installer: on a phone or in a narrow window the installation summary is a
  pane that slides over the current step from an info button in the footer
  and closes with Back or Escape; the step rail becomes a strip above the
  step. The footer's Back, Next, Re-check, Install and Cancel are icons on a
  phone. Dragging a partition edge with a finger shows its size while pressed
  and for a moment after letting go; the remove button no longer pokes out
  of a sliver-thin partition.

- Calculator: the history is now a pane that slides in over the keypad in a
  narrow window or on a phone, with a Back arrow and the clear action in its
  head; a wide window keeps it under the keypad, or beside it when there is
  room. Tapping an entry brings its result back and returns to the keypad.
  On a phone the keys grow to fill the window like a phone calculator.

- On a phone or in a narrow window the PDF window reads like a phone app:
  the page fills the window with the thumbnails in a strip above it, and the
  comments slide in over the page from the Comments button in the bar, with
  Back, Escape or an edge swipe closing them. Every action in the bar, the
  mode strip, the selection bar, the comment cards and the dialogs is an
  icon on a phone. On a touch screen each thumbnail keeps its page-actions
  button, and the page menu offers Move earlier / Move later so pages can be
  reordered without dragging.

- Impress reads like a phone app: the slide strip becomes a row of
  thumbnails above the stage, and the slide settings (layout, transition,
  bullets, notes, slide actions) slide in as a pane from a properties
  button in the window bar, closing with Back or Escape. New, Present and
  Add slide are icons, and a phone gets an Add slide button at the thumb.
  Wide windows keep the inspector under the stage.

- Browser on a phone: one header row — the address bar is the window bar,
  with back, reload, the open-tab count and the menu — and the tab switcher,
  history, bookmarks, downloads, passwords and import open as full screens
  over the page with a Back button, closed by Escape or the phone's Back.
  Every panel action is an icon with its label, the icon alone on a phone;
  the start page's Refresh draws the theme's glyph. Desktop windows keep
  their tab strip and popovers.

- Calc reads like a phone app: the New action and the empty state's New
  spreadsheet / Import CSV / Import .ods are icons (the empty state names
  them in captions underneath), and the grid can be zoomed — pinch with two
  fingers, Ctrl+scroll, or the bar's zoom tools. On a touchscreen a second
  tap on the selected cell edits it in place and a long press opens the
  cell's menu with Edit cell and Clear cell. The in-cell editor, which never
  appeared, shows again.

- On a phone the Image editor gives the picture the whole screen: looks and
  adjustments open as a bottom sheet from two icons in the window bar, with
  a switch between them. Every one-click action has an icon, and the canvas
  now understands a two-finger pinch and a double-tap to zoom.

- Studio reads like a phone app: in a narrow window or on a phone the
  arranger is the floor and the detail panel, the browser and the AI panel
  slide in over it one at a time, with Back, Escape and the edge swipe
  closing them. The editor's actions are icons on a phone, the hint row is
  gone there, and a long press on a clip, a track or a note opens the same
  menu as a right-click — tapping a clip opens its editor.

- The machine's login screen wears the look each account picked in Settings
  — theme, accent, gradient and motion style — instead of the default light
  theme and orange accent. Each session publishes its account's look when it
  starts and whenever it changes, to `/var/lib/shiny/looks` (the greeter is
  another account and cannot read Settings); the login screen opens in the
  look of the account used last and changes with the account pointed at.
  Only colours, a theme name and a motion style are published, and the
  greeter takes a file only from the account it names. The login screen's
  launcher starts the renamed `liteaura` shell too.

- Import from another browser, in the Browser's main menu. History and
  bookmarks come in one click from the browsers installed on the computer —
  Firefox, LibreWolf, Chrome, Chromium, Brave, Edge, Vivaldi, Opera, also as
  Snap or Flatpak — read from a copy of the profile, so a running Firefox is
  no obstacle. Passwords come from the CSV a browser or password manager
  exports (Firefox, Chrome, Edge, Brave, Safari, Bitwarden, KeePassXC,
  1Password, recognised by the header), bookmarks also from the HTML every
  browser exports. Importing again adds nothing twice; a login already saved
  is updated, not duplicated.

- The Browser's password manager works on its own, like a browser's: after
  a sign-in it offers to save the login ("Save", "Not now", "Never" for the
  site), or to update it when the password changed; on a login page it fills
  the site's saved login into empty fields (with the vault locked it offers
  to unlock, once per site); on a sign-up form it offers a strong generated
  password (20 characters, every class, no look-alike characters) and puts
  it in the password and its confirmation. "Save" with the vault locked
  opens the unlock prompt and then the editor, prefilled. Incognito tabs
  fill but never save. The editor has the same strong-password suggestion.

### Fixed

- Craft apps get live AI control. The assistant's tools for an open Craft
  app now act on the window you see — the document appears and changes in
  front of you — instead of always working on a hidden copy. The page looked
  for the app's control API once, when the frame loaded, but a Craft app
  defines it only after its WebAssembly has started (VectorCraft: about 3.7 s
  later), so live control never attached. The window now keeps looking for up
  to two minutes, and the next turn switches the app's server to the live
  channel (`web/js/webAppSurface.js`).

- In the Columns layout a long document no longer stretches its window
  taller than the screen, and in the Windows layout new windows open in a
  cascade instead of exactly on top of each other.
- Plugins open the same database as the server when its address carries
  options (`sqlite://…/shiny.db?mode=rwc`): they used to create an empty file
  named after the whole address, so Word, Calc and the rest found no tables.
- The wearable face's settings are a panel made for a round screen: round
  wallpaper swatches and rows that step to the next AI model, theme or
  animation on a tap, all inside the circle; a 12-hour clock keeps its AM/PM
  small so the time fits.

- The assistant no longer loses a plugin's tools halfway through a request.
  After its first step (a web search before writing the document) it worked
  without the tools' docs, so "write it in Word" became a string of made-up
  tool names until it went looking for Word's skill in the terminal. Every
  step now names each plugin's tools, and a plugin's full skill comes back as
  soon as the assistant activates it, opens its window or guesses one of its
  tool names wrong. A new test checks that every plugin's skill names all of
  its tools and only real ones.

- Every plugin's instructions for the assistant were checked against what
  its tools really do, and corrected where they differed: missing tools
  (Studio's presets, Files' whole tool list), parameters that do not exist
  (Word's margins, Files' "empty trash"), missing ones (Radio's genre, country
  and language, Calc's sheet size, Image's colourise and gamma) and the
  answers each tool gives back. A few tools now also do what their
  instructions promised: Image reads and edits the latest picture when none
  is named, Mail takes a single address as a plain string, and YouTube
  suggestions work from a video id alone. Two PDF shortcuts no longer
  collide with Word's and with each other (`replace_text`, `add_note`).

- Fixes found while checking the assistant's instructions against the tools:
  a PDF watermark goes only on the pages asked for; a spreadsheet created
  with a wrong cell name says so instead of coming out empty, and a sheet
  can be deleted by its title; rewriting a presentation with no slides is
  refused instead of emptying it; Word's document design takes margins
  again; MIDI effects after "humanize" in Studio play; a file the assistant
  put in the Trash can be restored with the name it was given; all-day
  events keep no stray times; an email with neither subject nor text is not
  sent, and a search without a folder also looks in folders never opened;
  on a vertical screen the assistant no longer claims to have switched or
  moved desktops; routes only take car, bike or foot; trip statistics show
  the real duration and the first and last position; and an update check
  served from the cache is no longer flagged as out of date.

- A right-click inside a Browser page opens the menu again (Back, Copy,
  Paste, "Fill password…" on a field): the shell was dropping the request
  before it reached the window. A site with several saved logins — common
  after importing passwords from another browser — no longer stays silent:
  the Browser says so once and "Fill password…" lets you pick the account.

- Browser pages no longer stay on screen after the app reloads (an update
  without restart, a crash recovery): a page left behind did not follow its
  window and did not close with it, because the new document knew nothing of
  the native views the old one opened. The shell now closes them when the app
  starts loading, and the app closes any it finds recorded from its previous
  load.
- A machine set up under the former name keeps its site logins: the session
  script moves the shell profile from `~/.local/share/shiny/peakd` to
  `~/.local/share/shiny/liteaura` before the shell starts (the shell's own
  migration only covered its XDG folders), once and never over an existing
  profile. A development machine still launching the `peakd` shell from an
  old `/usr/local/bin/shiny-session` showed blank pages in the Browser once
  its web code spoke the renamed protocol; re-run
  `scripts/install-linux-session.sh` (or install the rendered script) after
  the rename.
- A plugin directory with a leftover library next to the rebuilt one loaded
  the leftover: the loader only recognised `lib<name>.so`, never the
  `libshiny_<name>_plugin.so` every build produces, and fell back to the
  alphabetically first file. A development machine kept running an October
  Browser library this way. The built name now wins.

### Changed

- The live ISO installs LiteAura from its signed APT repository while it is
  built, with apt inside the image, instead of packing files from the working
  tree: the image carries exactly the published version with its dependencies
  resolved, and the live account is seeded by that same server. The live
  session still signs in on its own; the installed system uses LiteAura's
  login screen.

- The dots replace the voice bar's other animations: the glow that swelled
  with the audio and the "Tool status" setting (the state word, the step
  line or the tool's icon inside the bar) are gone. The step line stays in
  the bubble above the bar.

- The Browser's tabs look like the Terminal's — flat mono capitals, the
  active tab a pill, a tab's close on hover — because both windows now use
  one shared tab strip from the UI library (`tabStrip` and `tab` in
  `web/ui`), with the touch sizes in the shared responsive rules.

## [0.2.0] - 2026-11-06

### Fixed

- The assistant no longer runs the same action over and over. A model that
  did not register a result asked for one identical `calc_create` forty times
  in a turn and left forty spreadsheets; an exact repeat of the call that just
  succeeded is now not run again, the model is told it is done, and after
  three repeats the turn ends.
- "Show me Word" opens Word. `show_plugin` refused a plugin that was installed
  but not active this session (every plugin, after a sign-in without
  "Remember my workspace") and the model then answered "it is open" over the
  error; it now activates the plugin and the window opens.
- The assistant knows today's date: without it "November 20" became an event
  in 2024.
- When a plugin's tool succeeds but its window is closed, the model is told
  so, with the call that opens it, instead of claiming the result is on screen.
- The docs no longer suggest copying a rebuilt plugin library over the
  installed one: rewriting a loaded `.so` in place crashes the server
  (reproduced, exit 139 at shutdown). Libraries are replaced by writing a new
  file and renaming it, as `scripts/install-plugin-dev.sh` does.
- Calendar events accept the shapes models send: `summary`, `name` or
  `subject` for the title, and `start`/`end` as ISO date-times
  (`2026-11-20T08:15:00`); times with seconds are accepted too. Calc answers
  to `create_sheet`.
- Tool calls written as markup instead of JSON run instead of being printed in
  the chat. DeepSeek, over an OpenAI-compatible API, writes its calls as
  "DSML" tags (`<｜DSML｜invoke name="…">` with `<｜DSML｜parameter>`), other
  models as `<invoke>`/`<parameter>` or Qwen/Hermes
  `<tool_call>{"name", "arguments"}</tool_call>`: the call was shown as raw
  markup and the turn ended without doing anything. These forms are parsed
  like the JSON blocks, so the repeat guard covers them too, and any markup
  left in a reply, even malformed, is hidden.

### Changed

- README: LiteAura throughout (the core keeps its internal name `shiny`), the
  features as they are now — phone layout, lock screen, its own login screen,
  updates without a restart, the assistant Laura, 26 languages — and
  a tour of the assistant at work — asked in the chat, it writes a document,
  adds a calendar event and builds a spreadsheet, each in its window — then
  the layouts and the Ink theme (animated WebP, with an MP4), and screenshots
  of the tiling and free-window layouts and of the phone, in the Dusk and
  Ink themes (`docs/screenshots/`).

### Removed

- The transitional `peakd` package and the `peakd` APT suite. They existed
  for systems installed under the former name, and there are none: the
  repository now publishes only the `liteaura` suite, with `liteaura` and
  `liteaura-archive-keyring`, and `liteaura` no longer declares
  `Replaces`/`Breaks: peakd`. The shell still moves a development machine's
  `peakd` folders, variables and browser history on its first start.

## [0.1.9] - 2026-11-05

### Fixed

- The package depends on the QML modules the shell loads (QtQuick, its
  window and effects, QtWebEngine, QtWebChannel). Without them a clean
  install opened a black screen with a cursor: the shell exited at once with
  `module "QtWebEngine" … not found` and the login screen kept restarting it.
- An account's first session goes straight to the desktop. The per-user
  server now creates the account of the Linux user it runs as on its first
  start, so the kiosk's boot token has an account to sign into; before, a new
  account was asked for its password a second time by the app after the
  login screen.
- The APT repository no longer goes offline between releases. GitHub Pages
  was set to deploy from the `main` branch, so every push replaced the site
  (and `apt/` with it) until the next tag; it now deploys only from the
  release workflow. The requirement is in `docs/deployment/packages.md`.

## [0.1.8] - 2026-11-05

### Added

- The Debian package carries LiteAura's own login screen: the greeter, the
  PAM helper (`shiny-auth`), the per-account session and server, at system
  paths (`packaging/seat`). It is off after `apt install`, so a desktop keeps
  its login; `sudo liteaura-seat enable` puts it on the seat (disabling the
  display manager), and the installer does that on a new system instead of
  setting up LightDM autologin. The AI tier chosen in the installer is now
  the machine default in `/etc/default/liteaura`. LightDM is no longer
  recommended by the package. See `docs/deployment/packages.md`.

## [0.1.7] - 2026-11-05

### Added

- Updates take effect without a restart. The server fingerprints every
  plugin directory and loads again the ones whose code changed on disk —
  after a package upgrade, a Craft store install or a copied build — on
  `POST /api/plugins/rescan` and on its own every ten seconds
  (`src/plugins/digest.rs`, `application::plugin_watch`). When its own package
  was upgraded, the server swaps itself for the new binary in the same
  process, handing the listening socket over, once the assistant is idle
  (`POST /api/system/reexec`, `application::reexec`): the port never closes.
  The page follows (`web/js/liveUpdate.js`): it reads `/api/system/version`
  every twenty seconds and after any lost connection, reloads a changed
  plugin's window module (in place when the window can carry its state,
  `saveState()`/`restoreState()`), and reloads itself once when the core web
  tree changed, restoring every window — also with "Remember my workspace"
  off. The Updates window does all this after a successful upgrade and says
  what happened. The kiosk shell, the one piece that needs a relaunch, does it
  behind the next locked screen (exit code 44). See
  `docs/core/live-update.md`.

## [0.1.6] - 2026-11-05

### Added

- Lock screen, on the desktop and on a phone: the time set large, the date and
  the weather, in the theme, the accent and the motion language. It locks after
  an idle time, before a suspend, from the power menu's **Lock** and on
  `Super+L` / `Ctrl+Alt+L`; the desktop behind it is hidden (inert, invisible,
  the Browser's native page sent away). A phone swipes up to unlock, a desktop
  moves the mouse or presses a key; the account password is asked only when
  Settings → Account → Lock screen says so, checked without opening a new
  session (`/api/auth/verify-password`). The lock screen itself and the idle
  time — any amount of seconds or minutes, or never — are set there too
  (`web/js/lockScreen.js`).
- Craft store: new Craft apps join the store on their own. Once a day it
  reads the ArtCraft launcher's release feed and the `storytold` GitHub
  account, and adds every app whose release carries a web build; what it
  finds is remembered across restarts (`src/plugins/craft_discovery.rs`,
  `<plugins_dir>/.craft-store.json`). TextureCraft, MaterialCraft, Craft
  Anything and SolidCraft (community, Tangency Labs) are in the built-in
  catalog too.
- Craft store: each app's brand colour, publisher and community flag in the
  catalog, and its icon before it is installed
  (`GET /api/plugins/store/icon`).

### Changed

- The assistant's default name is **Laura**: "Hey, Laura" wakes it on a new
  account (`web/js/preferences.js`). A name chosen in Settings → Assistant
  stays as it is.
- The shell is now called **LiteAura** (the name PEAK'D! was taken): the
  crates (`crates/liteaura`, `liteaura-core`, `liteaura-mac`), the binary, the
  `LITEAURA_*` variables, the live-session scripts, the Debian packages and
  the APT suite, and every translation of the app name. An existing install
  keeps everything: `~/.config`, `~/.cache` and `~/.local/share` `peakd`
  folders and the web profile (cookies, site logins) move on the first start
  (`liteaura_core::legacy`), `PEAKD_*` variables still apply when the new name
  is unset, the Browser copies `peakd_history` into `liteaura_history`, and a
  transitional `peakd` package plus a `peakd` APT suite keep installed systems
  updating and starting.
- Words no longer break letter by letter in narrow places: a segmented
  control's segment is never narrower than its longest word (the row wraps
  between segments instead), labels and values use `overflow-wrap:
  break-word` rather than `anywhere`, the Settings summary's values keep
  their words, Mail's reader shows its actions as icons in a narrow column,
  and long radio station names hyphenate.
- Translations: every interface language now has every string of the shell
  and of the Files, Studio, Mail, PDF and Terminal windows.
- Sign-in screen: an editorial stage instead of the card — the time set very
  large with an accent colon, the date and the weather beside a numbered profile
  index in display type with arrow pills, and the password on a hairline with a
  round accent "go". It opens in the look of the last profile signed in on this
  device (accent, gradient, motion) and takes the look of the profile pointed
  at; it arrives, changes step, refuses a wrong password and leaves over the
  desktop in the chosen motion language (kinetic masks, fluid springs, depth
  blur and parallax). The lock screen is the same stage (`web/js/gate.js`,
  `web/css/gate.css`).
- Plugins window: rebuilt in the editorial language of Settings and the
  Installer — a numbered rail (Craft apps, Installed, Updates, Install
  activity), an index of apps in display type with arrow pills and the
  download filling each row's hairline, and a live manifest with the selected
  app as a 3D slab in its brand colour that tilts with the pointer and idles
  in the chosen motion language. Narrow windows and phones get the manifest as
  a sliding panel and the rail as a strip.

- Window overview: the windows are a grid of cards with a small title and a
  close button under each, instead of the strip or the cloud — no headline,
  no Prev / Next, no drift. The grid scrolls when the windows outnumber the
  screen (wheel or drag), and the cards travel in the motion language picked
  in Settings → Appearance → Motion: kinetic in a fast cascade, fluid on a
  spring, depth out of a blur (`web/js/overviewGrid.js`). Themes no longer
  pick an overview layout (`overview` in `theme.json` is gone).
- Phone: the top bar is flush with the top edge (no rounding, no gap under
  it) and carries no app icons; the control centre unfolds from it edge to
  edge.
- Phone: one bar at the bottom. The thin strip with its line is also the
  assistant, and the voice bar no longer shows on a phone: a tap goes home
  (or stops a listen), a press and hold opens the switcher, a swipe up opens
  the chat, a swipe up and hold listens. Dragging sideways moves the window
  with the finger while the next one comes in beside it, like the workspace
  carousel on a desktop; let go past half-way, or flick, to switch.
  The line takes the assistant's colour while it is busy.
- Phone: windows fill the screen from the status bar to the bottom bar.
- Browser on a phone or in a narrow window: the toolbar is one row (back,
  reload, the address, the menu) instead of the address over a scrolling row
  of buttons; forward, home, bookmark, passwords, ad blocking, downloads and
  incognito sit as a row of icons at the top of the browser menu. Its menus
  and panels open under the toolbar instead of over it.
- PDF on a phone or in a narrow window: the window bar folds into the shared
  More menu like the other windows (it overflowed, because its tools sit in
  clusters within clusters), and the Write view's formatting row folds the
  same way instead of wrapping onto several lines. `compactToolbar` reaches
  into boxes marked `data-fold`, folds plain buttons marked `data-foldable`,
  and takes a `fold` selector for rows of non-library buttons.
- Phone check of every window bar: the document title in a compact bar now
  gives way down to 40px, and controls that never folded can now fold
  whole into More (`data-foldable`) — the view switches of Word, PDF and
  Studio, Impress's theme, Word's font and size, Studio's tempo. Studio keeps
  Play on the bar and drops its clock, beat and save dot while compact. With
  a message open, Mail keeps Reply and Close on the bar and folds Forward and
  Delete. Updates' bar is tabs, so it scrolls like the other tab strips.

## [0.1.5] - 2026-11-03

### Added

- Phone shell: on a phone LiteAura reads like a mobile OS. The top bar is a
  status bar (time, weather, the apps, a control button); the host status chips
  and the bar actions live in a control centre sheet (`web/js/controlCenter.js`).
  Windows fill the screen one at a time; with none on screen the launcher grid
  is the home screen. The dock around the voice bar has no buttons: tap its
  handle for home, hold it for the window switcher; swipe up for home, swipe up
  and hold for the switcher, swipe sideways for the next/previous window; the
  browser's Back goes home (`web/js/phoneShell.js`, `web/css/mobile.css`).
- Phone preferences are a view: the bar on top, rail style, no scale or
  autohide, the voice bar alone at the bottom, the grid launcher
  (`effectiveImmersive()`, `effectiveLauncher()`); stored desktop choices are
  untouched and the matching Settings rows rest on a phone.
- Compact toolbars (`compactToolbar`, `web/ui/compact.js`): in a window up to
  700px or on a phone every window bar shows icon-only actions and folds what
  does not fit into one shared "More" menu — same elements, nothing lost, no
  sideways scrolling. Word's formatting row uses it too; Mail puts the open
  message's actions on the window bar.
- Terminal: a key row on phones — Esc, Tab, a sticky Ctrl, arrows, `- / | ~`.
- PWA manifest and `viewport-fit=cover` (safe areas on notched phones).
- Top bar size: Settings → Appearance → Top bar size scales the whole bar
  (80–160%) — pill, icons, type and spacing — with everything that docks to it
  following its footprint (`--hud-bar-scale`, `--hud-bar-extent`).

- Files: public share links. **Share link…** (right-click a file or folder)
  uploads it to a bundled Gokapi server with expiry, download limit and an
  optional password; **Shared links** lists, copies and revokes them. Settings →
  Remote → File sharing turns it on and publishes the links through Tailscale
  Funnel or a custom URL. Only Gokapi's download pages are public, through a
  share gate that answers 404 to everything else (`plugins/files/src/share/`).
- Packaging: the `.deb` bundles the unmodified Gokapi release binaries
  (pinned SHA-256s, `packaging/gokapi.sh`), with its license and NOTICE; the
  release publishes Gokapi's Corresponding Source next to the package
  (AGPL-3.0 §6(d)).
- LiteAura: browsed pages follow the interface scale, like the app view around
  them (Linux and macOS shells).

### Changed

- Remote settings: the Tailscale hints give the exact command to run
  (`sudo tailscale up --operator=$USER`).
- Word reflows the document to a phone-narrow window at 100% instead of
  shrinking an A4 page to 40%; rulers and page guides step aside there.
- Mail shows one pane at a time in a narrow window: the list, or the message.
- Files: the phone header keeps navigation on one row and the search under it.

### Fixed

- Settings and Plugins opened on a phone now come to the screen instead of
  staying behind the window already shown.
- Files: the grid/list icon no longer fills its whole button.

## [0.1.4] - 2026-11-02

### Added

- Launcher: the plugin launcher (three-finger swipe down) is rebuilt with four
  layouts — grid (every plugin as a big icon), sheet (a sheet from the top
  bar, plugins by category), command (a keyboard-first palette) and mosaic
  (recent files as tiles above every plugin). It searches plugins and files,
  and can show the running windows; style, recents and previews live under
  Settings → Appearance → Launcher (`web/js/launcher.js`,
  `css/launcher.css`).
- Files: a Recent place — the most recently modified files of the classic home
  folders (Desktop, Documents, …), hidden entries skipped and the walk bounded
  so a huge Downloads folder cannot stall it; the launcher's mosaic reads the
  same list (`files::fs_util::recent`).
- LiteAura gestures: two-finger pinch events (scale per step, recognised against
  a two-finger scroll) reach the web layer beside swipes
  (`crates/liteaura/src/gestures.rs`).
- "No slop": the AI can be switched off entirely
  (`src/services/ai_switch.rs`). Per user the `ai.enabled` preference, per
  machine a small state file the session script reads before the server
  starts; with it off chat and agent requests are refused, no speech sidecar
  starts and Ollama stays down. The voice bar opens the launcher instead, and
  a context menu offers "Turn on the AI…"; switching it back on in Settings →
  Assistant starts Ollama and lets the watchdog bring the voice sidecars up —
  no restart.
- `liteaura-ollama-start` starts the local Ollama server, and both callers use
  it: the login session (`liteaura-live-session`) and the server when the AI is
  switched back on.
- Installer: the AI tier is chosen at install — off ("No slop"), none ("Text
  only"), voice ("Voice pack"), local ("Local AI") — and written as
  `LITEAURA_AI_DEFAULT`; a fresh account inherits it. The disk timeline
  describes partitions as a person would ("Windows stays untouched" rather
  than "ntfs · /dev/nvme0n1p3") and names what is erased or kept at every
  outcome.
- Mail: attachments. Outgoing mail takes files by home-relative path (the
  assistant's `mail_send`) or as uploaded multipart fields (the compose's
  attach buttons); received attachments are read back and saved into the home
  (`mail_attachment`, `mail_attachment_save`); either path shares the same
  18 MB ceiling (`plugins/mail/src/attach.rs`).
- Plugin SDK: `read_upload_file` parses multipart bodies directly (multer) —
  axum's Multipart caps them at 2 MB. Calc, Impress, Word, PDF and Mail import
  through it; Calc's import ceiling grows to 64 MB.
- Settings → Appearance: schematic previews of the style, windows, bar and
  launcher, drawn only with the theme's own tokens so they always match, and
  the section is paginated — Style, Windows, Bar, Launcher, Background
  (`web/js/settings/previews.js`, `css/settings-previews.css`).
- Chat: identical repeated tool calls fold into one card, counted ("Done N
  times"), kept where the first happened, instead of a stack of copies.
- Studio: the arranger zooms (4–240 px per beat, the view grows as the user
  scrolls right), a pattern clip can start offset into the beat
  (`offset_beats`), the editor preview crossfades when the pattern changes,
  and renders are coalesced — at most one render in flight with newer
  requests taking over, plus a process-wide lock so a long project cannot
  render several mixes at once against a ~3 GB buffer budget.
- Dev helpers: `scripts/install-plugin-dev.sh` replaces a locally built plugin
  atomically (library, manifest, skills, web) in both plugin roots with an
  optional service restart, and `scripts/install-studio-dev.sh` does Studio
  the same way.

### Changed

- Browsed pages follow the app's colour scheme: the shell binds WebEngine's
  dark mode to it, so pages report `prefers-color-scheme: dark`, a site with
  its own dark style switches to that, and only a page without one is
  darkened by the engine.
- The interface-language hint reflects that the voice follows the interface
  language when a speech engine is available for it.

## [0.1.3] - 2026-11-01

### Added

- Word: the document engine is rebuilt on WordCraft's libraries (see the
  plugin's `NOTICE.md`). Import accepts `.docx`, `.rtf`, `.md`, `.html` and
  `.txt` beside `.odt`; export writes polished `.docx` or PDF (WordCraft's
  patched krilla, added to the workspace as `krilla`). Tables, alignment,
  colours, sizes, lists and fonts survive every round trip.
- Word: a Design (Plain, Classic, Modern, Minimal templates) is stored beside
  the content (`migrations/002_design.sql`); the window paginates against it
  (page previews through `/api/documents/:id/pages`, fonts served at
  `/api/word-fonts`), and a new AI menu asks in the chat with the selection
  quoted, so the agent edits the document the window has marked as opened
  (`POST /api/documents/:id/opened`).
- Studio: a real mixer — per-track inserts, reverb/delay sends with returns,
  a master chain (bus, glue compression, look-ahead brickwall limiter,
  loudness trim) and cached stems per track, so the window plays them through
  its own faders for live monitoring that matches the export.
- Studio: audio tracks — sandboxed WAV imports with sinc resampling, fades,
  looping and tempo detection, a shared audio library, and new tools
  (`studio_import_audio`, `studio_arrangement_edit`, `studio_mix_analyze`,
  `studio_export`, `studio_audio_info`).
- Studio: the window can render AI songs in the background —
  `POST /api/songgen/generate` starts a job, `GET /api/songgen/jobs/:id`
  reports it, and finished tracks are placed on audio tracks; missing models
  are reported (with sizes) instead of being downloaded implicitly.
- Updates: structured progress for package operations. apt's
  `APT::Status-Fd` turns into per-package states (waiting, unpacking,
  configuring, installed, removed) that the window shows as a progress bar
  and package rows, polled alongside the log; a reopened window re-attaches
  to an install still running, and package lists can be refreshed.
- Browser: the news shelf also follows favourite sites — hosts visited often
  (same decay as the interest profile) get their RSS/Atom feeds discovered
  once from their home pages, and their items are interleaved like interests;
  the browser menu can turn news off entirely.
- Browser: a password vault — entries are Argon2id-wrapped records unlocked
  with the login password (via `/api/auth/verify-password`) and filled only
  on origin matches.
- Terminal: four window styles (Settings → Appearance → Terminal) — Minimal
  with a smear cursor, Glass with an accent beam and sparks, Paper with a
  highlighter trail, Blocks with spring cursor and command cards — drawn by
  `web/fx.js` while something moves; shell hooks (OSC 133/7) feed command
  markers, exit codes and the cwd.
- Editorial themes: Dusk and Ink share a new editorial design language that
  replaces the retired themes, and stored theme choices migrate forward.
- Appearance: four top-bar styles — rail (the classic pill), isles (time,
  apps and status as three pills), strip (an edge-to-edge line of type) and
  capsule (compact, opens on approach) — drawn by `css/barStyles.css`; every
  style docks to every position and the voice bar moves with the bar.
- Voice: the stop phrase that ends a hands-free conversation is understood in
  every interface language, matched whole-utterance and forgiven of case,
  accents and punctuation in any script; each catalogue quotes its own phrase
  and `web/js/tests/voiceStopPhrases.test.mjs` keeps the two in sync.
- `askInChat` (`web/js/textInput.js`): a plugin window can ask in the chat,
  and the request, its tool cards and the answer appear exactly like a typed
  turn.
- Files: `.docx` and `.rtf` open with Word, and a file dragged out of the
  window carries a typed payload (`application/x-shiny-file`) with its
  home-relative path.

### Changed

- Studio's DSP is written from scratch, block by block: mip-mapped additive
  wavetables that cannot alias, truly stereo ZDF filters, click-free
  transitions, loudness reached before the limiter and dithered 16-bit
  export. `fundsp` is gone — and with it the dev-profile workaround for its
  opt-level 0 speed; a `bench` example renders the whole chain for timing.
- The desktop greeting is gone (`deskGreeting.js` and `#desk-greeting`).
- User-facing wording speaks of "the assistant" rather than "the agent".

### Fixed

- Browser: editing settings keeps unknown columns (`news` is added to tables
  created before it existed) so a core/browser mismatch cannot lose
  preferences.
- Agent text: route planning and step wording say what actually happened
  (e.g. "No route found", "Going full screen…").

## [0.1.2] - 2026-10-28

### Added

- Browser: the start page is now a bookmark grid with each site's own favicon
  (letter fallback) above the related-news shelf; bookmarks and the grid open
  in a new tab instead of replacing the start page.
- Browser: core chrome — chat panel, top and workspace bars, virtual keyboard,
  navigation HUD, travel panel, tile overlay and shared popups — now punches
  through a native page's mask, with a watcher that clears a hole as soon as a
  panel hides (`web/js/nativeOccluders.js`).
- Browser: `runJs` view command and `page-js` event, so the shell can evaluate
  a script in a page and return its result to the AI bridge.
- Agent: tool artifacts are streamed as SSE `artifact` events as soon as they
  are saved; the UI adopts them immediately, so a window a tool opens exists
  before the next tool call in the same turn.
- Updates: every system upgrade now ends with a package-state audit and repair
  (`dpkg --audit`, then `dpkg --configure -a && apt-get -f install` on apt), so
  a failed kernel postinst cannot leave later apt commands broken.
- Updates: Ollama installs are verified before success is reported — zero-byte
  GPU libraries and a missing `llama-server` are detected, and the service unit
  the installer rewrites is restored.
- Radio: now-playing artwork via MusicBrainz and the Cover Art Archive, plus
  direct station streams, are allowed by the shell CSP; `all.api.radio-browser.info`
  replaces the dead `fi1` host.
- Greeter: `shiny-greeter-start` turns the expected xinit exit during a seat
  handover into success, so a normal login no longer marks the boot degraded
  or triggers the fallback unit.

### Fixed

- Browser: the chat panel and other core overlays were painted over by native
  pages because only the plugin's own popups were cut out of the mask.
- Browser: a bookmarks-panel click navigated the current tab and lost the
  start page.
- Updates: an interrupted Ollama update could leave zero-byte CUDA libraries
  and no `llama-server`, making Ollama fall back to CPU silently.
- Updates: the Ollama installer rewrote `ollama.service` with a temporary
  `systemctl` shim in `PATH`; the real unit is now restored.
- Updates: Ollama is skipped when the system upgrade fails, and the update
  refuses to start if the service cannot be stopped.
- Radio: missing CSP entries made the station grid and artwork fail with
  "Radio Browser unreachable", and external HTTP(S) streams were refused.
- Greeter: QtWebEngine ran with an unwritable profile from the repo and the
  login card was unreadably small; the greeter now uses its own data dir and a
  150% scale.
- T2 audio: the period-fix installer refuses to override an in-tree
  `t2bce_audio` 0.04+ driver, which broke later kernel postinstalls through
  DKMS.

## [0.1.1] - 2026-10-25

### Added

- Live image configures apt against the public LiteAura repository and registers
  the payload in dpkg, so `apt upgrade` tracks `liteaura` from the first boot.
- Native plugin windows follow updates: hidden windows rebuild silently, a
  visible window picks the new version when it is closed and reopened.
- Release publishing from `v*` tags: Debian package, signed APT suite `liteaura` on
  GitHub Pages and a GitHub Release with the package and checksums.

### Fixed

- Apple T2 live audio: WirePlumber no longer fails with a missing `liblua5.4`,
  and the T2 audio stack is configured before optional components.
- Craft store waits for connectivity in the live image instead of caching the
  GitHub error for an hour.
- Release build installs `libclang` for the `btls-sys` build script.

## [0.1.0] - 2026-10-25

### Added

- Initial LiteAura live installer ISO for Apple T2 and generic hardware.
- `liteaura` Debian package with the Qt shell, the `shiny` core, plugins and web UI.
- Signed APT repository served from GitHub Pages.
