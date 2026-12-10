# PhotoCoop

PhotoCoop is an open-source desktop app that backs up the photos and videos of an Android
phone into a tidy archive on your computer, and lets you browse and organise them there:
a gallery by date, a detail view with the place on a map, and albums.

The name comes from the chicken coop, the safe place where the hens come home. It also reads
as *co-op*, which suits an open-source project.

> **Status: early development.** Nothing here is ready for everyday use yet. The current
> milestone (M0) is a command-line prototype that reads files from a phone over USB (MTP)
> on Windows, to measure speed and stability.

## Privacy and data safety

- **Your originals are never changed or deleted without your explicit confirmation.** Files
  are removed from the phone only on request, and only once their copy in the archive has
  been verified by hash (BLAKE3).
- **Local-first.** No account, no cloud, no telemetry. The only network traffic PhotoCoop
  will ever make is downloading map tiles, from a provider you can configure.
- **Your archive is plain files.** Photos are stored as ordinary files in ordinary folders
  (`<archive>/<year>/<month>/`), and albums are real folders. The archive stays readable and
  useful without PhotoCoop.
- **Imports are resumable.** Every file is copied to a temporary name, verified, then moved
  into place. If the phone disconnects halfway, nothing is lost or left half-written.

## Planned features

1. Import from an Android phone over USB (MTP), or from a local folder.
2. Archive by date, with integrity checks and de-duplication by content.
3. Gallery, single-photo viewer with details and a mini map, map of all photos, albums,
   filters (year, origin such as camera, WhatsApp or screenshots, with or without location).
4. Free up space on the phone, only for files already copied and verified.

See [`docs/design.md`](docs/design.md) for the design and the milestones.

## Repository layout

```
crates/
  photocoop-core/   pure logic: models, sources, verified copy (no Tauri)
  photocoop-mtp/    MTP backend behind a common trait (Windows: WPD)
  photocoop-cli/    command-line tool for prototypes and debugging
```

## Building

Requires a recent stable Rust toolchain.

```sh
cargo build --release
cargo test
```

The MTP prototype (Windows only):

```sh
photocoop mtp devices                       # phones connected over USB
photocoop mtp scan                          # count files in the usual Android folders
photocoop mtp ls DCIM/Camera                # list a folder
photocoop mtp pull DCIM/Camera --dest D:\test --limit 50
```

The phone is opened read-only: the prototype never writes to it or deletes from it.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
