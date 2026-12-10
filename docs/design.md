# PhotoCoop design

This document collects the requirements and the main design choices. It is the reference for
every milestone; decisions still open are listed at the end.

## Goal

Back up the photos and videos of an Android phone into an ordered archive on a PC, then browse
and catalogue them like in a phone gallery app. The main user is not technical: the interface
must be simple, and the safety of the photos comes before everything else.

1. Import from the phone over USB (MTP) or from a local folder, as automatically as possible.
2. Keep the files safe in an ordered archive, with integrity verification.
3. Browse and catalogue: gallery by date, details, map, albums.
4. Only after verification, help free space on the phone.

## Import flow

PhotoCoop is a desktop app with a graphical interface; the CLI only serves prototypes, tests and
debugging. Clickable mockup: [`docs/mockup/index.html`](mockup/index.html).

1. Choose the source: the phone over USB (with an option for WhatsApp media) or a folder.
2. Read the list of files. The first listing of a phone takes about a minute (see the M0 report).
3. Show the files grouped by period (years, months, days), as in a phone gallery app. Files
   already in the archive are marked.
4. Select some files, or take all the new ones, and copy them. Every file can be selected,
   archived ones included. Before copying, a dialog shows where the files go and whether there
   is enough free space, with two destinations:
   - the archive: files already there are skipped, so the archive holds each photo once. A
     checkbox, on by default, sorts the files into one folder per year and month of capture;
     unchecked, they go straight into the archive folder;
   - another folder, e.g. a USB stick: an extra copy of everything selected, duplicates
     included, straight into that folder. The archive and the index do not change.

The archive folder is chosen once, with the standard folder dialog, which can also create a
new folder. It can be changed later.

## Non-negotiable principles

- Never modify or delete originals without explicit user confirmation. Files are deleted from
  the phone only if they were copied and verified by hash.
- Local-first: no telemetry, no cloud. The only network traffic allowed is map tiles.
- Albums are real folders on disk: the archive stays readable without PhotoCoop.
- Imports are resumable: if the phone disconnects halfway, nothing is lost or corrupted.
- Simple UI for non-technical users. UI texts in Italian, ready for i18n. Code, identifiers and
  comments in English.

## Stack

- Tauri 2, backend in Rust. Frontend: React + TypeScript + Vite, the same stack and patterns
  as the sibling project Screencup (typed dictionaries for i18n, no i18n library).
- Map: Leaflet with OpenStreetMap tiles, configurable provider, following the tile usage
  policy (attribution, identifying user agent, cache).
- Index: SQLite (`rusqlite`, `bundled`), versioned migrations.
- Hash: BLAKE3.
- Metadata: `nom-exif` (JPEG, HEIC and MP4/MOV container metadata in one crate).
- Thumbnails: `image`; HEIC and video thumbnails to be decided (see open questions).
- Platforms: Windows first, then Linux, then macOS.

## Workspace

```
crates/
  photocoop-core/   pure logic: models, metadata, index, import, archive (no Tauri)
  photocoop-mtp/    MTP backend per platform behind the `Source` trait
  photocoop-cli/    CLI for prototypes and debugging
src-tauri/          Tauri app, a thin layer over core (from M2)
ui/                 frontend (from M2)
```

## Sources

A common `Source` trait lists files with basic metadata, reads a file as a stream and, where
supported, deletes it. The API is synchronous (`std::io::Read`): MTP calls block anyway, and
the app runs imports on worker threads.

1. Local folder (first to implement, M1).
2. Phone over USB (MTP):
   - Windows: Windows Portable Devices (WPD) through the `windows` crate. No extra driver.
   - Linux and macOS: `libmtp`.
   - MTP is slow and unstable: standby, the "Allow access to data" prompt, disconnections.
     Every call has a timeout, errors are classified, and messages are clear.
3. ADB, optional fallback for advanced users.

