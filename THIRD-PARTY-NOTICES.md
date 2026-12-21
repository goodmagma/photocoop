# Third-party notices

PhotoCoop is released under the MIT License (see `LICENSE`). It is built with the open-source
libraries below, which keep their own licences.

## Libraries compiled into PhotoCoop

All of them are under permissive licences: MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0,
CC0 or CDLA-Permissive-2.0. The main ones are:

- Tauri: MIT or Apache-2.0
- rusqlite, with SQLite compiled in: MIT; SQLite is in the public domain
- BLAKE3: CC0-1.0, Apache-2.0 or Apache-2.0 with LLVM exception
- nom-exif: MIT
- windows (Windows Portable Devices, Shell, WIC): MIT or Apache-2.0
- ureq, to download map tiles and the model of the search: MIT or Apache-2.0; rustls: Apache-2.0, ISC or MIT;
  aws-lc-rs and aws-lc-sys: ISC, Apache-2.0, MIT, BSD-3-Clause
- React: MIT
- Leaflet: BSD-2-Clause
- supercluster and kdbush: ISC
- Lucide icons: ISC

The full list, with every library's version, licence and licence text, is in
`licenses/THIRD-PARTY-LICENSES.txt` in the installation folder. The build generates it with
`scripts/collect-licenses.mjs`.

Some of the Rust crates (cssparser, selectors, dtoa-short, option-ext) are under the Mozilla
Public License 2.0. PhotoCoop uses them unmodified, and their source is available on crates.io.

## Search by description (Windows)

The program that runs the model, `helper\photocoop-search.exe`, is part of PhotoCoop. Compiled into
it, among the libraries of the full list:

- ONNX Runtime, by Microsoft: MIT; used through ort: MIT or Apache-2.0
- tokenizers, by Hugging Face: Apache-2.0

Next to it, in the same folder, are files of Microsoft that are not open source. Their terms allow
applications to ship them:

- `directml.dll`, the DirectML Redistributable Library: "Microsoft Software License Terms, Microsoft
  DirectX Machine Learning (DirectML)" (<https://www.nuget.org/packages/Microsoft.AI.DirectML>)
- `msvcp140.dll`, `msvcp140_1.dll`, `vcruntime140.dll` and `vcruntime140_1.dll`, the Microsoft
  Visual C++ Runtime, from the files Visual Studio lists for distribution

The model is not part of PhotoCoop. When the user turns the search on and agrees, the app downloads
it from Hugging Face:

- EmbeddingGemma 2, by Google, in the ONNX version at 8 bit of
  <https://huggingface.co/onnx-community/embeddinggemma-2-ONNX>: Apache-2.0

## Names of places

The names of the towns next to the photos come from a list inside the program,
`crates/photocoop-core/data/places.bin`, made by `scripts/make-places.py` from:

- "Confini delle unità amministrative a fini statistici al 1° gennaio 2026", simplified version,
  by Istat, the Italian National Institute of Statistics (<https://www.istat.it>), under the
  Creative Commons Attribution 4.0 licence. Changed: the boundaries of the municipalities became
  a grid of cells about 100 m wide.
- The towns of GeoNames (<https://www.geonames.org>), under the Creative Commons Attribution 4.0
  licence. Changed: only the towns outside Italy with more than 500 people are kept, with their
  name, country, position and size.

The licence: <https://creativecommons.org/licenses/by/4.0/>. The data comes with no warranty.

## Map data

The map shows tiles from OpenStreetMap by default. The data is © OpenStreetMap contributors,
available under the Open Database License; the map shows this attribution. The tiles are
downloaded when the map is used, not bundled.
