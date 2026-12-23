import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronLeft,
  Download,
  Folder,
  FolderOpen,
  HardDrive,
  Images,
  Info,
  Plus,
  Settings as Gear,
  Smartphone,
} from "lucide-react";
import {
  api,
  errorText,
  onEngine,
  onUpdateAvailable,
  type ArchiveStatus,
  type CopySummary,
  type DeleteInfo,
  type DestRequest,
  type EngineEvent,
  type FolderInfo,
  type FreeInfo,
  type FreeRequest,
  type Item,
  type PlanInfo,
  type SearchStatus,
  type SessionInfo,
  type Settings,
  type UiError,
  type UpdateInfo,
} from "./api";
import { t, tn, type Key } from "./i18n";
import { Logo, useToast } from "./ui";
import { SourceScreen } from "./screens/Source";
import { ReadingScreen, type Listing } from "./screens/Reading";
import { useFind } from "./find";
import { type CheckCount, GridScreen, type GridView } from "./screens/Grid";
import { CopyDialog, CopyToFolderDialog } from "./screens/CopyDialog";
import { CopyScreen, type CopyRun } from "./screens/Copying";
import { SummaryScreen } from "./screens/Summary";
import { FreeScreen, NEW_RUN, type FreeRun } from "./screens/Free";
import { PhoneDeleteDialog, deletedText, type Removal } from "./screens/PhoneDelete";
import { AboutDialog } from "./screens/About";
import { SettingsDialog } from "./screens/Settings";
import {
  FolderHead,
  FoldersScreen,
  GalleryBar,
  MoveDialog,
  folderItems,
  folderName,
  type ViewerFolders,
} from "./screens/Folders";

/**
 * `archive`, `folders` and `folder` show the archive; the others add photos to it, and
 * `free` frees space on the phone. `start` until the app knows whether there is an archive.
 */
type Screen =
  | "start"
  | "archive"
  | "folders"
  | "folder"
  | "source"
  | "reading"
  | "grid"
  | "copy"
  | "summary"
  | "free";

const NO_LISTING: Listing = {
  found: 0,
  byOrigin: [0, 0, 0, 0],
  step: null,
  listed: false,
  archive: null,
  error: null,
};

const DEFAULT_VIEW: GridView = {
  view: "months",
  year: null,
  filters: [],
  place: "any",
  onlyNew: false,
  zoom: 140,
  focus: null,
};
const ignore = () => {};
/** How often the disk of the archive is looked for while it is not connected. */
const ARCHIVE_POLL_MS = 3000;

