# Settings, languages and dark theme: report

Before the first release, PhotoCoop got a Settings dialog, four more languages and a dark
theme. Design notes are in [`design.md`](design.md), section "Settings, languages and themes".

## What was done

- **Settings dialog**: the gear in the top bar, next to "Informazioni". It holds the language,
  the look (automatic, light, dark), the map and the automatic check for updates. The last two
  were already in the map screen and in "Informazioni", and stay there too.
- **Languages**: Italian, English, German, Spanish, French and Portuguese (Brazilian).
  "Automatica" takes the computer's language when PhotoCoop has it, else English. A new
  language reloads the window; during a copy or a deletion the choice is locked, with a note.
- **Dark theme**: every colour is a variable, with a dark set. "Automatico" follows Windows,
  also when Windows changes while the app is open. The title bar follows the chosen theme, and
  the window starts dark without a white flash. In the dark, the map tiles are inverted and
  turned back to their hues; the photos on the map stay as they are.
- **Plurals and units**: plural forms follow each language's rules (0 is singular in French
  and Portuguese); sizes are in Go and Mo in French.
- **Log of the space freed**: written in all six languages.

## Automated checks

| Check | Result |
| --- | --- |
| `cargo fmt --check`, `cargo clippy -D warnings` | clean |
| `cargo test --workspace` | 156 passed (core 122, mtp 11, session 20, cli 3) |
| New test `language_and_theme_are_saved` | passes: language and theme are saved, an unknown theme is refused |
| `settings.json` without a theme | loads as `auto` (test `saves_and_loads`) |
| `npx tsc --noEmit` | clean: every language has every text (typed dictionaries) |
| Placeholders such as `{n}` and `{path}` | the same in all six languages, checked by a script |
| `npm run build` | passes |

## Manual tests (Windows 11, demo archive)

| Test | Result |
| --- | --- |
| Settings dialog opens from the gear and closes with "Chiudi" | ok |
| "Chiaro" and "Scuro" change the window at once and are saved in `settings.json` | ok |
| "Automatico" with Windows in dark mode: dark page and dark title bar | ok |
| Title bar: light 0, dark 1, automatic follows Windows (read via `DwmGetWindowAttribute`) | ok |
| Dark theme on gallery, selection bar, albums, map, viewer, "Aggiungi foto" | ok |
| Map in the dark: dark tiles, readable place names, photos unchanged | ok |
| Language Deutsch, Français, Español, Português, English, back to Italiano: the window reloads in the language, months and numbers too | ok |
| No clipped button or title in gallery and "Aggiungi foto" in the six languages (checked by script) | ok |
| No errors in the console | ok |

## Not tested

- The theme on Linux and macOS: there the title bar theme is app-wide (Tauri), and only CI
  builds run there.
- The "Libera spazio" and copy screens in the new languages: they need a phone, and the
  phone was not touched. Their sentences were read in the dictionaries instead.
- Windows switching from dark to light while the app is open (the code listens for it).

## Known limits

- The four new languages were translated by AI, following the Italian and the sister app
  Screencup. A native speaker should read them before the release.
- A few sentences are built from pieces, such as "Tieni sul telefono le foto" + "degli ultimi
  7 giorni"; in some languages they read a little stiffly.
- The frontend bundle is now 603 kB (Vite warns above 500 kB). For a desktop app that loads
  from disk this does not matter.
