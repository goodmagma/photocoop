# Folders in place of albums: report

Before the first release, the albums of M4 were replaced by plain folders named by the user.
Choose some photos, put them into "Vacanze di Natale 2026", and they are there, in that folder
of the archive, and not in a year and month folder as well. Design notes are in
[`design.md`](design.md), section "Folders".

## What was done

- **Two kinds of folders**: by date (`<YYYY>/<MM>/`, filled by "Copia nell'archivio") and of
  the user (any other folder, nested ones too). The core decides what to do with each photo:
  copy it, move it inside the archive, copy it into a second folder, or leave it
  (`crates/photocoop-core/src/folders.rs`).
- **From the phone**: "Copia in una cartella…" next to "Copia nell'archivio". Photos already in
  a folder by date are moved into the chosen folder without reading the phone again; photos
  already in another folder of the user get a copy there too. The copy stays resumable: every
  file is still copied to a temporary name and checked before it takes its place.
- **In the gallery**: "Seleziona", then "Sposta in una cartella…", which also offers "Nessuna
  cartella: anno e mese" to put photos back by date. The viewer shows the folder of a photo
  and moves it.
- **Tab "Cartelle"**: every folder of the user, with a cover, the number of photos, the size,
  and "Apri la cartella".
- **Duplicates**: the gallery "Foto" and the map show each photo once; a folder shows all its
  files.
- **Index**: migration 4 drops the album tables. The archive check reads every folder alike.
- **Removed**: albums (hard links), renaming and deleting them from the app, and the choice of
  "another folder" outside the archive in the copy dialog.
- **Texts**: 46 new texts in Italian, then English, German, Spanish, French and Portuguese.

## Automated checks

| Check | Result |
| --- | --- |
| `cargo fmt --check`, `cargo clippy -D warnings` | clean |
| `cargo test --workspace` | 159 passed (core 125, mtp 11, session 20, cli 3) |
| Folder names | Windows rules, reserved names, a year alone refused, `/` and `\` make nested folders |
| Copy into a folder, with a mock phone | new files go straight into the folder; month files are moved without reading the phone; a photo in another folder gets a copy; the same photo from another phone is moved; a copy cut by an unplugged phone resumes; invalid folders are refused |
| Move in the archive | a name in use gets a number; the same content under the same name is dropped only after its hash is checked; empty month folders are removed |
| Migration 4 | the album tables go, the photos, the source files and the log of freed files stay |
| `npx tsc --noEmit` | clean: every language has every text |
| Keys, order and placeholders such as `{n}` | the same in all six languages (372 texts), checked by a script |
| `npm run build` | passes |

## Manual tests (Windows 11, demo archive and demo phone, separate profile)

| Test | Result |
| --- | --- |
| Index of M4 with an album `Album/Mare` | shows as the folder "Album › Mare"; "Foto" counts its photo once (20 of 21 files) |
| From the phone, December selected (4 new, 3 in the archive), "Copia in una cartella…" | the dialog offers "Album › Mare" and "Nuova cartella", the destination path and the free space |
| New folder "Natale: 2026" | refused while typing: the name cannot hold `: * ? " < > \|` |
| New folder "Vacanze di Natale 2026" | 4 copied, 3 moved from `2026\12`; the copy in `Album\Mare` stays. Summary: 4 copied, 3 moved, 0 problems |
| Folder screen, 2 photos, "Sposta in una cartella…", "Nessuna cartella: anno e mese" | back in `2026\12`; message "2 foto rimesse nelle cartelle per data" |
| Viewer: "Cartella" row, "Sposta in una cartella…" | the photo goes back to the folder; the row and the path follow |
| Name "2026" in the move dialog | refused with a message, nothing moved |
| Dark theme: tab "Cartelle", move dialog | ok |
| German: copy dialog and selection bar | the texts fit |
| Console | no errors |

Found and fixed during the test: a folder of one photo showed it three times as its cover.

## Not tested

- The real phone: it was not touched. The copy into a folder was tried with the demo phone
  (a local folder), and the resume after an unplug only by the automated test.
- Linux and macOS: only the CI builds.
- Old albums on a disk without hard links (exFAT): their files were copies, so they stay two
  files.

## Known limits

- The texts in German, Spanish, French and Portuguese were translated by AI. A native speaker
  should read them before the release.
- The covers in the folder dialogs come from the archive gallery; when it has not been read yet
  they show a folder icon.
- The copy dialog proposes the folder used last, even when the chosen photos are all there
  already: it says so, and "Copia" stays off until another folder is chosen.
- In the move dialog a name is checked when "Sposta" is clicked; the copy dialog checks it while
  typing.
- PhotoCoop never deletes a folder of the user, not even an empty one: that is done in Explorer.
- Copying to a folder outside the archive (e.g. a USB stick) is still in the core, but the
  window no longer offers it, to keep the choices few.
