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
    "network", "damagedDownload", "noBin", "notDeleted", "copyGone",
    "unsupported", "tooBig", "cancelled", "destinationFull", "destination", "folderEmpty", "folderTooLong",
    "folderCharacter", "folderDot", "folderReserved", "folderYear", "noPlaces", "other",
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
  /** Whether the photos of the archive are read for the search by description. */
  search: boolean;
  searchPaused: boolean;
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
  /** Its files can be deleted, one at a time: there is a bin to put them in. */
  canDelete: boolean;
}

/** Mirrors `Town` in crates/photocoop-session/src/places.rs. */
export interface Town {
  name: string;
  /** The province of an Italian town, two letters. */
  province: string | null;
  /** ISO 3166 code, two letters. */
  country: string;
}

/** A file that has a place. */
export interface Place {
  id: number;
  lat: number;
  lon: number;
  /** Null far from any town. */
  town: Town | null;
}

/** The places of a source or of the archive, as far as they are known. */
export interface PlacesInfo {
  places: Place[];
  /** Files whose place is not known yet. Those in neither list have none. */
  unread: number[];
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
  /** It was there, and the user deleted it: it is not offered as new. */
  discarded: boolean;
  /** In the archive: whether it is known where it was taken. */
  place: boolean;
  /** In the archive: the same photo is in another folder too, and shown as that file among all photos. */
  duplicate: boolean;
}

/** Still to be copied: neither in the archive nor deleted from it by the user. */
export const isNew = (item: Item) => !item.archived && !item.discarded;

/** What choosing many files at once takes: those deleted from the archive only when there are no others. */
export function pickable<T>(files: T[], discarded: (file: T) => boolean): T[] {
  const kept = files.filter((f) => !discarded(f));
  return kept.length ? kept : files;
}

/** A folder of the user in the archive: any folder that is not a year or a month. */
export interface FolderInfo {
  /** Relative to the archive folder, with `/` between its parts. */
  path: string;
  /** The files of the gallery in it, newest first. */
  ids: number[];
}

export interface Moved {
  moved: number;
  already: number;
  failed: number;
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
  town: Town | null;
  durationMs: number | null;
  /** In the archive: how many more files have the same content. */
  copies: number;
  /** In the archive: it was deleted from the phone to free space. */
  freed: boolean;
}

/** Into the archive: by date, or into `folder`, a folder of the user. */
export interface DestRequest {
  kind: "archive";
  splitByDate: boolean;
  folder: string | null;
}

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
  /** Moved from the year and month folders into the folder of the user. */
  moved: number;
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
  /** Deleted from the archive by the user. */
  discarded: FreeCount;
  archive: string;
}

