# M4 results: albums, filters and freeing space on the phone

The gallery now filters by place, keeps albums as real folders of the archive, and frees space
on the phone by deleting files that are safe in the archive (see "Albums, filters and freeing
space (M4)" in `docs/design.md`). The automated tests are in
`crates/photocoop-core/src/album.rs` (hard links, copies on a disk without them, names,
removing never touches the month folders nor the only copy, the folders are the truth),
`crates/photocoop-core/src/free.rs` (only files copied as they are now, recent and WhatsApp
files stay, a missing or damaged copy keeps the file, a file changed on the phone stays, a
phone that goes away or is away at the start, stop and resume, a log that cannot be written),
`crates/photocoop-session/src/tests.rs` and `crates/photocoop-mtp/src/hresult.rs`. 154 tests
in all.

This file reports the manual tests on Windows 11 on 10 and 11 December 2026, each in a separate
profile (`APPDATA` and `LOCALAPPDATA` pointed to a scratch folder, so the real settings and
index were not touched).

## Albums and filters

The made-up archive of M3 (73 files with places in Tuscany), in a development build.

| Test | Result |
|---|---|
| Filters "Con luogo" and "Senza luogo" | combine with the other filters and with years, months and days |
| Tab "Album" with no album, "Nuovo album" | the dialog says which folder it becomes; an empty album offers "Scegli le foto", which leads to the gallery and back |
| "Seleziona" 3 photos, add them to the album | `Album/Mare 2026/` holds hard links: the same file id as the month folder, 2 links |
| "Aggiungi all'album…" from the gallery, to a new album | "Aggiunte 3 foto all'album «Gita a Siena»"; photos already there are counted apart |
| "Aggiungi all'album…" from the viewer | the viewer stays open; the details list both albums of the photo |
| Rename to a name in use | "C'è già un album con questo nome"; renaming to a new name moves the folder |
| Take a photo out, delete an album | each asks first and says the photos stay in the archive; the month folders still hold 73 files |
| Esc in a dialog over the viewer | closes the dialog only; the arrows do not move the viewer behind it |

## Freeing space, with a phone in memory

A development build with `PHOTOCOOP_DEMO_PHONE` (20 generated files: camera photos of several
months, 3 from the last days, 3 WhatsApp pictures) and `PHOTOCOOP_DEMO_UNPLUG`, which makes the
phone go away during the deletion and come back after a few tries.

| Test | Result |
|---|---|
| "Libera spazio sul telefono…" before copying | nothing to free; "copiali" opens the phone's files with "solo da copiare" |
| After copying the 20 files, from the summary | 14 files, 373 KB; 3 recent and 3 WhatsApp files stay |
| Keep "nessuna", then WhatsApp too | 17, then 20 files |
| The confirmation dialog | "Cancella" works only after "Ho capito"; Esc closes it |
| The phone goes away while deleting | the run pauses, waits, goes on by itself: 14 deleted, the log lists them |
| A damaged copy in the archive, then "Ferma" during the pause and "Continua" | 12 deleted, 1 kept: "la copia nell'archivio non è integra" |

## Freeing space on the real phone

Xiaomi POCO X6 Pro 5G, Android 14, with a test archive in a scratch folder. Three throwaway
photos were taken for the test and copied into the test archive alone.

1. `photocoop free --plan --keep-days 0 --whatsapp` over the whole phone (17,976 files)
   proposed only those 3 photos. In the app, "Tieni le foto degli ultimi 30 giorni" proposed
   none (they were new); "nessuna" proposed the 3, 11 MB.
2. **10 December.** The first two photos were deleted from the phone, but the log said
   "LASCIATO": after each deletion the app reads the file again to make sure it is gone, and
   the phone answered with MTP code `0x80042009` (Invalid_ObjectHandle), which the app did not
   know. While deleting the third photo the phone stopped answering, and the screen said "Il
   telefono si è scollegato" although the cable was in. After the cable was unplugged and
   plugged in again, the app found the phone again; it had been told to stop, so it stopped.
   Nothing was half deleted.
3. **11 December**, after the fixes below. The third photo was deleted in 1 second; the log
   says "CANCELLATO", and the deletion is in the index. Read again with `photocoop mtp ls`, the
   phone no longer has any of the 3 photos; the archive has all 3.
4. Right after the deletion the phone did not open again: opening timed out after 30 s, again
   and again for at least 2 minutes. It answered again later.

Two checks that delete nothing then showed what the hang is not:

- both connections open at the same time, the read one and the one for writing, listing
  folders through the first, then closed: the phone opened again at once;
- a program ended with both connections still open, as when the app is killed: the phone
  opened again at once.

So on this phone the hang follows the deletion itself. The cause is not known (the phone's
MTP service after a deletion is the likely place). The app copes with it: it pauses, says the
phone does not answer and what to do, and goes on when the phone is back.

## Bugs found and fixed

1. On the real phone, the check after a deletion did not understand `0x80042009`: the
   2 deleted photos were logged as kept, and not recorded as deleted in the index. MTP response
   codes passed on by Windows as `0x8004xxxx` are now classified: an invalid object handle
   means the file is gone; the codes for access refused and for a busy device are
   understood too.
2. The pause said the phone was disconnected when it did not answer. It now says "Il telefono
   non risponde", suggests unlocking it and then unplugging and plugging the cable in again,
   and the log writes the error that started the pause.
3. While deleting, the screen still asked the phone for the thumbnail of the file being
   deleted. Nothing else is read from the phone now. This was a suspect for the hang; the run
   of 11 December hung after the deletion without it, so it was not the cause.
4. With the phone in memory: "Ferma" during a pause and then "Continua" while the phone was
   still away failed at once. The run now waits for the phone from the start too.
5. Long paths went past the edge of the dialogs; the path of the log too.
6. Albums: "Album\….", with a double full stop, in the new album dialog; "1 ci sono già"
   instead of "1 c'è già"; album cards not aligned; a click on the album link in the viewer,
   for the album already open, left the viewer open; after creating an album, its screen
   opened before the list of albums was read again.
7. `photocoop free --plan -v` mixed the files of different months; it now groups them by
   month.

## Not tested

- Albums on a disk without hard links (exFAT), by hand: only the automated test.
- Freeing space on the real phone with many files, videos or WhatsApp files; other phones.
- "Apri l'elenco", which opens the log in the system's text editor.
- English texts.

## Dependencies added

None.

## Known limits

- On the phone tested, MTP stops answering after deleting, until the cable is unplugged and
  plugged in again or for a while; see above.
- The file on the phone is checked by name, size and date before deleting it; its content is
  not read again. The copy in the archive is checked by its BLAKE3 hash.
- Files deleted over MTP do not go to the phone's bin (the Gallery's "recently deleted"): they
  are gone from the phone for good. The confirmation dialog says so.
- An album on NTFS holds hard links: the album file and the month file are the same file, so a
  program that edits a photo in place (not a copy) changes it in both places.
- The logs of freeing space are never removed; past runs can be read only in the `logs` folder.