export function App() {
  const [screen, setScreen] = useState<Screen>("start");
  const [settings, setSettings] = useState<Settings | null>(null);
  const [archive, setArchive] = useState<ArchiveStatus | null>(null);
  const [session, setSession] = useState<SessionInfo | null>(null);
  const [whatsapp, setWhatsapp] = useState({ received: true, sent: false });
  const [listing, setListing] = useState<Listing>(NO_LISTING);
  const [items, setItems] = useState<Item[]>([]);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [view, setView] = useState<GridView>(DEFAULT_VIEW);
  /** The files to copy, into the archive by date or into a folder of the user, while the dialog asks. */
  const [copyRequest, setCopyRequest] = useState<{ ids: number[]; toFolder: boolean } | null>(null);
  const [copy, setCopy] = useState<CopyRun | null>(null);
  const [summary, setSummary] = useState<CopySummary | null>(null);
  const [toast, showToast] = useToast();
  // The archive gallery, kept open while photos are added.
  const [gallery, setGallery] = useState<SessionInfo | null>(null);
  const [galleryItems, setGalleryItems] = useState<Item[] | null>(null);
  const [checking, setChecking] = useState(false);
  /** How far the check of the archive is, once its folders were walked through. */
  const [checkCount, setCheckCount] = useState<CheckCount | null>(null);
  const [galleryView, setGalleryView] = useState<GridView>(DEFAULT_VIEW);
  const galleryRef = useRef<number | null>(null);
  const galleryScrolled = useRef(0);
  // The folders of the user, and the files chosen in the gallery to move into one.
  const [folderList, setFolderList] = useState<FolderInfo[] | null>(null);
  const [folderPath, setFolderPath] = useState<string | null>(null);
  const [folderView, setFolderView] = useState<GridView>(DEFAULT_VIEW);
  const folderScrolled = useRef(0);
  const [selecting, setSelecting] = useState(false);
  const [chosenIds, setChosenIds] = useState<Set<number>>(new Set());
  const [moving, setMoving] = useState<{ ids: number[]; fromViewer: boolean } | null>(null);
  /** Galleries whose check is over, even before they are known here. */
  const checked = useRef(new Set<number>());
  // Freeing space on the phone: what stays on it, the deletion under way, where to go back.
  const [freeRequest, setFreeRequest] = useState<FreeRequest>({ keepDays: 30, whatsapp: false });
  const [freeRun, setFreeRun] = useState<FreeRun | null>(null);
  const freeBack = useRef<Screen>("source");
  /** The files chosen to be deleted from the phone, while the dialog asks and then deletes. */
  const [removal, setRemoval] = useState<Removal | null>(null);
  /** Whether the phone open now was read with its WhatsApp files. */
  const [listedWhatsapp, setListedWhatsapp] = useState(false);
  /** Where the listing of the source leads once done. */
  const afterReading = useRef<Screen>("grid");
  const deleting = screen === "free" && freeRun !== null && !freeRun.report && !freeRun.error;
  // Updates (src-tauri/src/updater.rs): a newer version found, and the About dialog.
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [about, setAbout] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  /** How far the reading of the photos for the search by description is. */
  const [search, setSearch] = useState<SearchStatus | null>(null);
  const find = useFind(gallery?.session ?? null, search, showToast);
  /** A copy or a deletion is running: installing an update would restart in the middle. */
  const busy = screen === "copy" || deleting || !!removal?.run;

  // Listing events can arrive before `open_phone` answers: they wait here for their session.
  const sessionRef = useRef<number | null>(null);
  const gridScrolled = useRef(0);
  const early = useRef<EngineEvent[]>([]);

  const refreshArchive = useCallback(() => {
    api.archiveStatus().then(setArchive, () => {});
  }, []);

  const reloadItems = useCallback(
    (then?: (items: Item[]) => void) => {
      const wanted = sessionRef.current;
      if (wanted === null) return;
      api.items(wanted).then(
        (list) => {
          if (sessionRef.current !== wanted) return;
          setItems(list);
          then?.(list);
        },
        (e) => showToast(errorText(e)),
      );
    },
    [showToast],
  );

  /** Notes how a deletion goes: freeing space, or of the files chosen. */
  const updateRun = (update: (r: FreeRun) => FreeRun) => {
    setFreeRun((r) => r && update(r));
    setRemoval((r) => (r?.run ? { ...r, run: update(r.run) } : r));
  };

  /** Reads the files of the gallery again; resolves once they are shown. */
  const reloadGallery = useCallback(async () => {
    const wanted = galleryRef.current;
    if (wanted === null) return;
    await api.items(wanted).then(
      (list) => {
        if (galleryRef.current === wanted) setGalleryItems(list);
      },
      (e) => showToast(errorText(e)),
    );
  }, [showToast]);

  /** Reads the folders of the archive again; resolves once they are known. */
  const reloadFolders = useCallback(async () => {
    await api.folders().then(setFolderList, () => setFolderList([]));
  }, []);

  /** Opens the gallery of the archive; false when there is none to show. */
  const openGallery = useCallback(async (): Promise<boolean> => {
    try {
      const info = await api.openArchive();
      if (galleryRef.current !== info.session) {
        galleryRef.current = info.session;
        galleryScrolled.current = 0;
        setGallery(info);
        setGalleryItems(null);
        setFolderList(null);
        setChecking(info.checking && !checked.current.has(info.session));
        setCheckCount(null);
      }
      reloadGallery();
      reloadFolders();
      return true;
    } catch {
      galleryRef.current = null;
      setGallery(null);
      return false;
    }
  }, [reloadGallery, reloadFolders]);

  // Photos taken back from the Recycle Bin show up when the user comes back from there.
  useEffect(() => {
    const look = () => void api.takeBack().catch(ignore);
    window.addEventListener("focus", look);
    return () => window.removeEventListener("focus", look);
  }, []);

  useEffect(() => {
    api.settings().then((s) => {
      setSettings(s);
      setWhatsapp((w) => ({ ...w, received: s.whatsapp }));
    });
    // An event may have come first: it is newer.
    api.searchStatus().then((s) => setSearch((known) => known ?? s), ignore);
    // An external disk may have got another letter since the last time.
    const found = api.archiveStatus().then((s) => (s.state === "missing" ? api.findArchive().catch(() => s) : s));
    found.then(
      async (status) => {
        setArchive(status);
        const shown = status.state === "ready" && (await openGallery());
        setScreen((s) => (s === "start" ? (shown ? "archive" : "source") : s));
      },
      () => setScreen("source"),
    );
  }, [openGallery]);

  const handle = (e: EngineEvent) => {
    // The grid follows the places by itself: see places.ts.
    if (e.type === "placesProgress" || e.type === "placesDone") return;
    if (e.type === "searchProgress") {
      setSearch(e.status);
      return;
    }
    if (e.type === "archiveChecking") {
      if (e.session === galleryRef.current) setCheckCount({ checked: e.checked, total: e.total });
      return;
    }
    if (e.type === "archiveChecked") {
      checked.current.add(e.session);
      if (e.session !== galleryRef.current) return;
      const done = () => {
        setChecking(false);
        setCheckCount(null);
      };
      if (e.changed) {
        // The check stays on screen until the files it found are shown.
        reloadGallery().then(done);
        reloadFolders();
      } else {
        done();
      }
      if (e.warning) showToast(errorText(e.warning));
      return;
    }
    if (e.type === "itemsChanged" && e.session === galleryRef.current) {
      reloadGallery();
      reloadFolders();
      return;
    }
    if ("session" in e && e.session !== sessionRef.current) {
      if (sessionRef.current === null || e.session > sessionRef.current) {
        early.current = [...early.current.slice(-50), e];
      }
      return;
    }
    switch (e.type) {
      case "listingProgress":
        setListing((l) => ({
          ...l,
          found: e.found,
          byOrigin: e.byOrigin,
          step: e.step,
          listed: e.listed,
        }));
        break;
      case "listingArchive":
        setListing((l) => ({ ...l, archive: { checked: e.checked, total: e.total } }));
        break;
      case "listingDone":
        if (e.warning) showToast(errorText(e.warning));
        reloadItems(() => setScreen((s) => (s === "reading" ? afterReading.current : s)));
        break;
      case "listingFailed":
        setListing((l) => ({ ...l, error: e.error }));
        break;
      case "itemsChanged":
        // Told only where the marks are on screen; not when the user just deleted from here.
        reloadItems((list) => {
          const there = new Set(list.map((i) => i.id));
          setSelected((sel) => new Set([...sel].filter((id) => there.has(id))));
          if (screen === "grid" && !removal) showToast(t("grid.marksChanged"));
        });
        break;
      case "copyFile":
        setCopy((c) => c && { ...c, index: e.index, files: e.total, currentId: e.id, currentName: e.name });
        break;
      case "copyBytes":
        setCopy((c) => c && { ...c, done: e.done, total: e.total });
        break;
      case "copyWaiting":
        setCopy((c) => c && { ...c, waiting: e.error, waitingSince: c.waitingSince ?? Date.now() });
        break;
      case "copyRelisting":
        setCopy((c) => c && { ...c, relisting: true });
        break;
      case "copyResumed":
        setCopy(
          (c) =>
            c && {
              ...c,
              waiting: null,
              relisting: false,
              waitingSince: null,
              waitedMs: c.waitedMs + (c.waitingSince ? Date.now() - c.waitingSince : 0),
            },
        );
        break;
      case "copyDone":
        setSummary(e.summary);
        setScreen("summary");
        refreshArchive();
        reloadItems((list) => {
          // What is now in the archive leaves the selection.
          const archived = new Set(list.filter((i) => i.archived).map((i) => i.id));
          setSelected((sel) => new Set([...sel].filter((id) => !archived.has(id))));
        });
        break;
      case "copyFailed":
        setCopy((c) => c && { ...c, error: e.error });
        break;
      case "freeFile":
        updateRun((r) => ({ ...r, files: e.total, index: e.index, currentId: e.id, currentName: e.name }));
        break;
      case "freeProgress":
        updateRun((r) => ({ ...r, files: e.total, done: e.done, freed: e.freed }));
        break;
      case "freeWaiting":
        updateRun((r) => ({ ...r, waiting: e.error }));
        break;
      case "freeResumed":
        updateRun((r) => ({ ...r, waiting: null }));
        break;
      case "freeDone":
        updateRun((r) => ({ ...r, waiting: null, report: e.summary }));
        if (removal) {
          const { deleted, gone, kept, left, stopped } = e.summary;
          // Something went wrong: the dialog tells what stays on the phone, and why.
          if (kept.length || (stopped && stopped.code !== "cancelled")) break;
          setRemoval(null);
          showToast(left ? `${t("free.stopped")}: ${tn("free.left", left)}` : deletedText(removal.files, deleted + gone));
        }
        break;
      case "freeFailed":
        updateRun((r) => ({ ...r, error: e.error }));
        break;
    }
  };
  const handler = useRef(handle);
  handler.current = handle;

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let gone = false;
    onEngine((e) => handler.current(e)).then((u) => (gone ? u() : (unlisten = u)));
    return () => {
      gone = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let gone = false;
    onUpdateAvailable(setUpdate).then((u) => (gone ? u() : (unlisten = u)));
    return () => {
      gone = true;
      unlisten?.();
    };
  }, []);

  const installUpdate = () => {
    showToast(t("update.downloading"));
    api.installUpdate().catch((e) => showToast(t("update.failed", { error: String(e) })));
  };
  const setUpdates = (on: boolean) =>
    api.setUpdates(on).then(setSettings, (e) => showToast(errorText(e)));

  const startReading = (info: SessionInfo, then: Screen = "grid") => {
    afterReading.current = then;
    sessionRef.current = info.session;
    setSession(info);
    setListing(NO_LISTING);
    setItems([]);
    setSelected(new Set());
    setView((v) => ({ ...DEFAULT_VIEW, zoom: v.zoom }));
    gridScrolled.current = 0;
    setScreen("reading");
    const waiting = early.current.filter((e) => "session" in e && e.session === info.session);
    early.current = [];
    waiting.forEach((e) => handler.current(e));
  };

  /** Leaves the source of the photos, for another one or for the archive. */
  const closeSource = (then: Screen = "source") => {
    sessionRef.current = null;
    setSession(null);
    api.closeSession();
    setScreen(then);
  };
  const toArchive = () => closeSource("archive");

  const setMap = (on: boolean) => {
    api.setMap(on).then(setSettings, (e) => showToast(errorText(e)));
  };

  /** Goes on with the archive folder now chosen, or found again; whether its photos are shown now. */
  const goOnWith = async (status: ArchiveStatus): Promise<boolean> => {
    setArchive(status);
    if (status.state !== "ready" || !(await openGallery()) || screen !== "source" || session) return false;
    setScreen("archive");
    return true;
  };

  // What the screens say about the archive follows its disk, which may have been unplugged.
  useEffect(() => {
    if (screen === "source" || screen === "grid") refreshArchive();
  }, [screen, refreshArchive]);

  // The disk of the archive is looked for until it is back, unless something is going on.
  const archiveAway = archive?.state === "missing" && !["start", "reading", "copy", "free"].includes(screen);
  const archiveBack = useRef<(status: ArchiveStatus) => void>(ignore);
  archiveBack.current = async (status) => {
    if (!(await goOnWith(status))) showToast(t("archive.back", { path: status.path ?? "" }));
  };
  useEffect(() => {
    if (!archiveAway) return;
    let timer: number | undefined;
    let gone = false;
    const look = () =>
      api
        .findArchive()
        .then((status) => {
          if (!gone && status.state === "ready") archiveBack.current(status);
        }, ignore)
        .finally(() => {
          if (!gone) timer = window.setTimeout(look, ARCHIVE_POLL_MS);
        });
    look();
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [archiveAway]);

  /** Lets the user choose the archive folder; false when nothing changed. */
  const pickArchive = async (): Promise<boolean> => {
    const path = await api.pickFolder(t("archive.pickTitle"), archive?.path);
    if (!path) return false;
    try {
      await goOnWith(await api.setArchive(path));
      return true;
    } catch (e) {
      showToast(errorText(e));
      return false;
    }
  };

  const openPhone = async (): Promise<UiError | null> => {
    try {
      startReading(await api.openPhone(whatsapp.received, whatsapp.received && whatsapp.sent));
      setListedWhatsapp(whatsapp.received);
      return null;
    } catch (e) {
      return e as UiError;
    }
  };

  /** Reads the phone with its WhatsApp files, then shows what freeing space would delete. */
  const openPhoneToFree = async (): Promise<UiError | null> => {
    try {
      const info = await api.openPhone(true, whatsapp.received && whatsapp.sent);
      setListedWhatsapp(true);
      setFreeRun(null);
      freeBack.current = "source";
      startReading(info, "free");
      return null;
    } catch (e) {
      return e as UiError;
    }
  };

  /** Frees space on the phone open now, from the end of a copy. */
  const freeAfterCopy = () => {
    setFreeRun(null);
    freeBack.current = "summary";
    setScreen("free");
  };

  const startFree = async (info: FreeInfo) => {
    // Before asking: its first events may come before the answer.
    setFreeRun(NEW_RUN(info.files));
    try {
      await api.startFree(freeRequest);
    } catch (e) {
      setFreeRun(null);
      showToast(errorText(e));
    }
  };

  /** Asks before the files chosen go from the phone. */
  const askDelete = useCallback(
    (ids: number[]) => {
      const wanted = new Set(ids);
      const files = items.filter((i) => wanted.has(i.id));
      if (files.length) setRemoval({ files, run: null, error: null });
    },
    [items],
  );

  const startDelete = async (info: DeleteInfo) => {
    if (!session || !removal) return;
    // Before asking: its first events may come before the answer.
    setRemoval({ ...removal, run: NEW_RUN(info.files), error: null });
    try {
      await api.startDelete(session.session, removal.files.map((i) => i.id), info.lost);
    } catch (e) {
      // Asked again: a copy may have gone from the archive meanwhile, and what is lost with it.
      setRemoval({ ...removal, run: null, error: e as UiError });
    }
  };

  const leaveFree = () => {
    setFreeRun(null);
    if (freeBack.current === "source") closeSource();
    else setScreen(freeBack.current);
  };

  const openFolder = async (): Promise<UiError | null> => {
    const path = await api.pickFolder(t("source.folderPickTitle"));
    if (!path) return null;
    try {
      startReading(await api.openFolder(path));
      return null;
    } catch (e) {
      return e as UiError;
    }
  };

  const startCopy = async (ids: number[], dest: DestRequest, plan: Pick<PlanInfo, "files" | "bytes" | "destination">) => {
    await api.startCopy(ids, dest);
    if (dest.folder === null) setSettings((s) => s && { ...s, splitByDate: dest.splitByDate });
    setCopyRequest(null);
    setSummary(null);
    setCopy({
      ids,
      dest,
      destination: plan.destination,
      files: plan.files,
      index: 0,
      currentId: null,
      currentName: "",
      done: 0,
      total: plan.bytes,
      waiting: null,
      waitingSince: null,
      waitedMs: 0,
      relisting: false,
      stopping: false,
      error: null,
      started: Date.now(),
    });
    setScreen("copy");
  };

  /** Asks where to copy files of the source: the folders are read again first, for the folder dialog. */
  const askCopy = async (ids: number[], toFolder: boolean) => {
    if (toFolder) await reloadFolders();
    setCopyRequest({ ids, toFolder });
  };

  // --- folders --------------------------------------------------------------------------------
  // A photo in several folders is shown once among all photos.
  const photos = useMemo(() => galleryItems?.filter((i) => !i.duplicate) ?? null, [galleryItems]);
  const folder = folderList?.find((f) => f.path === folderPath);
  const members = useMemo(() => folderItems(folder, galleryItems ?? []), [folder, galleryItems]);
  const chosen = useMemo(() => (galleryItems ?? []).filter((i) => chosenIds.has(i.id)), [galleryItems, chosenIds]);
  const folderOf = useMemo(() => {
    const of = new Map<number, string>();
    folderList?.forEach((f) => f.ids.forEach((id) => of.set(id, f.path)));
    return of;
  }, [folderList]);

  // A folder emptied, or renamed by hand while shown: back to the list.
  useEffect(() => {
    if (screen === "folder" && folderList && !folder) setScreen("folders");
  }, [screen, folderList, folder]);

  const endSelecting = () => {
    setSelecting(false);
    setChosenIds(new Set());
  };

  const goHome = (to: Screen) => {
    endSelecting();
    setScreen(to);
  };

  const openFolderView = (path: string) => {
    endSelecting();
    setFolderPath(path);
    setFolderView((v) => ({ ...DEFAULT_VIEW, zoom: v.zoom }));
    folderScrolled.current = 0;
    setScreen("folder");
  };

  /** Moves the files chosen; fails with the reason, which the dialog shows. */
  const moveTo = async (to: string | null) => {
    if (!gallery || !moving) return;
    const { ids, fromViewer } = moving;
    const done = await api.moveToFolder(gallery.session, ids, to);
    setMoving(null);
    if (!fromViewer) endSelecting();
    await reloadFolders();
    let text = !done.moved
      ? tn("moved.already", ids.length)
      : to === null
        ? tn("moved.byDate", done.moved)
        : tn("moved", done.moved, { name: folderName(to.trim().replace(/\\/g, "/")) });
    if (done.failed) text = `${text}. ${tn("moved.failed", done.failed)}`;
    showToast(text);
  };

  /** Deletes a file of the archive; fails with the reason, which the dialog shows. */
  const deleteItem = async (item: Item) => {
    if (!gallery) return;
    await api.deletePhoto(gallery.session, item.id);
    showToast(t(item.kind === "video" ? "deleted.video" : "deleted.photo"));
  };

  const viewerFolders: ViewerFolders | undefined = folderList
    ? {
        of: (item) => folderOf.get(item.id) ?? null,
        onOpen: openFolderView,
        onMove: (item) => setMoving({ ids: [item.id], fromViewer: true }),
      }
    : undefined;

  const shown = screen === "archive" && !find?.result ? galleryView.view : null;
  const hint: Key =
    shown === "map" ? "map.chooseHint" : shown === "years" ? "grid.hintYears" : "gallery.chooseHint";
  const bar = (
    <GalleryBar
      chosen={chosen}
      onCancel={endSelecting}
      onMove={() => setMoving({ ids: [...chosenIds], fromViewer: false })}
      hint={hint}
    />
  );

  const galleryCommon = gallery && {
    checking,
    checkCount,
    path: archive?.path ?? gallery.label,
    onAdd: () => goHome("source"),
    selecting,
    onSelect: () => setSelecting(true),
    folders: viewerFolders,
    onDelete: gallery.canDelete ? deleteItem : undefined,
  };

  const mapProps = { mapOn: settings?.map ?? null, onMapSetting: setMap };

  const showSource = session && screen !== "source";
  const home = screen === "archive" || screen === "folders" || screen === "folder";
  const tab = screen === "folder" ? "folders" : screen;
  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <Logo />
          <span>PhotoCoop</span>
        </div>
        {home && (
          <nav className="tabs">
            <button className={tab === "archive" ? "on" : ""} onClick={() => goHome("archive")}>
              <Images size={17} />
              {t("home.photos")}
            </button>
            <button className={tab === "folders" ? "on" : ""} onClick={() => goHome("folders")}>
              <Folder size={17} />
              {t("home.folders")}
            </button>
          </nav>
        )}
        {!home && gallery && screen !== "copy" && screen !== "start" && !deleting && (
          <button className="ghost small" title={t("home.backTitle")} onClick={toArchive}>
            <ChevronLeft size={16} />
            {t("home.back")}
          </button>
        )}
        {showSource && !home && (
          <>
            <span className="crumb">/</span>
            <span className="where">
              {session.kind === "phone" ? <Smartphone size={16} /> : <FolderOpen size={16} />}
              {session.label}
            </span>
            {screen === "grid" && (
              <button className="ghost small" onClick={() => closeSource()}>
                {t("common.change")}
              </button>
            )}
            {screen === "free" && (
              <>
                <span className="crumb">/</span>
                <span className="where">{t("free.crumb")}</span>
              </>
            )}
          </>
        )}
        <span className="spacer" />
        <button
          className="archive-chip"
          title={t("archive.chipTitle")}
          disabled={screen === "copy" || screen === "reading" || screen === "free"}
          onClick={pickArchive}
        >
          <HardDrive size={16} />
          {archive?.state === "ready" && archive.path
            ? t("archive.chip", { path: archive.path })
            : archive?.state === "missing"
              ? t("archive.chipMissing")
              : t("archive.chipUnset")}
        </button>
        {home && (
          <button onClick={() => goHome("source")}>
            <Plus size={17} />
            {t("home.add")}
          </button>
        )}
        {update && !busy && (
          <button className="update-chip" title={t("update.available", { version: update.version })} onClick={installUpdate}>
            <Download size={16} />
            {t("update.install")}
          </button>
        )}
        <button
          className="ghost icon"
          title={t("settings.open")}
          aria-label={t("settings.open")}
          disabled={!settings}
          onClick={() => setSettingsOpen(true)}
        >
          <Gear size={18} />
        </button>
        <button className="ghost icon" title={t("about.open")} aria-label={t("about.open")} onClick={() => setAbout(true)}>
          <Info size={18} />
        </button>
      </header>
      {settingsOpen && settings && (
        <SettingsDialog
          settings={settings}
          onSettings={setSettings}
          onMap={setMap}
          onUpdates={setUpdates}
          search={search}
          busy={busy}
          notify={showToast}
          onClose={() => setSettingsOpen(false)}
        />
      )}
      {about && (
        <AboutDialog
          updates={settings?.updates ?? true}
          onUpdates={setUpdates}
          found={update}
          busy={busy}
          onInstall={installUpdate}
          notify={showToast}
          onClose={() => setAbout(false)}
        />
      )}
      <main>
        {screen === "archive" &&
          gallery &&
          galleryCommon &&
          (photos ? (
            <GridScreen
              session={gallery}
              items={photos}
              selected={chosenIds}
              setSelected={setChosenIds}
              view={galleryView}
              setView={setGalleryView}
              onCopy={ignore}
              scrolled={galleryScrolled}
              {...mapProps}
              gallery={{ ...galleryCommon, bar, find }}
            />
          ) : (
            <div className="center reading">
              <span className="spinner" />
            </div>
          ))}
        {screen === "folders" && gallery && (
          <FoldersScreen
            session={gallery.session}
            folders={folderList}
            items={galleryItems ?? []}
            archivePath={archive?.path ?? gallery.label}
            onOpen={openFolderView}
          />
        )}
        {screen === "folder" && gallery && galleryCommon && galleryItems && folder && (
          <GridScreen
            key={folder.path}
            session={gallery}
            items={members}
            selected={chosenIds}
            setSelected={setChosenIds}
            view={folderView}
            setView={setFolderView}
            onCopy={ignore}
            scrolled={folderScrolled}
            {...mapProps}
            gallery={{
              ...galleryCommon,
              // Among all the photos, whatever was shown there.
              onMap: (item) => {
                endSelecting();
                setGalleryView((v) => ({ ...DEFAULT_VIEW, zoom: v.zoom, view: "map", focus: [item.id] }));
                setScreen("archive");
              },
              head: (
                <FolderHead
                  folder={folder}
                  members={members}
                  onBack={() => goHome("folders")}
                  onReveal={() => api.openArchiveFolder(folder.path).catch((e) => showToast(errorText(e)))}
                />
              ),
              bar,
            }}
          />
        )}
        {screen === "source" && (
          <SourceScreen
            archive={archive}
            whatsapp={whatsapp}
            setWhatsapp={setWhatsapp}
            onPhone={openPhone}
            onFree={openPhoneToFree}
            onFolder={openFolder}
            onArchive={pickArchive}
          />
        )}
        {screen === "reading" && session && (
          <ReadingScreen session={session} listing={listing} whatsapp={listedWhatsapp} onCancel={() => closeSource()} />
        )}
        {screen === "grid" && session && (
          <GridScreen
            session={session}
            items={items}
            selected={selected}
            setSelected={setSelected}
            view={view}
            setView={setView}
            onCopy={askCopy}
            onDelete={session.kind === "phone" ? askDelete : undefined}
            scrolled={gridScrolled}
            archiveAway={archiveAway}
            {...mapProps}
          />
        )}
        {screen === "copy" && session && copy && (
          <CopyScreen
            session={session}
            items={items}
            run={copy}
            onStop={() => {
              setCopy((c) => c && { ...c, stopping: true });
              api.cancelCopy();
            }}
            onBack={() => setScreen("grid")}
          />
        )}
        {screen === "summary" && summary && copy && (
          <SummaryScreen
            summary={summary}
            run={copy}
            onResume={() => startCopy(copy.ids, copy.dest, { files: copy.files, bytes: copy.total, destination: copy.destination }).catch((e) => showToast(errorText(e)))}
            onBack={() => setScreen("grid")}
            onArchive={gallery ? toArchive : undefined}
            onFree={session?.kind === "phone" ? freeAfterCopy : undefined}
          />
        )}
        {screen === "free" && session && (
          <FreeScreen
            session={session}
            items={items}
            request={freeRequest}
            setRequest={setFreeRequest}
            whatsappListed={listedWhatsapp}
            run={freeRun}
            onStart={startFree}
            onStop={() => {
              setFreeRun((r) => r && { ...r, stopping: true });
              api.cancelFree();
            }}
            onCopyFirst={() => {
              setView((v) => ({ ...DEFAULT_VIEW, zoom: v.zoom, onlyNew: true }));
              gridScrolled.current = 0;
              setScreen("grid");
            }}
            onCancel={leaveFree}
            onHome={() => {
              setFreeRun(null);
              if (gallery) toArchive();
              else closeSource();
            }}
            onContinue={() => setFreeRun(null)}
          />
        )}
      </main>
      {moving && gallery && folderList && galleryItems && (
        <MoveDialog
          folders={folderList}
          ids={moving.ids}
          covers={{ session: gallery.session, items: galleryItems }}
          onClose={() => setMoving(null)}
          onMove={moveTo}
        />
      )}
      {removal && session && (
        <PhoneDeleteDialog
          session={session}
          removal={removal}
          onStart={startDelete}
          onStop={() => {
            updateRun((r) => ({ ...r, stopping: true }));
            api.cancelFree();
          }}
          onClose={() => setRemoval(null)}
        />
      )}
      {copyRequest && settings && !copyRequest.toFolder && (
        <CopyDialog
          ids={copyRequest.ids}
          items={items}
          archive={archive}
          splitByDate={settings.splitByDate}
          onArchive={pickArchive}
          onCancel={() => setCopyRequest(null)}
          onCopy={startCopy}
        />
      )}
      {copyRequest && settings && copyRequest.toFolder && (
        <CopyToFolderDialog
          ids={copyRequest.ids}
          items={items}
          archive={archive}
          splitByDate={settings.splitByDate}
          folders={folderList ?? []}
          covers={gallery && galleryItems ? { session: gallery.session, items: galleryItems } : null}
          onArchive={async () => {
            const changed = await pickArchive();
            if (changed) await reloadFolders();
            return changed;
          }}
          onCancel={() => setCopyRequest(null)}
          onCopy={startCopy}
        />
      )}
      {toast}
    </div>
  );
}
