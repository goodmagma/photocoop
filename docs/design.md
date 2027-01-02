# PhotoCoop design

This document collects the requirements and the main design choices. It is the reference for
every milestone; decisions still open are listed at the end.

## Goal

Back up the photos and videos of an Android phone into an ordered archive on a PC, then browse
and catalogue them like in a phone gallery app. The main user is not technical: the interface
must be simple, and the safety of the photos comes before everything else.

1. Import from the phone over USB (MTP) or from a local folder, as automatically as possible.
2. Keep the files safe in an ordered archive, with integrity verification.
3. Browse and catalogue: gallery by date, details, map, folders named by the user.
4. Only after verification, help free space on the phone.

## Import flow

PhotoCoop is a desktop app with a graphical interface; the CLI only serves prototypes, tests and
debugging. Clickable mockup: [`docs/mockup/index.html`](mockup/index.html).

1. Choose the source: the phone over USB (with an option for WhatsApp media) or a folder.
2. Read the list of files. The first listing of a phone takes about a minute (see the M0 report).
3. Show the files grouped by period (years, months, days), as in a phone gallery app. Files
   already in the archive are marked.
4. Select some files, or take all the new ones, and copy them. "Seleziona" takes a year, a
   month, a day or a place at once, of what the filters show; a click on the rest of the card
   of a year opens it. Every file can be selected, archived ones included; with nothing
   selected the copy buttons are off. Before copying, a
   dialog shows where the files go and whether there is enough free space. Two buttons:
   - "Copia nell'archivio": files already there are skipped, so the archive holds each photo
     once. A checkbox, on by default, sorts the files into one folder per year and month of
     capture; unchecked, they go straight into the archive folder;
   - "Copia in una cartella…": the files go straight into a folder of the user, such as
     "Vacanze di Natale 2026", inside the archive (see "Folders" below).

The archive folder is chosen once, with the standard folder dialog, which can also create a
new folder. It can be changed later.

## Non-negotiable principles

- Never modify or delete originals without explicit user confirmation. PhotoCoop proposes to
  delete from the phone only files copied and verified by hash. A file with no copy goes only if
  the user picks it and confirms that it is lost (see "Deleting from the phone"). From the archive
  files go to the Recycle Bin, never away for good.
- Local-first: no telemetry, no cloud. The only network traffic allowed is map tiles, the
  check for a new version on GitHub (M5), which can be turned off, and the download of the model
  of the search by description, once and only after the user agrees.
- The archive is plain folders on disk, the folders of the user too: it stays readable
  without PhotoCoop.
- Imports are resumable: if the phone disconnects halfway, nothing is lost or corrupted.
- Simple UI for non-technical users. UI texts written in Italian first, then translated
  (en, de, es, fr, pt). Code, identifiers and comments in English.

## Stack

- Tauri 2, backend in Rust. Frontend: React + TypeScript + Vite, the same stack and patterns
  as the sibling project Screencup (typed dictionaries for i18n, no i18n library).
- Map: Leaflet with OpenStreetMap tiles, configurable provider, following the tile usage
  policy (attribution, identifying user agent, cache). Tiles are downloaded by the Rust side
  (`ureq` with rustls), so the window never talks to the network. Groups of photos on the map:
  `supercluster`.
- Index: SQLite (`rusqlite`, `bundled`), versioned migrations.
- Hash: BLAKE3.
- Metadata: `nom-exif` (JPEG, HEIC and MP4/MOV container metadata in one crate).
- Thumbnails, no image library: the phone's own thumbnails over MTP for photos, the first frame
  for videos (see "Videos on the phone"). For files on disk (the
  archive, a folder), on Windows, the thumbnails of the system (Windows Shell
  `IShellItemImageFactory`, encoded to JPEG with WIC): the same as File Explorer's, upright,
  for every format Windows knows, HEIC included once the HEIF extension is installed, and
  videos. Elsewhere, or when Windows has none, the thumbnail embedded in the EXIF of JPEG files,
  or the whole picture when the window can show it.
- Platforms: Windows first, then Linux, then macOS.

## Workspace

```
crates/
  photocoop-core/   pure logic: models, metadata, index, import, archive (no Tauri)
  photocoop-mtp/    MTP backend per platform behind the `Source` trait
  photocoop-cli/    CLI for prototypes and debugging
  photocoop-search/ the model of the search by description, and the program that runs it next
                    to the app (Windows only for now)
  photocoop-session/ what the app does, without its window: sources, listing, thumbnails,
                    copy, gallery, map tiles, as commands and events (tested with the mock
                    phone and a fake network)
src-tauri/          Tauri app, a thin layer over photocoop-session
src/                frontend: React screens, typed i18n dictionaries (it, en, de, es, fr, pt)
```

## App (M2)

- `photocoop-session::Engine` holds the settings, the phone found, the open source and the
  copy running. Long work (listing, copy, archive check) runs on threads and reports through
  events (`Event`, JSON with camelCase fields), which src-tauri forwards to the window as the
  `engine` event. Commands return `UiError { code, detail }`: the window shows a text per code.
- Each source opened gets a new session number. Thumbnails and previews are served by the
  `thumb:` and `preview:` schemes at `<session>-<id>`: an address never changes meaning, so
  the window may cache it.
