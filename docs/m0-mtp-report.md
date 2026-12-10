# M0 report: MTP on Windows (WPD)

Goal of M0: find out, with real numbers, whether Windows Portable Devices is good enough to
import photos from an Android phone, or whether we need a fallback (ADB).

**Verdict: go.** WPD is fast enough, survives a locked screen and a pulled cable, and the
verified copy never left a partial file. Details and caveats below.

## Setup

- PC: Windows 11 Pro, x64. Release build of `photocoop.exe`.
- Phone: Xiaomi POCO X6 Pro 5G (HyperOS), USB mode "File transfer", auto-lock after 15 s.
- WPD reports: protocol `MTP: 1.00`, bulk property requests supported, one storage
  ("Memoria condivisa interna", 500 GB).
- Content: `DCIM/Camera` 6040 files (5425 JPEG, 615 MP4, 77.9 GB), `DCIM/Screenshots` 67,
  WhatsApp Images 103 (+ 7055 in `Private`, 3800 in `Sent`), WhatsApp Video 18.
- Test copies went to a temporary folder outside the repository. Nothing was written to the
  phone: it is opened with `GENERIC_READ`.

## Results

### Listing

The first listing of a folder after the phone is connected is slow: Android builds its MTP
object list on demand. Later listings in the same session are almost instant.

| What | Objects | Time | Rate |
|------|---------|------|------|
| `DCIM/Camera`, first listing (bulk) | 6057 | 65.8 s | 92/s |
| WhatsApp Images with `Private` and `Sent`, first listing | ~11 000 | 108.9 s | ~100/s |
| `DCIM/Camera`, again (bulk) | 6057 | 0.11 s | 54 000/s |
| `DCIM/Camera`, again (one request per file) | 6057 | 1.19 s | 5 100/s |
| `WhatsApp Images/Sent`, again (bulk) | 3800 | 0.10 s | 37 000/s |
| `DCIM/Camera` after a reconnection | 6057 | ~110-130 s | ~50/s |

Bulk property requests are about 10 times faster than one request per file.

### Copy (verified with BLAKE3, written through a temporary file)

| Test | Files | Size | Speed |
|------|-------|------|-------|
| 5: camera, 100 newest | 100 | 1.6 GB | 34.1 MB/s |
| 6: same, read and hash only (`--dry-run`) | 100 | 1.6 GB | 35.2 MB/s |
| camera, 400 newest | 400 | 4.3 GB | 33.3 MB/s (files >= 10 MB: 34.9 MB/s) |
| 7: WhatsApp `Private`, 200 newest | 200 | 51 MB | 12.4 MB/s, 49 files/s |
| 10: camera, 600 newest, after the reconnection | 600 | 7.9 GB | 23.4 MB/s |

- Writing and verifying cost about 3% (test 5 against test 6): the limit is USB/MTP.
- Small files cost about 20 ms each on top of the transfer.
- After the cable test the speed stayed at 22-25 MB/s for the rest of the session, also in a
  new process. Cause not found (USB port, phone temperature after ~15 GB read?).
- Estimates: the whole camera (77.9 GB) takes 38 min at 34 MB/s, 57 min at 23 MB/s; the
  7055 WhatsApp images in `Private` about 2.5 min.

### Stability

| Scenario | What happened | HRESULT | Handled? |
|----------|---------------|---------|----------|
| 9: screen locked (auto-lock after 15 s) during long copies | copies went on at full speed, no error | - | yes |
| 10: cable pulled during a copy, plugged in again | opening the next file failed; the copy waited, found the same phone by serial, listed again and resumed from the interrupted file | `0x8007001F` ERROR_GEN_FAILURE, classified `Disconnected` | yes |
| 11: process killed during a copy | only a `.part` file left in `.photocoop-tmp`; the next run removed it, skipped 13 copied files and copied the other 27 | - | yes |
| 12: same copy run again | 100 of 100 "already copied" | - | yes |

### Scan rules

- `DCIM/Camera` holds 17 `.trashed-…` files (photos in the Android trash): skipped by the
  hidden-file rule, as intended.
- WhatsApp keeps a `.nomedia` in `Sent` and in `Private`. `Private` holds the images
  received while WhatsApp's "media visibility" is off: here 7055 images against 103 in the
  visible folder. With the default rules they are all skipped.

## Bug found and fixed

Bulk property requests crashed the process with `STATUS_HEAP_CORRUPTION` (`0xC0000374`).
`IPortableDevicePropVariantCollection::Add` takes over the string of the value it receives,
so object ids built in a Rust buffer were freed twice. Ids are now allocated with
`CoTaskMemAlloc` (commit `fix(mtp): heap corruption in bulk property requests`).

## Not tested

- Opening the phone while it is locked, before the "File transfer" choice, or before the
  "Allow access to data" prompt is accepted (the phone was already authorised).
- A cable pulled in the middle of a large file: the pull happened while opening a small one.
  The read-error path is covered by unit tests, not on the device.
- A full import of all 78 GB in one run.
- Other phones (Samsung, Pixel) and other Windows PCs.

## Known limits of the prototype

- The second hash reads the temporary file back, possibly from the operating system cache: it
  catches errors in our copy, not a disk that loses data after the write.
- MTP dates have no time zone: they are kept as the phone's wall-clock time.
- After a reconnection the folder is listed again, because WPD object ids may change. With
  large folders this takes minutes (cold listing).

## What M1 and M4 need from this

1. Use bulk property requests; fall back to one request per file only when the driver lacks
   them.
2. The first scan of a phone takes about a minute per 6000 files, and again after every
   reconnection. The import wizard must show it is working (a growing count, "the phone is
   preparing the list of photos") rather than look frozen.
3. After a reconnection, list again only the folders that still have files to copy.
4. WhatsApp `Private` and `Sent`: decide whether to import them despite `.nomedia`.
   `Private` holds most received photos. `Sent` holds copies of photos the user sent, which
   WhatsApp recompresses: they differ byte by byte from the camera originals, so
   de-duplication by hash does not catch them.
5. Keep collecting HRESULTs per scenario on more phones; `0x8007001F` is the one seen on
   disconnection.

## Protocol

Every command opens the phone read-only.

| # | What | Command |
|---|------|---------|
| 1 | Device and storages | `photocoop mtp devices` |
| 2 | Browse | `photocoop mtp ls`, `photocoop mtp ls DCIM/Camera` |
| 3 | Listing speed, bulk | `photocoop mtp scan` |
| 4 | Listing speed, per file | `photocoop mtp scan --props per-object` |
| 5 | Copy photos | `photocoop mtp pull DCIM/Camera --dest <tmp> --limit 100 --newest` |
| 6 | Raw phone speed | same as 5 with `--dry-run` |
| 7 | Many small files | `photocoop mtp pull "<WhatsApp Images>/Private" --dest <tmp> --limit 200 --newest` |
| 8 | Large videos | covered by 5 and the 400-file run (files >= 10 MB) |
| 9 | Screen locked during a copy | long `pull`, phone locked |
| 10 | Cable pulled during a copy | long `pull`, unplug, plug in again after 10 s |
| 11 | Interrupted run | kill `pull`, run it again |
| 12 | Integrity of a rerun | run 5 again on the same destination |
