<p align="center">
  <img src="app-icon.svg" width="112" alt="PhotoCoop">
</p>

<h1 align="center">PhotoCoop</h1>

<p align="center">
  Back up the photos of your Android phone to your computer, and browse them there.<br>
  Local-first. Built with Tauri (Rust) and React.
</p>

<p align="center">
  <a href="https://github.com/goodmagma/photocoop/releases/latest"><img src="https://img.shields.io/github/v/release/goodmagma/photocoop?label=release" alt="Latest release"></a>
  <a href="https://github.com/goodmagma/photocoop/actions/workflows/ci.yml"><img src="https://github.com/goodmagma/photocoop/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/goodmagma/photocoop/releases"><img src="https://img.shields.io/github/downloads/goodmagma/photocoop/total" alt="Downloads"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-blue" alt="Platforms">
  <a href="https://v2.tauri.app"><img src="https://img.shields.io/badge/built%20with-Tauri%202-24C8DB?logo=tauri&logoColor=white" alt="Built with Tauri 2"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/goodmagma/photocoop" alt="License: MIT"></a>
</p>

<p align="center">
  <img src="docs/screenshots/places.png" width="49%" alt="The gallery of the archive by date and place">
  <img src="docs/screenshots/search.png" width="49%" alt="The photos found for the word: hens">
  <img src="docs/screenshots/map.png" width="49%" alt="The map of the photos">
  <br>
  <sub>Photos from Unsplash, places and dates made up: see the <a href="docs/screenshots/CREDITS.md">credits</a>.</sub>
</p>

PhotoCoop is an open-source desktop app that backs up the photos and videos of an Android
phone into a tidy archive on your computer, and lets you browse and organise them there:
a gallery by date and by place, a map, a search by what the photos show, a detail view, and
folders you name yourself.

The name comes from the chicken coop, the safe place where the hens come home. It also reads
as *co-op*, which suits an open-source project. The logo is one of those hens, with a camera
round her neck.

> **Status: 0.3.5.** On Windows PhotoCoop copies photos from an Android phone or a folder into
> the archive, shows them as a gallery by date or by place, with a viewer, a map and folders you
> name, finds them by a description of what they show, and frees space on the phone by deleting
> photos already safe in the archive, or those you pick. The photos and videos of the phone can be
> seen by date, by place and on the map before the copy. On Linux and macOS it imports from
> folders only, for now, and has no search by description. It speaks Italian, English, German,
> Spanish, French and Portuguese, has a light and a dark theme, and updates itself from GitHub
> Releases.
> Phones on Linux and macOS come next.

## Privacy and data safety

- **Your originals are never changed or deleted without your explicit confirmation.** Files
  are removed from the phone only on request: those that are safe in the archive, to free space,
  or the ones you pick yourself.
- **A photo you delete from the archive goes to the Recycle Bin**, one at a time and after you
  confirm (Windows only). Take it back from there and it is in PhotoCoop again. Where there is no
  Recycle Bin, as in a network folder, PhotoCoop does not delete. Your phone keeps its own copy,
  which is not offered again as a photo to copy.
- **PhotoCoop writes to the phone only to delete what you confirmed.** Otherwise the phone is
  opened read-only. Freeing space proposes only files copied into the archive and unchanged
  on the phone since; by default it keeps the last 30 days and WhatsApp media. It deletes only
  after you confirm, one file at a time: just before each one it hashes the archive copy again
  (BLAKE3), and checks that the phone's file is still the one that was copied. Every file deleted
  or kept is written to a log you can read.
- **"Delete from the phone" takes the photos and videos you pick, copied or not.** Those that are
  not in the archive are lost for good, because files deleted over USB do not go to the phone's
  bin: PhotoCoop says how many they are before you confirm. A file that is in the archive goes only
  if its copy is still intact. It works without an archive too, and while its disk is not
  connected: then nothing can be checked, and PhotoCoop says so before you confirm.
- **Local-first.** No account, no cloud, no telemetry. PhotoCoop connects to three places only,
  and never sends them your photos or their places (the names of the towns come from a list
  inside the app, so nobody is asked where a photo was taken):
  - **GitHub, to look for a new version**, at start and every 6 hours. It downloads a small
    file with the number of the latest version; GitHub sees your IP address, as for any
    download. You can turn this off in "About PhotoCoop" and check by hand there. An update is
    installed only when you choose to, and only if it is signed with the project's key.
  - **The map tiles**, from a provider you can configure, only after you agree to it, and you
    can turn the map off again. The tiles are downloaded by the app itself and kept on your
    computer. The map provider (OpenStreetMap by default) learns which areas of the map you
    look at, like any website showing a map.
  - **Hugging Face, for the model of the search by description** (Windows only), when you turn
    that search on and agree to the download: about 540 MB, once. Hugging Face sees your IP
    address, as for any download. The model then runs on your computer: neither your photos nor
    what you search for leave it.
