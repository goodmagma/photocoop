# M0 report: MTP on Windows (WPD)

Goal of M0: find out, with real numbers, whether Windows Portable Devices is good enough to
import photos from an Android phone, or whether we need a fallback (ADB).

Status: **prototype ready, measurements pending** (they need the phone).

## Setup

- PC: Windows 11, USB port: _to fill_ (USB 2 or 3), cable: _to fill_
- Phone: _model, Android version_, USB mode "File transfer"
- Build: `cargo build --release`, binary `target/release/photocoop.exe`
- Destination of test copies: a temporary folder outside the repository

## Protocol

Every command opens the phone read-only. Nothing is written to it or deleted from it.

| # | What | Command | Measure |
|---|------|---------|---------|
| 1 | Phone locked, then unlocked with "File transfer" | `photocoop mtp devices` | message when locked; model, serial, storages, bulk support |
| 2 | Browse | `photocoop mtp ls`, `photocoop mtp ls DCIM/Camera` | objects/s for one folder |
| 3 | Listing speed, bulk | `photocoop mtp scan` | files per folder, objects/s |
| 4 | Listing speed, per file | `photocoop mtp scan --props per-object` | objects/s, compared with 3 |
| 5 | Copy photos | `photocoop mtp pull DCIM/Camera --dest <tmp> --limit 100 --newest` | MB/s, files/s by size |
| 6 | Raw phone speed | same as 5 with `--dry-run` | MB/s without writing to disk |
| 7 | Copy WhatsApp | `photocoop mtp pull "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images" --dest <tmp> --limit 200` | files/s for small files |
| 8 | Large videos | `pull` on a folder with videos, `--limit 5` | MB/s for files over 10 MB |
| 9 | Screen locks during a copy | start 5, lock the phone, wait 2 minutes | does the copy continue? errors? |
| 10 | Cable pulled during a copy | start 8, unplug in the middle, plug in again after 10 s | error kind and HRESULT, reconnection, no partial file |
| 11 | Interrupted run | Ctrl+C during 5, then run 5 again | resumes: files already copied are skipped, no `.part` left |
| 12 | Integrity | run 5 again on the same destination | all "already copied" |

## Results

_To fill after the tests._

### Listing

| Folder | Files | Bulk objects/s | Per-file objects/s |
|--------|-------|----------------|--------------------|

### Copy

| Test | Files | Size | MB/s | Files/s |
|------|-------|------|------|---------|

### Stability

| Scenario | What happened | HRESULT | Handled? |
|----------|---------------|---------|----------|

## Known limits of the prototype

- The second hash reads the temporary file back, possibly from the operating system cache: it
  catches errors in our copy, not a disk that loses data after the write.
- MTP dates have no time zone: they are kept as the phone's wall-clock time.
- After a reconnection the folder is listed again, because WPD object ids may change.
- If WhatsApp `Sent` folders contain `.nomedia` (test 3 shows it), they are skipped by default
  (see `ScanRules`). Whether to import them is a decision for M1.

## Decision

_Go / no-go for WPD, and what M1 and M4 need from these results._
