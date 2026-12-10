# M2 results: the app

The Windows app follows the mockup (`docs/mockup/`): source, reading, photos, copy, done.
Tests with the mock phone are in `crates/photocoop-session/src/tests.rs`; this file reports
the manual test on the real phone (Xiaomi POCO X6 Pro 5G) on 10 December
2026, with a test archive on the internal SSD.

## What was tested on the phone

| Test | Result |
|---|---|
| Phone found, "Trasferimento file" on | shown as connected within 2 s |
| Listing, WhatsApp received included | 13,984 photos and videos; about 1 s when the phone had listed them already. Cold, right after plugging in, `DCIM/Camera` (6,057 files) took 124 s: the count after 8 s, then the details at about 50 files/s, shown as they come |
| Grid by years, months, days; filters; zoom; pinned group header | works; a screen of thumbnails appears in about 3 s |
| Click, shift-click, a whole group, "Solo da copiare" | works; the group checkbox shows "some" |
| Preview of a camera photo | whole photo, with date, pixels, camera and place |
| Copy of 5 selected photos into the archive | into `2023/12/`, verified |
| Copy of a month: 60 files, 407 MB | about 15 s, then marked "nell'archivio" in the grid |
| Copy of a month: 295 files, 1.8 GB, stopped after 22, resumed | 273 copied, 22 "erano già nell'archivio" |
| Copy of 6 photos into another folder | flat in that folder; the archive unchanged |
| Folder as source: the 6 photos above, copied into the archive | 0 copied, 6 already there (same content) |
| Cable pulled during a copy of 512 files (3.4 GB), after 101 | "Copia in pausa", no half-written file in the archive; plugged back in: "Telefono ricollegato", the list made again (about 2 minutes, cold), then the copy went on by itself to 512 |

## Bugs found and fixed

1. Zooming jumped to another month: the photo to keep in view was looked for in the new
   layout instead of the one on screen.
2. The preview of a phone photo fell back to the blurry thumbnail and showed no details: the
   preview and the details opened the same file together and the phone answered busy
   (`0x800700AA`). Whole files are now read one at a time, and the details reuse the preview.
3. Some pictures received in WhatsApp have no thumbnail on the phone: files up to 2 MB are
   now read whole instead.
4. Tall pictures overflowed the preview; the grid lost its position after a copy; the space
   line counted the safety margin as if it were photos.

## Not tested on the phone

- The states "phone locked" and "no phone", the reading screen during a cold listing, and the
  English texts.

## Known limits

- When the phone is plugged back in, Windows may open a File Explorer window on it, in front
  of the app.

- Thumbnails from the phone are shown as the phone makes them (see "App (M2)" in
  `docs/design.md`).
- Videos have no thumbnail and cannot be played; the duration of a phone video is not shown
  (it would mean reading the whole file).
- HEIC photos from a folder have no thumbnail and no preview.
- With a folder as source, "already in the archive" is known before copying only for files
  imported from that same folder. Identical files from elsewhere are recognised by content
  during the copy, and reported as already there.
