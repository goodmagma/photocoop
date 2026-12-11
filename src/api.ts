/** The backend: commands and events of src-tauri/src/lib.rs, typed. */
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { t, type Key } from "./i18n";

/** Mirrors `UiError` in crates/photocoop-session/src/error.rs. */
export interface UiError {
  code: string;
  detail: string;
}

/** The message of an error, in the user's words. */
export function errorText(error: unknown): string {
  const code = (error as UiError)?.code;
  const key = `error.${code}` as Key;
  return code && key in errorKeys ? t(key) : t("error.other");
}

export function errorDetail(error: unknown): string {
  if (typeof error === "string") return error;
  return (error as UiError)?.detail ?? String(error);
}

const errorKeys: Record<string, true> = Object.fromEntries(
  [
    "phoneGone", "phoneLocked", "timeout", "busy", "notFound", "io", "index", "noPhone", "noArchive",
    "archiveMissing", "driveRoot", "insideSource", "notEnoughSpace", "noSession", "copyRunning",
    "unsupported", "tooBig", "cancelled", "destinationFull", "destination", "albumExists", "albumEmpty",
    "albumTooLong", "albumCharacter", "albumDot", "albumReserved", "other",
  ].map((c) => [`error.${c}`, true]),
);

export interface Settings {
  archive: string | null;
  language: string;
  splitByDate: boolean;
  whatsapp: boolean;
  /** Whether the map may be downloaded; null until the user is asked. */
  map: boolean | null;
  mapTiles: string | null;
  /** Whether to look for a new version on GitHub at start and every few hours. */
  updates: boolean;
  /** `auto` (the system's), `light` or `dark`. */
  theme: string;
}

/** Mirrors `AboutInfo` in src-tauri/src/about.rs. */
export interface AboutInfo {
  version: string;
  repository: string;
}

/** Mirrors `UpdateInfo` in src-tauri/src/updater.rs. */
export interface UpdateInfo {
  version: string;
  notes: string | null;
}

/** A newer version found by the background check (src-tauri/src/updater.rs). */
export const onUpdateAvailable = (handler: (info: UpdateInfo) => void): Promise<UnlistenFn> =>
  listen<UpdateInfo>("update-available", (e) => handler(e.payload));

export interface ArchiveStatus {
  path: string | null;
  state: "unset" | "ready" | "missing";
  free: number | null;
  files: number | null;
}

export type PhoneState =
  | { state: "none" }
  | { state: "locked"; label: string }
  | { state: "ready"; label: string }
  | { state: "error"; error: UiError };

export interface SessionInfo {
  session: number;
  kind: "phone" | "folder" | "archive";
  label: string;
  /** The archive is being checked against its folder: an `archiveChecked` event follows. */
  checking: boolean;
}

/** A file of the archive with a place. */
export interface Place {
  id: number;
  lat: number;
  lon: number;
}

export type Origin = "camera" | "whatsapp" | "screenshot" | "other";

export interface Item {
  id: number;
  name: string;
  folder: string;
  kind: "photo" | "video";
  origin: Origin;
  sent: boolean;
  /** Wall-clock seconds, see format.ts. */
  taken: number | null;
  hasTime: boolean;
  dateSource: "exif" | "filename" | "video" | "modified" | null;
  size: number;
  archived: string | null;
  /** In the archive: whether it is known where it was taken. */
  place: boolean;
}

/** An album of the archive: a folder `Album\<name>`. */
export interface AlbumInfo {
  id: number;
  name: string;
  /** The files of the gallery in it. */
  ids: number[];
}

export interface AlbumList {
  albums: AlbumInfo[];
  /** The disk of the archive has hard links: albums take no extra space. */
  links: boolean;
  /** The folder of the albums. */
  folder: string;
}

export interface AlbumAdded {
  added: number;
  /** Of those, added as copies. */
  copied: number;
  already: number;
  failed: number;
}