- While a phone is listed, the window shows each step with its bar: camera, screenshots,
  WhatsApp, and the check of the archive, which goes on meanwhile. The phone tells the folder it
  is reading and how many of its files are done (`Source::walk_slowly`); while it counts them the
  bar only moves. WhatsApp has several folders, whose sizes are known one at a time, so each has
  its own bar ("cartella 2: 500 di 3800"). "Annulla" stops the listing at the next files read.
- The menu of the right button, which is the browser's, is off except in text fields.
- Thumbnails come from one thread with a last-in-first-out queue (the tiles just scrolled into
  view first) and a 32 MB cache. They are dropped when a copy starts.
- A phone refuses to open a file twice ("busy"): whole files are read one at a time, and the
  details of a photo reuse the read made for its preview.
- The grid draws only the rows on screen (no library), with the header of the current group
  pinned. Dates are wall-clock times sent as seconds "as if UTC" and formatted in UTC.
- Thumbnails from the phone are shown as the phone makes them. On the phone tested they are
  already upright (portrait photos are stored with rotated pixels and orientation 1). Phones
  that keep the rotation only in EXIF would show some thumbnails sideways: to check on other
  models.

## Videos on the phone

The phone gives no thumbnail for videos, and File Explorer shows none either. Reading a whole
video takes seconds, so PhotoCoop reads only a few pieces of it:

- `Source::read_at` reads from any offset. Over MTP it is Android's `GetPartialObject64`, sent
  through WPD as a vendor operation declared as reading: the phone stays opened read-only.
- `video_start` finds the index of an MP4 or MOV (`moov`, at the start or at the end) and the
  first frame, and makes a video of one frame out of them, turned like the original. Windows
  makes the thumbnail of that one as of any other video (`shell::video_image`), from a temporary
  file deleted at once. Nothing is decoded here. The index also has the date, the place and the
  duration for the large preview.
- On the phone tested (615 videos, 20 tried): 20 first frames, 1.2 to 2.2 MB read for each, about
  0.2 s each.
- The pictures are kept in `%LOCALAPPDATA%\PhotoCoop\thumbs`, named by the phone, the path, the
  size and the time of the file: the next time nothing is read. A video without a first frame is
  not read again until the phone is opened again.
- A phone that does not know the operation, or stops answering, is not asked again: its videos
  keep the plain sign.
- During a copy, or while space is freed, no piece is read (`Session::quiet`): the phone does one
  thing at a time.

## Archive, viewer and map (M3)

- With an archive chosen, the app opens on its gallery; "Aggiungi foto" leads to the import
  flow of M2, which has a way back to the archive. On the first run, without an archive, the app
  opens on the choice of the source as before.
- The gallery is a session of its own (`Engine::open_archive`), kept open while photos are
  added: its files come from the index at once (`Index::gallery`, newest first), with ids that
  are those of the index, so they stay the same when the list is read again. Its details come
  from the index too: nothing is read from the files. After a copy into the archive the list is
  read again.
- When the gallery opens, the archive folder is checked in the background against the index
  (`Index::rescan`): files added or removed by hand show up when it ends. The toolbar says it
  is checking, and how far ("Controllo l'archivio: 1234 di 8120") once every subfolder was
  walked through. The first time, with files already in the folder, each one is read whole
  for its hash: then only new or resized files are. What was read is kept file by file, so a
  check stopped halfway goes on where it was. While the gallery has nothing to show yet, it
  says so in place of the empty nest ("Leggo le foto che hai già"), with the same bar as the
  archive step of the phone, until the files found are shown.
- Thumbnails of files on disk are kept in `%LOCALAPPDATA%\PhotoCoop\thumbs`, 320 pixels on the
  longer side, named by the content hash for the archive (by path, size and time for a folder):
  the next runs do not make them again. Nothing limits the size of this folder yet (about
  20 KB a photo); it can be deleted at any time, also from "Impostazioni" (see below).
- The viewer shows the whole photo (the window shows JPEG, PNG, GIF, WebP; a HEIC is turned
  into a large JPEG by Windows), zooms with double click and the wheel, and drags when zoomed.
  Videos play in the window through the `video:` scheme, which answers byte ranges; a video the
  window cannot play (HEVC without the extension) opens in the system's player. The panel shows
  the details from the index, the place as the name of the town and its coordinates (see
  "Places"), a small map, the path in the archive and "Mostra nella cartella". From there a photo
  is also moved (see "Folders") or deleted (see "Deleting from the archive").
- The map asks first: the tiles are downloaded only after the user agrees, and a setting turns
  the map off again (`map` in `settings.json`; `mapTiles` sets another provider, with `{z}`,
  `{x}` and `{y}`). Tiles are requested by the window at `tile://localhost/<z>/<x>/<y>` and
  downloaded by Rust, two at a time, newest first, with the user agent
  `PhotoCoop/<version> (+https://github.com/goodmagma/photocoop)`; they are kept in
  `%LOCALAPPDATA%\PhotoCoop\tiles` for 7 days, and an older copy is used when offline. The
  provider learns which areas are looked at, never the photos or their places: those stay in
  the window.
- Photos with a place are grouped on the map; each group shows its newest photo and how many
  there are. A click zooms in until the group splits; photos taken at the same spot open in
  the viewer. The side panel lists what is in view.

## Places

After Anni, Mesi and Giorni the grid has two more views, for the archive, for the phone and for
a folder before the copy: "Luoghi" and "Mappa".