Android folders scanned by default (configurable): `DCIM/Camera`, `Pictures/Screenshots`,
`DCIM/Screenshots`, WhatsApp media (`Android/media/com.whatsapp/WhatsApp/Media/`, the older
`WhatsApp/Media/`, and WhatsApp Business `Android/media/com.whatsapp.w4b/WhatsApp Business/Media/`).
`.Statuses` folders and folders containing `.nomedia` are skipped unless configured otherwise.

## Metadata and dates

- EXIF: capture date with time-zone offset when present, GPS, camera make and model,
  dimensions, orientation.
- WhatsApp strips most EXIF: the date comes from the file name (`IMG-20260806-WA0012.jpg`).
  It is the date the file was received, not taken.
- Other name patterns: `IMG_20260806_143012.jpg`, `PXL_20260806_143012345.jpg`,
  `Screenshot_20260806-143012.png`.
- Fallback order: EXIF, file name, video container metadata, file mtime.
- Always store the date source (`exif`, `filename`, `video`, `mtime`) and the origin
  (`camera`, `whatsapp`, `screenshot`, `other`).

## Import pipeline

1. Discover: list the files of the source.
2. Diff against the index: quick check on path, size and mtime, then hash.
3. Copy into a temporary file inside the archive, hashing while reading.
4. Verify: hash the copied file again and compare.
5. Commit: atomic rename into place, then write the index.
6. De-duplicate by content: the same photo in `Sent`, in the camera and in several chats is
   archived once.
7. Progress and a final summary (new, duplicates, errors).

Archive layout: `<archive>/<YYYY>/<MM>/<file name>` by default, or `<archive>/<file name>` when
the user unchecks the split by date, with name collision handling in both cases. Albums live in
`<archive>/Album/<album name>/`.

Freeing space on the phone is a separate, explicit action. It lists the files to delete
(only indexed and verified ones), checks again that each archived copy exists and has the
right hash, and logs everything.

## Index (draft)

The index is a SQLite file in the user profile, in the app data folder that Tauri provides
(Windows `%APPDATA%\PhotoCoop`, Linux `~/.local/share/photocoop`, macOS
`~/Library/Application Support/PhotoCoop`), not inside the archive. So the archive can live on
an external disk or a NAS without putting SQLite on a network share. A small marker file at
the archive root (`.photocoop-archive`, with the archive id) lets the app recognise the archive
when its drive letter or path changes. The index is a cache: it can be rebuilt by reading the
archive again.

- `media`: id, hash, archive_path, size, mime, kind, taken_at, tz_offset, date_source, origin,
  gps_lat, gps_lon, camera, width, height, orientation, imported_at
- `source_files`: source_id, source_path, size, mtime, media_id
- `sources`: id, type, device id or path, label
- `albums`, `album_media`

## Milestones

- **M0**: MTP prototype on Windows (CLI): list the phone's files and copy some via WPD, to
  measure speed and stability. Results in `docs/m0-mtp-report.md`.
- **M1**: core: local folder source, metadata and dates, SQLite index, import pipeline with
  verification and de-duplication. Fully tested.
- **M2**: Tauri app: gallery, viewer with details and mini map, global map.
- **M3**: albums and filters.
- **M4**: MTP import in the app with phone detection, and freeing space on the phone.
- **M5**: Linux and macOS, signed binaries, release CI.

## Open questions

1. Albums: hardlinks where the file system allows them (NTFS), copies otherwise (exFAT, FAT,
   network shares)? A photo may be in several albums.
2. Archive location: decided, the user chooses the folder (internal disk, external disk or NAS)
   and the index stays in the user profile. Still open: a second backup destination?
3. macOS: real requirement or nice to have?
4. License: dual MIT OR Apache-2.0 (used for now). LGPL libraries (libmtp, libheif) only linked
   dynamically; ffmpeg only as a separate program.
5. Updates: an update check is network traffic; manual check, off by default?
6. HEIC thumbnails (`libheif`) and video thumbnails (ffmpeg sidecar): needed from M2?