export interface AlbumRemoved {
  removed: number;
  /** Left in the album folder: found nowhere else in the archive. */
  kept: number;
  folderLeft: boolean;
}

export interface Details {
  taken: number | null;
  offset: number | null;
  hasTime: boolean;
  dateSource: Item["dateSource"];
  make: string | null;
  model: string | null;
  width: number | null;
  height: number | null;
  latitude: number | null;
  longitude: number | null;
  durationMs: number | null;
}

export type DestRequest = { kind: "archive"; splitByDate: boolean } | { kind: "folder"; path: string };

export interface PlanInfo {
  files: number;
  bytes: number;
  already: number;
  free: number | null;
  needed: number;
  fits: boolean;
  destination: string;
}

export interface FailedFile {
  name: string;
  folder: string;
  reason: "notFound" | "changed" | "unreadable" | "verification" | "write";
  detail: string;
}

export interface CopySummary {
  copied: number;
  bytesCopied: number;
  already: number;
  failed: FailedFile[];
  reconnections: number;
  waitedMs: number;
  stopped: UiError | null;
  destination: string;
}

/** What stays on the phone when freeing space: the files of the last days, WhatsApp. */
export interface FreeRequest {
  /** 0 keeps none. */
  keepDays: number;
  whatsapp: boolean;
}

export interface FreeCount {
  files: number;
  bytes: number;
}

/** What freeing space would delete, and what stays on the phone. */
export interface FreeInfo {
  files: number;
  bytes: number;
  /** `2025-03`, or null for files without a date; oldest first. */
  months: { month: string | null; files: number; bytes: number }[];
  recent: FreeCount;
  whatsapp: FreeCount;
  notArchived: FreeCount;
  archive: string;
}

export interface KeptFile {
  name: string;
  folder: string;
  reason: "copyMissing" | "copyDamaged" | "changed" | "failed";
  detail: string;
}

export interface FreeReport {
  deleted: number;
  bytes: number;
  /** No longer on the phone. */
  gone: number;
  kept: KeptFile[];
  /** Still to do when it stopped early. */
  left: number;
  stopped: UiError | null;
  /** The text file listing what was deleted. */
  log: string;
  archive: string;
}

/** Mirrors `Event` in crates/photocoop-session/src/lib.rs. */
export type EngineEvent =
  | {
      type: "listingProgress";
      session: number;
      found: number;
      byOrigin: [number, number, number, number];
      folderDone: number;
      folderTotal: number;
    }
  | { type: "listingArchive"; session: number; checked: number }
  | { type: "listingDone"; session: number; count: number; warning: UiError | null }
  | { type: "listingFailed"; session: number; error: UiError }
  | { type: "itemsChanged"; session: number }
  | { type: "archiveChecking"; session: number; checked: number }
  | { type: "archiveChecked"; session: number; changed: boolean; warning: UiError | null }
  | { type: "copyFile"; index: number; total: number; id: number | null; name: string }
  | { type: "copyBytes"; done: number; total: number }
  | { type: "copyWaiting"; error: UiError }
  | { type: "copyRelisting" }
  | { type: "copyResumed" }
  | { type: "copyDone"; summary: CopySummary }
  | { type: "copyFailed"; error: UiError }
  | { type: "freeFile"; index: number; total: number; id: number | null; name: string }
  | { type: "freeProgress"; done: number; total: number; freed: number }
  | { type: "freeWaiting"; error: UiError }
  | { type: "freeResumed" }
  | { type: "freeDone"; summary: FreeReport }
  | { type: "freeFailed"; error: UiError };

export const onEngine = (handler: (e: EngineEvent) => void): Promise<UnlistenFn> =>
  listen<EngineEvent>("engine", (e) => handler(e.payload));

