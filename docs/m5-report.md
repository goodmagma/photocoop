# M5 results: Linux and macOS builds, updates, licence and CI

PhotoCoop now builds and passes its tests on Windows, Linux and macOS, updates itself from
GitHub Releases as Screencup does, has an "Informazioni" dialog, and is released under the
MIT licence (see "Platforms, updates and releases (M5)" in `docs/design.md`). Phones on Linux
and macOS are left for M6.

## Automated checks

155 tests. The new one checks the time zone of Linux and macOS: the CI runs the tests there
with `TZ=America/New_York` and expects UTC-5 in January and UTC-4 in July.

The first CI run, on 11 December 2026, on `m5-piattaforme` before the updater: `cargo fmt`,
`cargo clippy -- -D warnings` and `cargo test` passed on `ubuntu-24.04` and `macos-latest`
(14 minutes each) and on `windows-latest`.

## Manual tests

On Windows 11, in a development build with a separate profile and the made-up archive.

| Test | Result |
|---|---|
| The `i` in the top bar | "Informazioni su PhotoCoop": version 0.0.1, "Pagina GitHub", "Licenze", "Verifica aggiornamenti", "Cerca gli aggiornamenti da solo" (ticked), "© 2026 goodmagma · Licenza MIT" |
| "Verifica aggiornamenti" before any release | "Non riesco a verificare gli aggiornamenti: GitHub non risponde." |
| The automatic check | runs 15 s after start; with no release it only writes a line to the log |
| Untick and tick the box | `"updates": false`, then `true`, in `settings.json` |
| A made-up release 9.9.9, served on this computer and signed with a throwaway key | the blue "Aggiorna e riavvia" button in the top bar, "È disponibile PhotoCoop 9.9.9" as its tooltip; the dialog offers "Installa la versione 9.9.9" |
| Installing it, with no installer to download | "Aggiornamento non riuscito: `Download request failed with status: 404 Not Found`"; the app keeps running |
| The real public key in `tauri.conf.json` | the app starts and checks GitHub |
| The licences next to the app | `LICENSE.txt`, `THIRD-PARTY-NOTICES.md` and `THIRD-PARTY-LICENSES.txt` in the `licenses` folder of the build |

## Bugs found and fixed

1. With a long archive path, "Aggiungi foto" broke onto two lines in the top bar. The buttons
   of the top bar now stay on one line and the path gives way.

## Not tested

- A real release and an update installed from it: no version has been tagged yet, so the
  release workflow has not run.
- The app opened by hand on Linux and macOS: the CI compiles it and runs the tests there, but
  makes no installer. Rust is not installed in the WSL of this computer.
- "Pagina GitHub" and "Licenze", which open the browser and the file manager.
- English texts.

## Dependencies added

- `tauri-plugin-updater` 2, with what it needs to download and check the updates.
- `libc` 0.2, on Linux and macOS only (it was already there through GTK).
- No new JavaScript package.

## Known limits

- The installers are not signed: Windows SmartScreen and macOS Gatekeeper warn the first
  time, and the release notes say how to go on.
- Linux and macOS cannot open a phone yet (M6), and have no thumbnails for videos.
- The update check tells GitHub the computer's IP address, as any download does. It can be
  turned off in "Informazioni".
- The updater key lives on the developer's computer and in the repository secrets: if it is
  lost, the installed copies can no longer be updated automatically.