/** What deleting the files chosen from the phone would do. */
export interface DeleteInfo {
  files: number;
  bytes: number;
  /** Those with no copy in the archive, all of them when it cannot be looked at: lost for good. */
  lost: number[];
  /** Whether the archive could be looked at; when it is missing it may have copies all the same. */
  archive: ArchiveStatus["state"];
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

/** Mirrors `ListingStep` in crates/photocoop-session/src/lib.rs: the folder being listed. */
export interface ListingStep {
  /** Where its files come from, as an index in `byOrigin`: the places are read in order. */
  place: number;
  /** How many folders with files were met in this place, this one included. */
  folder: number;
  /** Files read of those in the folder: 0 of 0 while they are counted. */
  done: number;
  total: number;
}

/** Mirrors `SearchStatus` in crates/photocoop-session/src/search.rs. */
export interface SearchStatus {
  state:
    | "unsupported"
    | "off"
    | "downloading"
    | "noModel"
    | "waiting"
    | "reading"
    | "paused"
    | "busy"
    | "battery"
    | "failed"
    | "done";
  /** Photos and videos looked at, of `total` in the archive. */
  seen: number;
  total: number;
  /** Those there is no picture of. */
  without: number;
  /** Seconds left of the download, or of the photos, once it can be told. */
  left: number | null;
  /** Bytes on the disk. */
  bytes: number;
  /** Bytes of the model still to download, of `model` in all. */
  missing: number;
  model: number;
  /** The processor does the work: it takes longer. */
  slow: boolean;
  error: UiError | null;
}

/** Mirrors `Found` in crates/photocoop-session/src/find.rs: what a description found. */
export interface Found {
  /** The files analysed so far, the closest to the description first. */
  ids: number[];
  /** How many of them, from the first, are far closer than the others. */
  clear: number;
}

/** Mirrors `Event` in crates/photocoop-session/src/lib.rs. */
export type EngineEvent =
  | {
      type: "listingProgress";
      session: number;
      found: number;
      byOrigin: [number, number, number, number];
      step: ListingStep | null;
      listed: boolean;
    }
  | { type: "listingArchive"; session: number; checked: number; total: number | null }
  | { type: "listingDone"; session: number; count: number; warning: UiError | null }
  | { type: "listingFailed"; session: number; error: UiError }
  | { type: "itemsChanged"; session: number }
  | { type: "searchProgress"; status: SearchStatus }
  | { type: "placesProgress"; session: number; done: number; total: number }
  | { type: "placesDone"; session: number; error: UiError | null }
  | { type: "archiveChecking"; session: number; checked: number; total: number }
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
  /** Looks for the archive whose disk was away: "ready" once it is back, maybe at another path. */
  findArchive: () => invoke<ArchiveStatus>("find_archive"),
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
  places: (session: number) => invoke<PlacesInfo>("places", { session }),
  /** Reads where the files of a phone or a folder were taken; events tell how it goes. */
  readPlaces: (session: number) => invoke<void>("read_places", { session }),
  setMap: (on: boolean) => invoke<Settings>("set_map", { on }),
  setUpdates: (on: boolean) => invoke<Settings>("set_updates", { on }),
  searchStatus: () => invoke<SearchStatus>("search_status"),
  /** On, the model is downloaded if it is not there: ask the user first. */
  setSearch: (on: boolean) => invoke<Settings>("set_search", { on }),
  pauseSearch: (paused: boolean) => invoke<Settings>("pause_search", { paused }),
  /** Turns the search off and deletes its model and what it saw. */
  removeSearch: () => invoke<Settings>("remove_search"),
  /** The files of the gallery that show what the text describes. */
  find: (session: number, text: string) => invoke<Found>("find_photos", { session, text }),
  /** `auto` or a language code; the page must reload to show it. */
  setLanguage: (language: string) => invoke<Settings>("set_language", { language }),
  setTheme: (theme: string) => invoke<Settings>("set_theme", { theme }),
  /** The bytes of the cache: thumbnails, places and map tiles. */
  cacheSize: () => invoke<number>("cache_size"),
  /** Empties the cache; answers the bytes freed. */
  clearCache: () => invoke<number>("clear_cache"),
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
  folders: () => invoke<FolderInfo[]>("folders"),
  moveToFolder: (session: number, ids: number[], folder: string | null) =>
    invoke<Moved>("move_to_folder", { session, ids, folder }),
  deletePhoto: (session: number, id: number) => invoke<void>("delete_photo", { session, id }),
  takeBack: () => invoke<void>("take_back"),
  openArchiveFolder: (folder: string) => invoke<void>("open_archive_folder", { folder }),
  planFree: (request: FreeRequest) => invoke<FreeInfo>("plan_free", { request }),
  startFree: (request: FreeRequest) => invoke<void>("start_free", { request }),
  planDelete: (session: number, ids: number[]) => invoke<DeleteInfo>("plan_delete", { session, ids }),
  /** `lost` are the files the user was told are lost; the events are those of freeing space. */
  startDelete: (session: number, ids: number[], lost: number[]) =>
    invoke<void>("start_delete", { session, ids, lost }),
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