export const api = {
  settings: () => invoke<Settings>("get_settings"),
  archiveStatus: () => invoke<ArchiveStatus>("archive_status"),
  setArchive: (path: string) => invoke<ArchiveStatus>("set_archive", { path }),
  pickFolder: (title: string, start?: string | null) =>
    invoke<string | null>("pick_folder", { title, start: start ?? null }),
  phoneStatus: () => invoke<PhoneState>("phone_status"),
  openPhone: (whatsapp: boolean, whatsappSent: boolean) =>
    invoke<SessionInfo>("open_phone", { whatsapp, whatsappSent }),
  openFolder: (path: string) => invoke<SessionInfo>("open_folder", { path }),
  closeSession: () => invoke<void>("close_session"),
  openArchive: () => invoke<SessionInfo>("open_archive"),
  items: (session: number) => invoke<Item[]>("items", { session }),
  places: (session: number) => invoke<Place[]>("places", { session }),
  setMap: (on: boolean) => invoke<Settings>("set_map", { on }),
  setUpdates: (on: boolean) => invoke<Settings>("set_updates", { on }),
  /** `auto` or a language code; the page must reload to show it. */
  setLanguage: (language: string) => invoke<Settings>("set_language", { language }),
  setTheme: (theme: string) => invoke<Settings>("set_theme", { theme }),
  aboutInfo: () => invoke<AboutInfo>("about_info"),
  openRepository: () => invoke<void>("open_repository"),
  openLicenses: () => invoke<void>("open_licenses"),
  /** `null` when this is the latest version. */
  checkUpdate: () => invoke<UpdateInfo | null>("check_update"),
  installUpdate: () => invoke<void>("install_update"),
  details: (session: number, id: number) => invoke<Details>("details", { session, id }),
  planCopy: (ids: number[], dest: DestRequest) => invoke<PlanInfo>("plan_copy", { ids, dest }),
  startCopy: (ids: number[], dest: DestRequest) => invoke<void>("start_copy", { ids, dest }),
  cancelCopy: () => invoke<void>("cancel_copy"),
  openPath: (path: string) => invoke<void>("open_path", { path }),
  openFile: (session: number, id: number) => invoke<void>("open_file", { session, id }),
  revealFile: (session: number, id: number) => invoke<void>("reveal_file", { session, id }),
  openMapCopyright: () => invoke<void>("open_map_copyright"),
  albums: (session: number) => invoke<AlbumList>("albums", { session }),
  createAlbum: (session: number, name: string) => invoke<number>("create_album", { session, name }),
  addToAlbum: (session: number, album: number, ids: number[]) =>
    invoke<AlbumAdded>("add_to_album", { session, album, ids }),
  removeFromAlbum: (session: number, album: number, ids: number[]) =>
    invoke<AlbumRemoved>("remove_from_album", { session, album, ids }),
  renameAlbum: (session: number, album: number, name: string) => invoke<void>("rename_album", { session, album, name }),
  deleteAlbum: (session: number, album: number) => invoke<AlbumRemoved>("delete_album", { session, album }),
  openAlbumFolder: (session: number, album: number) => invoke<void>("open_album_folder", { session, album }),
  planFree: (request: FreeRequest) => invoke<FreeInfo>("plan_free", { request }),
  startFree: (request: FreeRequest) => invoke<void>("start_free", { request }),
  cancelFree: () => invoke<void>("cancel_free"),
  openFreeLog: () => invoke<void>("open_free_log"),
};

const thumbBase = convertFileSrc("", "thumb");
const previewBase = convertFileSrc("", "preview");
const videoBase = convertFileSrc("", "video");

/** Address of the thumbnail of file `id` of source `session`. */
export const thumbUrl = (session: number, id: number) => `${thumbBase}${session}-${id}`;
export const previewUrl = (session: number, id: number) => `${previewBase}${session}-${id}`;
export const videoUrl = (session: number, id: number) => `${videoBase}${session}-${id}`;
/** Address of the map tiles, for Leaflet. */
export const tileTemplate = `${convertFileSrc("", "tile")}{z}/{x}/{y}`;
