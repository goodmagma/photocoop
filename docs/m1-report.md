# M1: the import engine, results

M1 builds the import that the app will use, in `photocoop-core`, without a user interface.
It was tested with a mock phone (automated tests) and on the real phone through
`photocoop import`.

Phone: Xiaomi POCO X6 Pro 5G, Android 14, USB 3; PC: Windows 11. Same setup as M0.

## What is done

- Sources: the phone (MTP, from M0), a folder on the computer, and a mock phone for tests that
  fails on demand (open and read errors, a pulled cable, a file cut short, stale ids).
- Listing for the gallery: camera, screenshots, WhatsApp received (`Private` included), WhatsApp
  `Sent` on request. Each file gets an origin and a first date from its name.
- Dates: EXIF, then file name, then video metadata, then modification time. Local wall-clock
  time with the UTC offset when known.
- Archive: the folder the user chooses, with a hidden `.photocoop-archive` marker (its id).
- Index: SQLite in the user profile, with migrations; rebuildable from the folder (`rescan`).
- Import into the archive: skips what the index knows without reading it, skips by hash what
  is already archived under another name, sorts into `YYYY/MM` or puts everything in the
  archive folder, records each file.
- Import into another folder: everything, flat; a second run recognises the copies.
- Every file verified by BLAKE3 before it gets its final name; free space checked first;
  cancel; wait for the phone and resume the interrupted file.

## Real phone

### Listing

| What | Files | Time |
|---|---|---|
| All default folders, first listing of `DCIM/Camera` this session | 6 040 | 99 s |
| All default folders, the phone's cache warm | 13 984 | 0.7 to 7.5 s |

The phone holds 13 984 photos and videos in the default folders: camera 6 040 (77.9 GB),
WhatsApp 7 877 (4.5 GB), screenshots 67.

### Thumbnails from the phone

| Folder | Read | Speed | Median | Size |
|---|---|---|---|---|
| `DCIM/Camera`, 100 newest | 82 photos of 82; 0 videos of 18 | 40/s cold, 85/s warm | 11 to 22 ms | 176×144 (EXIF thumbnail) |
| WhatsApp `Private`, 100 newest | 97 of 100 | 32/s | 28 ms | 200 to 650 px |

- Photos have thumbnails; videos have none over MTP on this phone (`0x8007138E`).
- Camera thumbnails are small (176×144): fine for a dense grid, blurry when enlarged.
- 3 WhatsApp images of 100 failed with `0x80004005` (unspecified error).

### Import

| Test | Result |
|---|---|
| 300 newest files (2.1 GB) into an empty archive | 300 copied in 68 s, 30.3 MB/s, no errors |
| Dates of those 300 | camera photos from EXIF (offset +01:00), WhatsApp and videos from the file name; all agree with the names |
| Other metadata | GPS on 126, duration on all 38 videos, camera model on the camera photos |
| Same import again | 300 "already in the archive", nothing read from the phone |
| 400 more files (2.0 GB), cable pulled at 65%, in the middle of a file | see below |
| 100 more files (564 MB), fresh connection | 100 copied in 18.7 s, 30.2 MB/s |

### Cable pulled in the middle of a file

M0 pulled the cable while a file was being opened; this time it was pulled while a file was
being read.

- The read failed with `0x8007001F` (`ERROR_GEN_FAILURE`), classified `Disconnected`. The
  temporary file was removed.
- The import waited, found the same phone by serial number, listed again the folders of the
  files left, and copied the interrupted file from the start.
- About 4 minutes between the pull and the restart: re-plugging, unlocking, choosing "File
  transfer", and listing `DCIM/Camera` (6 040 files) again, cold.
- Result: 400 copied, 0 failed, 1 reconnection; about 29 MB/s apart from the wait.

## What M2 needs from this

1. The grid of a phone can show photo thumbnails from the phone at once (about 40 per second,
   only those on screen). Videos need a placeholder with a video mark.
2. Camera thumbnails are 176×144: show tiles small, or accept some blur.
3. The first listing of a big camera folder takes over a minute: the wizard shows a growing
   count while it works. The same after a reconnection: the import reports it
   (`Event::Relisting`) so the app can say "the phone is back, reading the list of photos".
4. Possible improvement: WPD offers persistent unique ids
   (`WPD_OBJECT_PERSISTENT_UNIQUE_ID`, `GetObjectIDsFromPersistentUniqueIDs`). Kept at listing
   time, they could give the new object ids after a reconnection in one call, without listing
   the folders again. To measure before relying on it.