- **Your archive is plain files.** Photos are stored as ordinary files in ordinary folders
  (`<archive>/<year>/<month>/`), and the folders you make, such as "Christmas 2026", are
  ordinary folders too. The archive stays readable and useful without PhotoCoop.
- **Imports are resumable.** Every file is copied to a temporary name, verified, then moved
  into place. If the phone disconnects halfway, nothing is lost or left half-written.

## Planned features

1. Import from an Android phone over USB (MTP), or from a local folder.
2. Archive by date, with integrity checks and de-duplication by content.
3. Gallery by year, month, day or place, map of all photos, single-photo viewer with details
   and a mini map, folders, filters (origin such as camera, WhatsApp or screenshots, with or
   without location). Places and map also for the phone, before the copy.
4. Free up space on the phone, only for files already copied and verified, or delete from it the
   photos and videos you pick.
5. On Windows, search of the photos of the archive by what they show ("a walk in the woods"),
   with a model that runs on your computer.
6. Italian, English, German, Spanish, French and Portuguese; light, dark or the system's theme.

See [`docs/design.md`](docs/design.md) for the design and the milestones.

## Repository layout

```
crates/
  photocoop-core/   pure logic: sources, dates and metadata, archive, index, import (no Tauri)
  photocoop-mtp/    MTP backend behind a common trait (Windows: WPD)
  photocoop-cli/    command-line tool for prototypes and debugging
  photocoop-session/ what the app does, without its window (tested with a mock phone)
src-tauri/          the desktop app (Tauri 2)
src/                its screens (React, TypeScript), texts in six languages
```

## Where things are kept

- The archive: the folder you choose, plain files by year and month.
- The index and the settings: `%APPDATA%\PhotoCoop` on Windows.
- The lists of what was deleted from the phone: `%APPDATA%\PhotoCoop\logs`, as text files.
- Thumbnails, places and map tiles: the folders `thumbs`, `places` and `tiles` in
  `%LOCALAPPDATA%\PhotoCoop` on Windows. The thumbnails include the first frame of the videos you
  looked at on the phone, and the places the coordinates of its photos, even of those you did not
  copy. "Empty" in "Settings" empties these folders at any time, and PhotoCoop makes them again.
- The search by description, if you turn it on: `search` in the same folder, with the model and
  the numbers worked out from your photos, about 3 KB each. "Remove" in "Settings" deletes it.
- Do not delete the whole `PhotoCoop` folder: the installer puts the app there too.

## Download

Installers for Windows, Linux and macOS are on the
[Releases page](https://github.com/goodmagma/photocoop/releases). They are not signed yet:
Windows SmartScreen and macOS warn the first time; the release notes say how to go on.

## Building

Requires a recent stable Rust toolchain and Node.js. On Linux, also the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) (WebKitGTK).

```sh
npm install
npx tauri dev      # run the app
npx tauri build    # build the installer
cargo test         # tests of the engine
```

The command-line tool, for tests and debugging (phones: Windows only for now):

```sh
photocoop mtp devices                       # phones connected over USB
photocoop mtp scan                          # count files in the usual Android folders
photocoop mtp ls DCIM/Camera                # list a folder
photocoop mtp thumbs DCIM/Camera            # time the phone's thumbnails
photocoop mtp pieces DCIM/Camera            # time the first frames of videos, and the places
photocoop import --archive D:\Photos --plan # what an import from the phone would copy
photocoop import --archive D:\Photos        # copy into the archive, by year and month
photocoop import --from E:\DCIM --to F:\Copy # copy a folder into another folder
photocoop rescan D:\Photos                  # rebuild the index of an archive
photocoop free --archive D:\Photos --plan   # what freeing space on the phone would delete
```

The tool opens the phone read-only: it never writes to it or deletes from it. Freeing space
is done from the app; `free --plan` only lists. The index of
the archives is a SQLite file in the user profile (`%APPDATA%\PhotoCoop` on Windows).

## License

PhotoCoop is released under the [MIT License](LICENSE). The libraries it is built with keep
their own licences: see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