- "Luoghi" is like the months: inside each month, the photos of each town together, with the
  days and the name ("5–12 set 2026 · Piombino LI"). Days in a row in the same town make one
  block. Files without a place close the month. A click on the name opens the map there.
- "Mappa" takes the place of the old "Mappa" tab and works under the same filters. Photos are
  chosen on it too: a circle on each group chooses all its photos, and the side panel has
  "Seleziona tutte le N di questa zona". Then they are copied, or moved into a folder, with the
  same bar as in the grid.
- The names come from a list inside the program (`photocoop-core/data/places.bin`, 5.6 MB, about
  3 MB more in the installer), so nothing about the photos goes out. An online service was left
  out for this reason: it would learn where each photo was taken, and the public one of
  OpenStreetMap does not accept this use (one request a second for all the users of an app).
  - Italy: the boundaries of the municipalities (Istat, 1 January 2026) as a grid of cells about
    100 m wide. The name is right, except within about 100 m of a boundary.
  - The other countries: the towns of GeoNames with more than 500 people. The nearest one, where
    a larger town counts as a little nearer; none past 30 km, and then the coordinates are shown.
    Tried on Italy, where the answer is known, this rule gives the right municipality for 9
    photos out of 10 taken where people live.
  - `scripts/make-places.py` makes the list again from the two downloads. Both are under CC BY
    4.0: see `THIRD-PARTY-NOTICES.md`.
- The archive knows the places from its index. For the phone, the first time one of the two
  views is opened, the start of each file is read (`Session::start_places`): 70 KB of a photo,
  the index of a video. Newest first, in the background, with a bar that tells how far it is;
  the views fill up meanwhile. On the phone tested a photo takes about 7 ms and a video up to
  0.2 s: under two minutes for 6,000 files.
  - WhatsApp files and screenshots have no place and are not read. Files already in the archive
    take it from the index.
  - The large preview goes first, and during a copy or while space is freed nothing is read. If
    the phone goes away the reading stops, with "Riprova".
  - What was read is kept in `%LOCALAPPDATA%\PhotoCoop\places\places.txt`: a line for each
    file, with a hash of the phone, the path, the size and the time of the file, and the
    coordinates. The next time only new files are read.

## Filters and freeing space (M4)

- The gallery filters by place too ("Con luogo", "Senza luogo"), together with the other
  filters (camera, videos, screenshots, WhatsApp) and with years, months and days.
- The filters by kind add up: "Fotocamera" and "Screenshot" show the files of both, and "Tutto"
  turns them off. "Fotocamera" has the videos of the camera too; "Video" has every video, those
  of WhatsApp included. What was selected stays so when the filters change, so files of one kind
  can be added to those of another, or taken out of a year.
- A year opened from its card is a filter as well: the bar has its label, "2026 ×", and months,
  days, places, map and search show only that year until the label is clicked or "Anni" is opened
  again. Before, the click only scrolled to the year, which looked like a filter that could not
  be removed. When the year has nothing that the other filters ask for, the grid is empty.
- A new filter or grouping stays where the user is (`src/spot.ts`): on the same photo, or else in
  the same month, or the nearest one in the same year. Starting again from the top, photos of
  another year could be copied by mistake. When no year is chosen and the one on screen has none
  of that kind, the grid goes to the year before it, and comes back when the filter is turned
  off. The last months can be at the top as well, with empty room under them, so that the title
  at the top is always theirs.
- M4 also had albums, folders `<archive>/Album/<name>/` of hard links to the month folders.
  They were replaced by the folders of the user before the first release: see "Folders".
- Freeing space opens from the phone on the source screen ("Libera spazio sul telefono…") or
  from the summary after a copy. It proposes only the files copied into this archive from this
  phone and unchanged since (the same size and time as when they were copied), whose copy is
  still in the archive. The files of the last 30 days stay by default (7, 30, 90, 365 days or
  none), and so do WhatsApp files, whose deletion takes them out of the chats. The plan shows
  what would go, month by month, and what stays, with a way to copy what is not archived yet.
  A dialog says the files cannot be recovered from the phone, not even from the Gallery's bin;
  it deletes only after "Ho capito".
- Just before each deletion the copy in the archive is hashed again (BLAKE3) and compared with
  the hash recorded when it was copied; another identical copy in the archive is enough. The
  phone's file is read again by its object id and must have the same name, size and date; the
  name and the size are asked to the phone itself, as the driver may answer with what it read
  before. If either check fails the file stays on the phone, with the reason in the log.
- The phone is opened read-only (`GENERIC_READ`). Only to free space a second WPD connection is
  opened for writing, on a thread of its own, and closed at the end. Nothing else is read from
  the phone while it deletes: what the window asks for waits, and then finds that the file is
  gone.
- Files are deleted with the MTP operation `DeleteObject`, sent to the phone as WPD passes on
  vendor commands, and not with `IPortableDeviceContent::Delete`. After a deletion with the
  latter Windows reads every object of the phone not listed yet, looking for its unique id:
  minutes, during which nothing else gets an answer, so that the phone seems stuck until the
  cable is plugged in again. A record of the commands sent over USB showed it. It does not
  happen when Windows Explorer deletes, nor with the direct command, of which the driver does
  not learn.
- For the same reason the driver goes on listing the files deleted, as Windows Explorer does,
  until the phone is unplugged. So each folder listed is compared with the phone's own list
  (`GetObjectHandles`), and what is no longer there is left out.
