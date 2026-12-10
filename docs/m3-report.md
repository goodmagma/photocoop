# M3 results: the archive, the viewer and the map

The app now opens on the gallery of the archive, with a viewer and a map of the photos
(see "Archive, viewer and map (M3)" in `docs/design.md`). Tests are in
`crates/photocoop-session/src/tests.rs` and `src/tiles.rs`: the gallery read from the index
and kept up to date after a copy, files changed by hand found by the background check,
thumbnails kept on disk, a real system thumbnail, and map tiles with a fake network (none
before the map is turned on, read from disk the second time, downloaded again after 7 days,
an old one used offline, nonsense addresses refused).

This file reports the manual test on Windows 11 on 10 December 2026, with a made-up archive
in a separate profile (`APPDATA` and `LOCALAPPDATA` pointed to a scratch folder, so the real
settings and index were not touched): 61 JPEG photos with dates and places in Tuscany, one of
them stored lying down with EXIF orientation 6, 3 WhatsApp pictures without a place,
2 PNG screenshots, an H.264 video and an HEVC video, made with Pillow and ffmpeg.

## What was tested

| Test | Result |
|---|---|
| Start with an archive chosen | opens on the gallery, "68 foto e video · 5 MB", tabs Foto and Mappa, "Aggiungi foto" |
| Thumbnails of the archive | made by Windows, about 9 KB each, kept in `%LOCALAPPDATA%\PhotoCoop\thumbs`; videos have a frame |
| Photo stored lying down (orientation 6) | upright in the grid and in the viewer |
| "‹ Archivio" from the import flow | back to the gallery |
| Viewer: details, place, path in the archive | from the index, at once; "Vedi sulla mappa" while the map is off |
| Viewer: double click, drag, wheel | zooms around the pointer, drags, zooms out |
| Viewer: arrows and Esc | next and previous across months, Esc closes |
| H.264 and HEVC videos | both play in the window (this PC has the HEVC extension); space plays and pauses, a click on the bar jumps ahead (the `video:` scheme answers the byte ranges) |
| MPEG-4 Part 2 video (old phones), which the window cannot play | "Questo video non si può guardare qui" and "Apri con il lettore", which opens the Windows player |
| "Mostra nella cartella" | File Explorer opens on the month folder with the file selected |
| Map before saying yes | a card explains what is downloaded; no request, no tile folder |
| "Mostra la mappa" | OpenStreetMap tiles, 8 groups with the newest photo and the count (61 in all), side panel "61 foto e video in questa zona" and "7 ... non hanno il luogo" (WhatsApp, screenshots, videos) |
| Click on a group, on a single photo | zooms in until the group splits; a single photo opens in the viewer |
| Small map in the viewer, then a click on it | the map tab, centred on the photo |
| "Spegni la mappa" | the card again; a tile already on disk is refused too. 243 tiles were kept (7.1 MB) |
| "Aggiungi foto", a folder with 3 new photos, copy, "Guarda nell'archivio" | the gallery shows 71 files, November first; the 3 places on the map |
| The same folder again, with one more file | 3 marked as already in the archive, 1 to copy |

## Bugs found and fixed

1. The start-up effect ran again and again: the function that shows a message was new at
   every render, and the gallery reload depended on it. The window kept asking for the
   archive, its files and their places, hundreds of times a second; the map waited
   1.5–4.5 s for its places. The message function is now the same at every render.
2. The viewer opened from the map was hidden under the tiles: Leaflet's layers (z-index 400
   and more) now stay inside the map box (`isolation: isolate`).
3. After a reload of the window, "Controllo l'archivio…" stayed for ever: the check had
   ended before, and its event does not come twice. Opening the gallery now says whether
   the check is still running.

## Not tested

- HEIC photos (none in the made-up archive; the HEIF extension decides, see below).
- The real archive with the photos copied in M2, and a phone (the copy itself has not
  changed since M2).
- English texts, a small window, a provider other than OpenStreetMap.

## Dependencies added

- `ureq` 3 with rustls, to download the tiles. rustls brings `aws-lc-rs`, built from C the
  first time (about one minute more, no tool to install on Windows with Visual Studio).
- `windows`: the features for the Shell, WIC and GDI, for the thumbnails.
- `leaflet` 1.9 (and `@types/leaflet` for the build) and `supercluster` 9, which has its own
  types.
- No image library, no ffmpeg, no libheif.

## Known limits

- The thumbnail cache has no size limit and keeps the thumbnails of files no longer in the
  archive (about 9 KB a photo; the folder can be deleted).
- Tiles are downloaded again after 7 days, whatever the provider says; the tile cache has no
  size limit either.
- Places are shown as coordinates: names would need a geocoder, which means more network
  traffic.
- HEIC, and videos the window cannot play, rely on what Windows has installed: without the
  HEIF and HEVC extensions a HEIC photo has no thumbnail and an HEVC video opens in the
  system's player.
- Linux and macOS have no system thumbnails yet (M5).