- Files are deleted one at a time; each goes to the log and to the table `freed_file` as it
  goes. If the phone stops answering, the run pauses, waits for the same phone and goes on.
  "Ferma" leaves nothing half done, and a new plan proposes only what is left. The log is a
  text file in `%APPDATA%\PhotoCoop\logs`, in the language of the window, one line per file
  deleted or kept with the reason.
- `photocoop free --plan` prints the same plan from the command line; it never deletes.
- Development builds only: `PHOTOCOOP_DEMO_PHONE=<folder>` replaces the phone with a phone in
  memory filled from that folder, and `PHOTOCOOP_DEMO_UNPLUG` makes it go away while deleting,
  to try freeing space without a real phone. `PHOTOCOOP_DEMO_SLOW=<milliseconds>` makes it slow
  to read a piece of a file, to watch the places arrive, and
  `PHOTOCOOP_DEMO_SLOW_LIST=<milliseconds>` to list its folders.

## Platforms, updates and releases (M5)

- The app builds and its tests run on Windows, Linux and macOS. On Linux and macOS the time
  zone comes from `localtime_r` and the free space from `statvfs`; thumbnails of files on disk
  are the EXIF ones, or the whole picture, and videos have none (no system thumbnails yet).
  Phones are Windows only: Linux and macOS import from folders (phones in M6, with `mtp-rs` or
  `libmtp`; on macOS the system's `ptpcamerad` takes the phone first).
- Updates, as in Screencup (`tauri-plugin-updater`): 15 s after start and then every 6 hours,
  while `updates` is on in `settings.json` (the default), the app downloads
  `https://github.com/goodmagma/photocoop/releases/latest/download/latest.json`. A newer
  version shows a button in the top bar; installing is the user's choice, downloads the
  installer, checks its signature against the public key in `tauri.conf.json`, runs it and
  restarts. It is refused while photos are copied or deleted.
- "Informazioni" (the `i` in the top bar): version, the GitHub page, the licences folder
  installed with the app, "Verifica aggiornamenti", and the box that turns the automatic check
  off.
- Licence: MIT. The installer carries `LICENSE`, `THIRD-PARTY-NOTICES.md` and the licence
  texts of every library compiled in, collected by `scripts/collect-licenses.mjs` before each
  build.
- CI (`.github/workflows/ci.yml`): format, clippy and tests on Windows, Linux and macOS at
  every push. Release (`release.yml`): a `v*` tag builds the NSIS installer, `.deb` and
  AppImage, `.app` and `.dmg` with `tauri-action`, signs the updater files with the private
  key kept as a repository secret, and publishes them with `latest.json`. The release is made
  once, as a draft, before the three builds, and goes public when the Windows installer is in it.
  The installers are not signed for Windows or notarised for macOS.

## Settings, languages and themes

- "Impostazioni" (the gear in the top bar): language, look (automatic, light, dark), the map
  the automatic check for updates and the search by description. All in `settings.json`:
  `language` (`auto` or a code), `theme` (`auto`, `light`, `dark`), `map`, `updates`, `search`,
  `searchPaused`.
- "Cache delle immagini" in the same dialog shows the size of the thumbnails, the places read
  from phones and the map tiles in `%LOCALAPPDATA%\PhotoCoop` and empties them with "Svuota" (`Engine::clear_cache`): the
  files on disk, and the thumbnails kept in memory. A file in use is left; the rest is made
  again when it is needed. The photos, the index and the settings are elsewhere and are not
  touched.
- Languages: Italian is the reference dictionary (`src/locales/it.ts`); en, de, es, fr and pt
  are typed `Record<Key, string>`, so a missing text fails the build. `auto` takes the
  system's language when the app has it, else English (`language` in `src-tauri/src/lib.rs`).
  Plurals use `Intl.PluralRules` (0 is singular in French and Portuguese); dates and numbers
  use `Intl` in the chosen language. Changing language reloads the page, so it is refused
  while photos are copied or deleted. The log of the space freed on the phone is written in
  the same six languages.
- Themes: every colour in `styles.css` is a variable, with a dark set under
  `[data-theme="dark"]`; `src/theme.ts` sets the attribute and, for `auto`, follows the
  system while the app runs. The Rust side sets the title bar's theme and the colour behind
  the page, at start too, so a dark window does not flash white. OpenStreetMap has light tiles
  only: in the dark they are inverted and turned back to their hues with a CSS filter; the
  photos on the map are not touched.

## Search by description

- Finds the photos of the archive from words ("a walk in the woods"). A model, EmbeddingGemma 2
  at 8 bit (Apache 2.0), turns a photo into 768 numbers, and a description into 768 numbers too:
  the photos whose numbers point the same way are those that show it. It runs on the computer
  with ONNX Runtime (`photocoop-search`), on the graphics card through DirectML, or on half of
  the processor's threads when the card cannot be used. A video counts for the one picture
  Windows makes of it.
- Off until the user turns it on in "Impostazioni". Windows only: elsewhere it is not shown.
- The model is not in the installer: turning the search on asks first, saying how much there is to
  download and from where, then `photocoop-session/src/fetch.rs` gets it from Hugging Face, always
  the same commit. The size and the BLAKE3 of each file are in the code
  (`photocoop-session/src/looker.rs`): a file that differs is thrown away. A download that stops,
  because of the network, of the user or of the app closing, goes on from the bytes on disk
  (`<name>.part`), and starts again by itself with the app while the search is on. It needs 200 MB
  to be left free on the disk. The tests use a fake network (`Network`).
- The search box is in "Foto" (`src/find.ts`, `src/screens/FindBar.tsx`). The results take the
  place of the view, the closest first, under the same filters. A search starts by itself half a
  second after the last key, from three letters on, or at once with Enter. Next to the box there is
  always how many photos are still to be analysed, with a small gauge: it fills up while the
  analysis goes on, is grey while it is stopped, and is all green when none is left. Only the
  photos that stand out are shown: those closer to the words than the average of the archive by more than 2.5 standard
  deviations (`photocoop_core::vectors::standing_out`). There may be none, and what is in a large
  part of the archive does not stand out either: then "Mostra le più simili" shows the 200 closest.
- A search (`photocoop-session/src/find.rs`) loads only the part of the model that reads words,
  about 260 MB of memory: the first one takes 2 or 3 seconds, the next ones about 0.2. That part is
  dropped after 3 minutes without a search. It has a program of its own, so it works also while the
  photos are read. The numbers are read from the disk each time: 30,000 photos take about 0.2 s.
- A thread (`photocoop-session/src/search.rs`) looks at the photos of the gallery one at a time,
  the newest first, once the archive was checked. Before each photo it looks again at what there
  is to do, so photos copied, moved or deleted meanwhile need nothing special. It waits when the
  user pauses it, during a copy or a deletion, and on battery; it goes on from there, also after
  the app was closed. On the computer it was tried on a photo takes about 0.6 s with the graphics
  card and 2 s with the processor.
- The model takes about 760 MB of memory: it is loaded for the first photo to look at and dropped
  when there is none left, or when the reading waits.
- What it keeps is in `%LOCALAPPDATA%\PhotoCoop\search`: `model\`, about 540 MB, and
  `seen.sqlite`, the numbers of each photo by its hash, about 3 KB each. A photo moved or copied
  is not looked at again. It is not in the index, so an older PhotoCoop still opens that one, and
  not in the cache that "Svuota" empties, since reading everything again takes hours. "Rimuovi"
  deletes the folder.
- Numbers made by another model, or in another way, cannot be compared: `seen.sqlite` says how
  its own were made (`Eyes::made_by`), and is emptied when that changes.
- The pictures come from the thumbnail cache of Windows, asked not to keep them
  (`WTS_EXTRACTDONOTCACHE`): at 768 pixels it would grow by about 200 KB a photo.
- The model runs in a program of its own, `helper\photocoop-search.exe` in the folder of the app,
  with no window and at a lower priority. ONNX Runtime needs the C++ libraries of Microsoft
  (`MSVCP140.dll`), which not every computer has, and a driver of the graphics card can crash:
  neither can stop the app. When that program crashes on the graphics card, it is started again on
  the processor and looks at the same photo; if it fails there too, the settings say so.
- The two talk through the standard input and output of the program: pictures or words go in,
  numbers come out (`photocoop_core::wire`). Only the app reads the photos and writes the numbers.
- The program never outlives the app, which does not stay in the tray either. The app stops it when
  it closes, before an update is installed, and when there is nothing to look at; and when the app
  is killed or crashes, the program sees its standard input close and ends at once.
- `npm run build:helper` (`scripts/build-helper.mjs`) builds it and puts it in
  `src-tauri/binaries/helper` with the libraries it needs, taken from Visual Studio, and with
  `DirectML.dll`. `tauri dev` and `tauri build` run it on Windows; the app also compiles without
  it, and then the search says that the program is missing. DirectML is loaded with the model
  (`crates/photocoop-search/build.rs`), so that without a good one the processor does the work.

## The hen

The hen of the logo shows up in a few places, to make the app a little friendlier. Each scene
is an inline SVG with SMIL animations (`<animate>`, `<animateTransform>`), no library, in
`src/hen.tsx`:

| Where | Scene |
| --- | --- |
| Reading the phone | pecks three grains, walks to the right, looks around, walks back |
| Copying | walks along the progress bar towards the coop with a photo in her beak; her place follows the real progress, and the bar turns pale when the copy is paused |
| Copy finished | jumps for joy, with sparkles ("Fatto! … al sicuro nel pollaio") |
| Empty archive, no folders yet | dozes on an empty nest ("Il nido è ancora vuoto") |
| No phone found | looks puzzled at an unplugged cable |
| Reading or copying failed, copy with problems | shakes, ruffled, and loses a feather |

The hens move even when the system asks for less motion (`prefers-reduced-motion`, on Windows
"Animation effects" off), as the spinner they replace did: the user wants them lively. Only a
paused copy stops the walking hen. The screens that delete from the phone have no hen: deleting
stays serious.

## Sources

A common `Source` trait lists files with basic metadata and reads a file as a stream. Where
supported, it also gives a `Deleter`, opened only to free space (M4). The API is synchronous (`std::io::Read`): MTP calls block anyway, and
the app runs imports on worker threads.

1. Local folder (first to implement, M1).
2. Phone over USB (MTP):
   - Windows: Windows Portable Devices (WPD) through the `windows` crate. No extra driver.
   - Linux and macOS: not yet (M6): `mtp-rs` (pure Rust) or `libmtp`.
   - MTP is slow and unstable: standby, the "Allow access to data" prompt, disconnections.
     Every call has a timeout, errors are classified, and messages are clear.
3. ADB, optional fallback for advanced users.

Android folders scanned by default (configurable): `DCIM/Camera`, `Pictures/Screenshots`,
`DCIM/Screenshots`, WhatsApp media (`Android/media/com.whatsapp/WhatsApp/Media/`, the older
`WhatsApp/Media/`, and WhatsApp Business `Android/media/com.whatsapp.w4b/WhatsApp Business/Media/`).
`.Statuses` folders and folders containing `.nomedia` are skipped unless configured otherwise,
with two WhatsApp exceptions: `Private` folders (photos received while "media visibility" is
off, most of them on many phones) are scanned despite their `.nomedia`; `Sent` folders
(recompressed copies of the photos sent) are left out unless the user asks for them.

## Metadata and dates

- EXIF: capture date with time-zone offset when present, GPS, camera make and model,
  dimensions, orientation.
- WhatsApp strips most EXIF: the date comes from the file name (`IMG-20260806-WA0012.jpg`).
  It is the date the file was received, not taken.
  It gives the day only: the time comes from the file's modification time when that falls on
  the same day.
- Other name patterns: `IMG_20260806_143012.jpg`, `20260806_143012.jpg` (Samsung),
  `PXL_20260806_143012345.jpg` (Pixel, in UTC), `Screenshot_20260806-143012.png`,
  `Screenshot_2026-08-06-14-30-12-345_app.jpg`, Unix milliseconds (`FB_IMG_1786026612000.jpg`).
- Fallback order: EXIF date of the shot, file name, video container metadata, EXIF date of the
  last change, file modification time. The date of the last change may be that of an edit, years
  after the shot: up to 0.3.2 it came before the file name.
- A copy has the date of the photo as its modification time, so the file manager shows the year of
  the folder it is in. Up to 0.3.2 it kept the time of the phone's file, which may be years later:
  that of a move to a new phone, for example. Only the time of the copy on the disk is set: not a
  byte of the photo changes, nor anything on the phone. Without a better date the time of the
  original stays, and so do the times of the files already in the archive.
  - It is the wall clock where the photo was taken, so the day is the one PhotoCoop shows. When only
    the day is known the time is midnight, which is not read back as a time.
  - A copy into another folder was recognised, when made again, by its size and by the time of the
    phone. Now by its size, by the date of the photo and by the first 70 KB, read from both.
- Dates are kept as the local wall-clock time of the photo, with its UTC offset when known: the
  year and month folder is where the photo was taken, not where the computer is.
- Always store the date source (`exif`, `filename`, `video`, `modified`) and the origin
  (`camera`, `whatsapp`, `screenshot`, `other`).
- On a phone the origin is the folder of the file. In a folder of the computer and for the files
  that were already in the archive folder, or were moved there by hand, it is told by the name:
  WhatsApp's, a screenshot's, or one that phones and cameras give (`IMG_…`, `VID_…`, `PXL_…`,
  `DSC…`; PNG, GIF and WebP files left out). In the archive a file with the make or the model of
  the camera in its metadata is of the camera too, whatever its name. Both are worked out when
  the index is read, so files recorded as `other` by 0.3.1 and older need no new reading.

## Folders

The albums of M4 were too far from how the files are used: the user wants to choose some
photos and put them into a folder with a name of their choice, as in Windows Explorer, and
find them there, not in a year and month folder as well. So an archive holds two kinds of folders:

- **by date**: `<YYYY>/<MM>/`, `<YYYY>/`, or the archive folder itself when the split by date
  is off. "Copia nell'archivio" fills them;
- **of the user**: every other folder, nested ones included (`Viaggi/Giappone`, shown as
  "Viaggi › Giappone"). A photo in a folder of the user is not also in a month folder. To have
  the same photo in two folders, the user makes two copies, as in Explorer.

Names follow the rules of Windows for each part (no `<>:"|?*`, no reserved names such as
`CON`, no final dot, at most 80 characters); `/` or `\` in a name makes a folder inside a
folder. A name that is only a year or a year and a month (`2026`, `2026/12`) is refused: it
would be a folder by date.

| The photo is… | "Copia nell'archivio" | "Copia in una cartella" X, from the phone | "Sposta in una cartella" X, in the gallery |
| --- | --- | --- | --- |
| not in the archive | copied to `<YYYY>/<MM>` | copied to X | — |
| in a folder by date | skipped | moved to X; the phone is not read | moved to X |
| in a folder of the user Y | skipped | copied into X too; Y keeps its copy | moved from Y to X |
| already in X | skipped | skipped | skipped |

- Moving is a rename inside the archive. A file with the same name already there gets a
  number; if it has the same content, the moved file is dropped instead, only after its own
  hash has been checked against the index.
- "Sposta in una cartella" also offers "Nessuna cartella: anno e mese": the photos go back to
  the folders by date (or the archive folder, when the split by date is off).
- Folders by date left empty are removed; folders of the user stay, even empty, until the user
  removes them in Explorer.
- The folders are the truth: the archive check reads every folder alike, so a folder made or
  filled by hand in Explorer shows up in the "Cartelle" tab.
- The gallery "Foto" and the map show each content once (the file with the lowest id); the
  "Cartelle" tab and a folder show every file.
- The dialogs offer "Nuova cartella" first (and, when moving, "Nessuna cartella: anno e mese"),
  so that it needs no scrolling, then the folders, the last used first (20 remembered in
  `settings.json`, `recentFolders`), then by name.
- In the window: "Copia in una cartella…" next to "Copia nell'archivio" on the phone; a tab
  "Cartelle" next to Foto, with each folder's photos, size and "Apri la cartella";
  "Seleziona" in the gallery, then "Sposta in una cartella…"; the viewer shows the folder of
  a photo and moves it.
- Index migration 4 drops the tables `album` and `album_file`. Old `Album/<name>/` folders
  stay on disk and show up as the folders "Album › <name>". Their files were hard links: they
  stay two names of the same file, which takes no extra space.

## Deleting from the phone

- Freeing space takes only what is safe in the archive. Phones are also full of files that nobody
  wants to keep, those of WhatsApp groups above all, so the user can delete the files they pick,
  copied or not. This was a change of the first rule above, asked by the user.
- "Elimina dal telefono…" is in the window of the file shown and in the bar of the files selected;
  the Delete key does the same. Only for a phone, never for a folder.
- The question (`Engine::plan_delete`) tells how many files have no copy in the archive and are
  lost for good, in red, and Enter confirms. Unlike for freeing space there is no "Ho capito" to
  tick: with files deleted one after the other it was a nuisance. What is lost is worked out from
  the index and the files of the archive, not from the marks on screen.
- It tells how much space is freed too, and so do the count while deleting and the message at the
  end, which has only what went. The sizes are those of the list of the phone.
- The archive is not needed. Up to 0.3.5 it was, so who had not chosen one yet could not clean the
  phone. With no archive chosen every file is lost for good, and the question says so. With one on
  a disk that is not connected nobody can tell which files have a copy: the question says that,
  and so does the log. Freeing space still needs the archive.
- The window sends back which files it said are lost (`Engine::start_delete`). If the copy of
  another one went away meanwhile, nothing is deleted and the question is asked again.
- Then it is the same run as for freeing space (`free::run`): one file at a time, only if it is
  still as it was listed, waiting for a phone that goes away. The copy of a file in the archive is
  hashed again first, and if it is damaged the file stays on the phone.
- After a deletion the window of the file closes. The next file is not shown, as the archive does:
  it would have to be read from a phone that may not answer. A file opened meanwhile shows its
  thumbnail, already in the grid, until the whole photo comes.
- The files chosen are deleted at once, one by one if the user goes on so. With the direct
  command (see "Filters and freeing space") the phone tested goes on answering, so there is no
  need to mark them first and delete them together.
- What goes is written to one log a day in `%APPDATA%\PhotoCoop\logs`, with the files that had no
  copy marked as such. Only files with a copy are recorded in `freed_file`.

## Deleting from the archive

- "Elimina…" in the viewer, or the Delete key, for the file shown and no other: a second copy in
  another folder stays, and the question says so. There is no way to delete many at once. Windows
  only (`SessionInfo::can_delete`).
- The file goes to the Recycle Bin through `IFileOperation`, never away for good. The shell tells
  before deleting whether it would use the bin (`TSF_DELETE_RECYCLE_IF_POSSIBLE` in
  `PreDeleteItem`), and the deletion is refused when not, as in a network folder. That is not
  enough: a file larger than the bin is deleted for good, and the shell reports success. So the
  file gets a second name first (a hard link, or a copy where the disk has none), dropped only
  once `PostDeleteItem` gives the file in the bin; otherwise it goes back in its place, and the
  user is told.
- The question warns when the photo was deleted from the phone to free space (`freed_file`) and
  the archive has no other copy: it may be the last one.
- The phone is not touched. What was deleted is remembered by content (table `discarded`), when
  no other copy is left: in the list of the phone it is neither in the archive nor new. It has a
  mark of its own, it is not counted among those to copy, and choosing a month, an area of the map
  or a range leaves it out. Chosen by itself, it is copied again. Freeing space leaves it on the
  phone.
- Taken back from the bin, the photo is found when the user comes back to the window
  (`Engine::take_back` looks only at the files deleted since the app started), or by the check of
  the archive at the next start. Once in the archive again, in either way, it is no longer
  remembered as deleted.
- The ids of removed photos are not used again (table `removed_photo`): the window and the
  thumbnail thread keep pictures by id while the gallery is open, and a new photo would show the
  one deleted.
- Not while a copy or a deletion on the phone is running.

## Import pipeline

1. Discover: list the files of the source.
2. Diff against the index: quick check on path, size and mtime, then hash.
3. Copy into a temporary file inside the archive, hashing while reading.
4. Verify: hash the copied file again and compare. Give it the date of the photo.
5. Commit: atomic rename into place, then write the index.
6. De-duplicate by content: the same photo in `Sent`, in the camera and in several chats is
   archived once.
7. Progress and a final summary (new, duplicates, errors).

Archive layout: `<archive>/<YYYY>/<MM>/<file name>` by default, or `<archive>/<file name>` when
the user unchecks the split by date, with name collision handling in both cases. Folders of
the user are any other folder: `<archive>/<folder name>/`.

Freeing space on the phone is a separate, explicit action. It lists the files to delete
(only indexed and verified ones), checks again that each archived copy exists and has the
right hash, and logs everything (see M4 above).

## Index

The index is a SQLite file in the user profile, in the application data folder
(Windows `%APPDATA%\PhotoCoop`, Linux `~/.local/share/photocoop`, macOS
`~/Library/Application Support/PhotoCoop`), not inside the archive. So the archive can live on
an external disk or a NAS without putting SQLite on a network share. A small marker file at
the archive root (`.photocoop-archive`, with the archive id) lets the app recognise the archive
when its drive letter or path changes. The index is a cache: it can be rebuilt by reading the
archive again.

An archive on an external disk may not be there. Then:

- The first screen asks to connect the disk, and the photos of a phone are shown with a notice:
  which ones are already copied is not known. Nothing can be copied into the archive, and no
  space freed on the phone. The index and the numbers of the search are kept.
- Every 3 seconds the window asks for it again (`Engine::find_archive`), except while something
  is copied or deleted: at its path and, on Windows, at the same path under the letters of the
  other local disks, since an external disk may get a new one. Once it is back the archive opens
  by itself, or the photos of the phone on screen are marked.
- Only a folder whose marker has the id known for that path is the archive. Another disk with a
  folder of the same name is left alone: nothing is written or indexed there. A full copy of the
  archive has the same marker, so it is taken for the archive when the first one is away.

- `archive`: one row per archive, by the id in its marker, with its last known path.
- `photo`: every file of an archive: path relative to the archive root, BLAKE3 hash, size, kind,
  origin, capture time (local, offset, source), dimensions, orientation, duration, GPS, camera.
- `source_file`: the files of a source (a phone by serial number, a folder by path) already
  archived: path, size, modification time and hash. A phone file with the same size and time
  is "already in the archive" without reading it. It is joined to `photo` by hash, so rebuilding
  `photo` from the folder keeps it valid.
- `freed_file`: every file deleted from a phone, with its size, time, hash and the path of its
  copy in the archive.
- `discarded`: the contents the user deleted from the archive, by hash.
- `removed_photo`: one row, the highest id of a removed photo.

Schema changes go through numbered migrations (`PRAGMA user_version`), which an older PhotoCoop
refuses. The last two tables are added without one: an older version ignores them.

## Milestones

- **M0**: MTP prototype on Windows (CLI): list the phone's files and copy some via WPD, to
  measure speed and stability. Results in `docs/m0-mtp-report.md`.
- **M1**: core: local folder source, metadata and dates, SQLite index, import into the archive
  or another folder with verification, de-duplication and resume. Tested with a mock phone and
  on the real phone through `photocoop import`.
- **M2**: Tauri app with the import flow of the mockup: choose the source (phone or folder),
  photos grouped by period with thumbnails, selection, copy into the archive or another folder.
  Results in `docs/m2-report.md`.
- **M3**: gallery of the archive, viewer with details and mini map, global map. Results in
  `docs/m3-report.md`.
- **M4**: albums and filters, freeing space on the phone. Results in `docs/m4-report.md`.
- **M5**: Linux and macOS builds, updates, licence, release CI. Results in `docs/m5-report.md`.
- Before the first release: a Settings dialog, six languages, a dark theme. Results in
  `docs/settings-report.md`. Then folders of the user in place of albums. Results in
  `docs/folders-report.md`.
- 0.2.0: the first frame of the videos on the phone, then the views "Luoghi" and "Mappa"
  (see "Videos on the phone" and "Places"), and a bar for each step while the phone is listed.
- 0.2.1: how far the check of the archive is, a first check in place of the empty nest, and
  "Nuova cartella" first in the folder dialogs.
- 0.3.0: the search by description (see "Search by description"), and photos deleted from the
  archive to the Recycle Bin (see "Deleting from the archive"). Both on Windows only.
- 0.3.1: the archive found again when its external disk is back (see "Index"), a whole year
  chosen from its card, and filters by kind that add up.
- 0.3.2: a year opened from its card is a filter with its label, a new filter stays where the user
  is (see "Filters and freeing space (M4)"), and the photos of a camera are known in the archive
  however they got there (see "Metadata and dates").
- 0.3.3: a copy has the date of the photo in the file manager, and the date in the name comes
  before that of an edit (see "Metadata and dates").
- 0.3.4: files chosen by the user deleted from the phone, copied or not (see "Deleting from the
  phone"), with a command after which the phone goes on answering (see "Filters and freeing
  space (M4)"), and the Delete key.
- 0.3.5: a more general example in the search box, and new pictures in the README.
- 0.3.6: files deleted from the phone without an archive too.
- 0.3.7: the space freed on the phone and the size of each year, month and day, and newer libraries,
  which read the date of some files it used to miss.
- **M6**: phones on Linux and macOS.

## Open questions

1. Albums: decided, plain folders named by the user, with the files in them and not in a
   month folder too (see "Folders"). The hard links of M4 are gone.
2. Archive location: decided, the user chooses the folder (internal disk, external disk or NAS)
   and the index stays in the user profile. Still open: a second backup destination?
3. macOS: real requirement or nice to have?
4. License: decided, MIT, as Screencup. LGPL libraries (libmtp, libheif) only linked
   dynamically; ffmpeg only as a separate program.
5. Updates: decided, an automatic check on GitHub, on by default, which can be turned off (M5).
   Signing the installers (Windows certificate, Apple notarisation) is left for later.
6. HEIC and video thumbnails: on Windows the system makes them (M3), with no library. Linux
   and macOS (M5) will need their own way: `libheif` and an ffmpeg sidecar, or the desktop's
   thumbnailers.
7. Thumbnail cache: a size limit, or clean-up of thumbnails of files no longer in any archive?
8. Freeing space: decided, files are deleted with the direct MTP command, after which the phone
   tested goes on answering (see "Filters and freeing space"). Other phones?
