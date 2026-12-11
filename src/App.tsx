import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Album,
  ChevronLeft,
  Download,
  FolderOpen,
  HardDrive,
  Images,
  Info,
  Map as MapIcon,
  Plus,
  Settings as Gear,
  Smartphone,
} from "lucide-react";
import {
  api,
  errorText,
  onEngine,
  onUpdateAvailable,
  type AlbumInfo,
  type AlbumList,
  type ArchiveStatus,
  type CopySummary,
  type DestRequest,
  type EngineEvent,
  type FreeInfo,
  type FreeRequest,
  type Item,
  type PlanInfo,
  type SessionInfo,
  type Settings,
  type UiError,
  type UpdateInfo,
} from "./api";
import { num, t, tn } from "./i18n";
import { Logo, rich, useToast } from "./ui";
import { SourceScreen } from "./screens/Source";
import { ReadingScreen, type Listing } from "./screens/Reading";
import { GridScreen, type GridView } from "./screens/Grid";
import { CopyDialog } from "./screens/CopyDialog";
import { CopyScreen, type CopyRun } from "./screens/Copying";
import { SummaryScreen } from "./screens/Summary";
import { MapScreen } from "./screens/MapView";
import { FreeScreen, NEW_RUN, type FreeRun } from "./screens/Free";
import { AboutDialog } from "./screens/About";
import { SettingsDialog } from "./screens/Settings";
import {
  AddToAlbumDialog,
  AlbumActions,
  AlbumEmpty,
  AlbumHead,
  AlbumsScreen,
  ConfirmDialog,
  GalleryBar,
  NameDialog,
  albumItems,
  type ViewerAlbums,
} from "./screens/Albums";

/**
 * `archive`, `albums`, `album` and `map` show the archive; the others add photos to it, and
 * `free` frees space on the phone. `start` until the app knows whether there is an archive.
 */
type Screen =
  | "start"
  | "archive"
  | "albums"
  | "album"
  | "map"
  | "source"
  | "reading"
  | "grid"
  | "copy"
  | "summary"
  | "free";

/** The dialogs about albums. */
type AlbumDialog =
  | { kind: "add"; ids: number[]; fromViewer: boolean }
  | { kind: "name"; album: AlbumInfo | null }
  | { kind: "delete"; album: AlbumInfo; count: number }
  | { kind: "remove"; album: AlbumInfo; ids: number[] };

const NO_LISTING: Listing = {
  found: 0,
  byOrigin: [0, 0, 0, 0],
  folderDone: 0,
  folderTotal: 0,
  archiveChecked: null,
  error: null,
};

const DEFAULT_VIEW: GridView = {
  view: "months",
  filter: "all",
  place: "any",
  onlyNew: false,
  zoom: 140,
  scrollTo: null,
};
const ignore = () => {};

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
  const [copyIds, setCopyIds] = useState<number[] | null>(null);
  const [copy, setCopy] = useState<CopyRun | null>(null);
  const [summary, setSummary] = useState<CopySummary | null>(null);
  const [toast, showToast] = useToast();
  // The archive gallery, kept open while photos are added.
  const [gallery, setGallery] = useState<SessionInfo | null>(null);
  const [galleryItems, setGalleryItems] = useState<Item[] | null>(null);
  const [checking, setChecking] = useState(false);
  const [galleryView, setGalleryView] = useState<GridView>(DEFAULT_VIEW);
  const [mapFocus, setMapFocus] = useState<number | null>(null);
  const galleryRef = useRef<number | null>(null);
  const galleryScrolled = useRef(0);
  // The albums, and the files chosen in the gallery to put into one or take out of one.
  const [albumList, setAlbumList] = useState<AlbumList | null>(null);
  const [albumId, setAlbumId] = useState<number | null>(null);
  const [albumView, setAlbumView] = useState<GridView>(DEFAULT_VIEW);
  const albumScrolled = useRef(0);
  const [selecting, setSelecting] = useState(false);
  const [chosenIds, setChosenIds] = useState<Set<number>>(new Set());
  /** The album the files chosen go to, when it was picked before them. */
  const [addTo, setAddTo] = useState<number | null>(null);
  const [lastAlbum, setLastAlbum] = useState<number | null>(null);
  const [albumDialog, setAlbumDialog] = useState<AlbumDialog | null>(null);
  /** Galleries whose check is over, even before they are known here. */
  const checked = useRef(new Set<number>());
  // Freeing space on the phone: what stays on it, the deletion under way, where to go back.
  const [freeRequest, setFreeRequest] = useState<FreeRequest>({ keepDays: 30, whatsapp: false });
  const [freeRun, setFreeRun] = useState<FreeRun | null>(null);
  const freeBack = useRef<Screen>("source");
  /** Whether the phone open now was read with its WhatsApp files. */
  const [listedWhatsapp, setListedWhatsapp] = useState(false);
  /** Where the listing of the source leads once done. */
  const afterReading = useRef<Screen>("grid");
  const deleting = screen === "free" && freeRun !== null && !freeRun.report && !freeRun.error;
  // Updates (src-tauri/src/updater.rs): a newer version found, and the About dialog.
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [about, setAbout] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  /** A copy or a deletion is running: installing an update would restart in the middle. */
  const busy = screen === "copy" || deleting;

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

  const reloadGallery = useCallback(() => {
    const wanted = galleryRef.current;
    if (wanted === null) return;
    api.items(wanted).then(
      (list) => galleryRef.current === wanted && setGalleryItems(list),
      (e) => showToast(errorText(e)),
    );
  }, [showToast]);

  /** Reads the albums again; resolves once they are shown. */
  const reloadAlbums = useCallback(async () => {
    const wanted = galleryRef.current;
    if (wanted === null) return;
    await api.albums(wanted).then(
      (list) => galleryRef.current === wanted && setAlbumList(list),
      (e) => showToast(errorText(e)),
    );
  }, [showToast]);

  /** Opens the gallery of the archive; false when there is none to show. */
  const openGallery = useCallback(async (): Promise<boolean> => {
    try {
      const info = await api.openArchive();
      if (galleryRef.current !== info.session) {
        galleryRef.current = info.session;
        galleryScrolled.current = 0;
        setGallery(info);
        setGalleryItems(null);
        setAlbumList(null);
        setChecking(info.checking && !checked.current.has(info.session));
      }
      reloadGallery();
      reloadAlbums();
      return true;
    } catch {
      galleryRef.current = null;
      setGallery(null);
      return false;
    }
  }, [reloadGallery, reloadAlbums]);

  useEffect(() => {
    api.settings().then((s) => {
      setSettings(s);
      setWhatsapp((w) => ({ ...w, received: s.whatsapp }));
    });
    api.archiveStatus().then(
      async (status) => {
        setArchive(status);
        const shown = status.state === "ready" && (await openGallery());
        setScreen((s) => (s === "start" ? (shown ? "archive" : "source") : s));
      },
      () => setScreen("source"),
    );
  }, [openGallery]);

  const handle = (e: EngineEvent) => {
    if (e.type === "archiveChecking") return;
    if (e.type === "archiveChecked") {
      checked.current.add(e.session);
      if (e.session !== galleryRef.current) return;
      setChecking(false);
      if (e.changed) {
        reloadGallery();
        reloadAlbums();
      }
      if (e.warning) showToast(errorText(e.warning));
      return;
    }
    if (e.type === "itemsChanged" && e.session === galleryRef.current) {
      reloadGallery();
      reloadAlbums();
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
          folderDone: e.folderDone,
          folderTotal: e.folderTotal,
        }));
        break;
      case "listingArchive":
        setListing((l) => ({ ...l, archiveChecked: e.checked }));
        break;
      case "listingDone":
        if (e.warning) showToast(errorText(e.warning));
        reloadItems(() => setScreen((s) => (s === "reading" ? afterReading.current : s)));
        break;
      case "listingFailed":
        setListing((l) => ({ ...l, error: e.error }));
        break;
      case "itemsChanged":
        // Files deleted to free space leave the list: nothing to tell.
        reloadItems(() => screen !== "free" && showToast(t("grid.marksChanged")));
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
        setFreeRun((r) => r && { ...r, files: e.total, index: e.index, currentId: e.id, currentName: e.name });
        break;
      case "freeProgress":
        setFreeRun((r) => r && { ...r, files: e.total, done: e.done, freed: e.freed });
        break;
      case "freeWaiting":
        setFreeRun((r) => r && { ...r, waiting: e.error });
        break;
      case "freeResumed":
        setFreeRun((r) => r && { ...r, waiting: null });
        break;
      case "freeDone":
        setFreeRun((r) => r && { ...r, waiting: null, report: e.summary });
        break;
      case "freeFailed":
        setFreeRun((r) => r && { ...r, error: e.error });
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

  /** Lets the user choose the archive folder; false when nothing changed. */
  const pickArchive = async (): Promise<boolean> => {
    const path = await api.pickFolder(t("archive.pickTitle"), archive?.path);
    if (!path) return false;
    try {
      const status = await api.setArchive(path);
      setArchive(status);
      if (status.state === "ready" && (await openGallery()) && screen === "source" && !session) setScreen("archive");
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
    if (dest.kind === "archive") setSettings((s) => s && { ...s, splitByDate: dest.splitByDate });
    setCopyIds(null);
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

  // --- albums ---------------------------------------------------------------------------------
  const album = albumList?.albums.find((a) => a.id === albumId);
  const members = useMemo(() => albumItems(album, galleryItems ?? []), [album, galleryItems]);
  const chosen = useMemo(() => (galleryItems ?? []).filter((i) => chosenIds.has(i.id)), [galleryItems, chosenIds]);
  const target = albumList?.albums.find((a) => a.id === addTo) ?? null;

  // A deleted album, or one renamed by hand while shown: back to the list.
  useEffect(() => {
    if (screen === "album" && albumList && !album) setScreen("albums");
  }, [screen, albumList, album]);

  const endSelecting = () => {
    setSelecting(false);
    setAddTo(null);
    setChosenIds(new Set());
  };

  const goHome = (to: Screen) => {
    endSelecting();
    setScreen(to);
  };

  const openAlbum = (id: number) => {
    endSelecting();
    setAlbumId(id);
    setAlbumView((v) => ({ ...DEFAULT_VIEW, zoom: v.zoom }));
    albumScrolled.current = 0;
    setScreen("album");
  };

  /** Chooses in the gallery the files for an album that has none yet. */
  const chooseFor = (id: number) => {
    setChosenIds(new Set());
    setGalleryView((v) => ({ ...DEFAULT_VIEW, zoom: v.zoom }));
    galleryScrolled.current = 0;
    setSelecting(true);
    setAddTo(id);
    setScreen("archive");
  };

  const addToAlbum = async (id: number, name: string, ids: number[], fromViewer: boolean) => {
    if (!gallery) return;
    try {
      const done = await api.addToAlbum(gallery.session, id, ids);
      setAlbumDialog(null);
      setLastAlbum(id);
      await reloadAlbums();
      let text = done.added ? tn("added", done.added, { name }) : tn("added.already", ids.length, { name });
      if (done.copied) text = t("added.copies", { text });
      if (done.failed) text = `${text}. ${tn("added.failed", done.failed)}`;
      showToast(text);
      if (!fromViewer) {
        const back = addTo === id;
        endSelecting();
        if (back) openAlbum(id);
      }
    } catch (e) {
      setAlbumDialog(null);
      showToast(errorText(e));
    }
  };

  const removeFromAlbum = async (from: AlbumInfo, ids: number[]) => {
    if (!gallery) return;
    try {
      const done = await api.removeFromAlbum(gallery.session, from.id, ids);
      endSelecting();
      reloadAlbums();
      const parts = [done.removed ? tn("removeAlbum.done", done.removed) : "", done.kept ? tn("removeAlbum.kept", done.kept) : ""];
      showToast(parts.filter(Boolean).join(". "));
    } catch (e) {
      showToast(errorText(e));
    }
    setAlbumDialog(null);
  };

  const deleteAlbum = async (gone: AlbumInfo) => {
    if (!gallery) return;
    try {
      const done = await api.deleteAlbum(gallery.session, gone.id);
      reloadAlbums();
      if (done.folderLeft) {
        showToast(done.kept ? tn("removeAlbum.kept", done.kept) : t("deleteAlbum.left"));
      } else {
        endSelecting();
        setScreen("albums");
        showToast(t("deleteAlbum.done", { name: gone.name }));
      }
    } catch (e) {
      showToast(errorText(e));
    }
    setAlbumDialog(null);
  };

  const viewerAlbums: ViewerAlbums | undefined = albumList
    ? {
        of: (item) =>
          albumList.albums.filter((a) => a.ids.includes(item.id)).sort((a, b) => a.name.localeCompare(b.name)),
        onOpen: openAlbum,
        onAdd: (item) => setAlbumDialog({ kind: "add", ids: [item.id], fromViewer: true }),
      }
    : undefined;

  const galleryCommon = gallery && {
    checking,
    path: archive?.path ?? gallery.label,
    onAdd: () => goHome("source"),
    mapOn: settings?.map === true,
    onMap: (item: Item) => {
      endSelecting();
      setMapFocus(item.id);
      setScreen("map");
    },
    selecting,
    onSelect: () => setSelecting(true),
    albums: viewerAlbums,
  };

  const showSource = session && screen !== "source";
  const home = screen === "archive" || screen === "albums" || screen === "album" || screen === "map";
  const tab = screen === "album" ? "albums" : screen;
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
            <button className={tab === "albums" ? "on" : ""} onClick={() => goHome("albums")}>
              <Album size={17} />
              {t("home.albums")}
            </button>
            <button className={tab === "map" ? "on" : ""} onClick={() => goHome("map")}>
              <MapIcon size={17} />
              {t("home.map")}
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
          (galleryItems ? (
            <GridScreen
              session={gallery}
              items={galleryItems}
              selected={chosenIds}
              setSelected={setChosenIds}
              view={galleryView}
              setView={setGalleryView}
              onCopy={ignore}
              scrolled={galleryScrolled}
              gallery={{
                ...galleryCommon,
                bar: (
                  <GalleryBar
                    chosen={chosen}
                    target={target}
                    inAlbum={false}
                    onCancel={endSelecting}
                    onDone={() =>
                      target
                        ? addToAlbum(target.id, target.name, [...chosenIds], false)
                        : setAlbumDialog({ kind: "add", ids: [...chosenIds], fromViewer: false })
                    }
                  />
                ),
              }}
            />
          ) : (
            <div className="center reading">
              <span className="spinner" />
            </div>
          ))}
        {screen === "albums" && gallery && (
          <AlbumsScreen
            session={gallery}
            list={albumList}
            items={galleryItems ?? []}
            onOpen={openAlbum}
            onNew={() => setAlbumDialog({ kind: "name", album: null })}
          />
        )}
        {screen === "album" && gallery && galleryCommon && galleryItems && album && (
          <GridScreen
            key={album.id}
            session={gallery}
            items={members}
            selected={chosenIds}
            setSelected={setChosenIds}
            view={albumView}
            setView={setAlbumView}
            onCopy={ignore}
            scrolled={albumScrolled}
            gallery={{
              ...galleryCommon,
              head: <AlbumHead album={album} members={members} onBack={() => goHome("albums")} />,
              actions: (
                <AlbumActions
                  onRename={() => setAlbumDialog({ kind: "name", album })}
                  onReveal={() => api.openAlbumFolder(gallery.session, album.id).catch((e) => showToast(errorText(e)))}
                  onDelete={() => setAlbumDialog({ kind: "delete", album, count: members.length })}
                />
              ),
              empty: <AlbumEmpty album={album} onChoose={() => chooseFor(album.id)} />,
              bar: (
                <GalleryBar
                  chosen={chosen}
                  target={null}
                  inAlbum
                  onCancel={endSelecting}
                  onDone={() => setAlbumDialog({ kind: "remove", album, ids: [...chosenIds] })}
                />
              ),
            }}
          />
        )}
        {screen === "map" && gallery && galleryItems && (
          <MapScreen
            session={gallery}
            items={galleryItems}
            mapOn={settings?.map ?? null}
            onMapSetting={setMap}
            focus={mapFocus}
            onFocused={() => setMapFocus(null)}
            onBack={() => setScreen("archive")}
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
            onCopy={setCopyIds}
            scrolled={gridScrolled}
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
      {albumDialog?.kind === "add" && gallery && albumList && galleryItems && (
        <AddToAlbumDialog
          session={gallery}
          list={albumList}
          ids={albumDialog.ids}
          items={galleryItems}
          last={lastAlbum}
          onClose={() => setAlbumDialog(null)}
          onAdd={(id, name) => addToAlbum(id, name, albumDialog.ids, albumDialog.fromViewer)}
        />
      )}
      {albumDialog?.kind === "name" && gallery && albumList && (
        <NameDialog
          session={gallery}
          folder={albumList.folder}
          album={albumDialog.album}
          onClose={() => setAlbumDialog(null)}
          onDone={(id) => {
            const created = !albumDialog.album;
            setAlbumDialog(null);
            reloadAlbums().then(() => created && openAlbum(id));
          }}
        />
      )}
      {albumDialog?.kind === "delete" && (
        <ConfirmDialog
          title={t("deleteAlbum.title", { name: albumDialog.album.name })}
          text={rich(
            albumDialog.count === 0
              ? "deleteAlbum.textEmpty"
              : albumDialog.count === 1
                ? "deleteAlbum.text.one"
                : "deleteAlbum.text.other",
            "path",
            <code>{`Album\\${albumDialog.album.name}`}</code>,
            { n: num(albumDialog.count) },
          )}
          confirm={t("deleteAlbum.confirm")}
          danger
          onClose={() => setAlbumDialog(null)}
          onConfirm={() => deleteAlbum(albumDialog.album)}
        />
      )}
      {albumDialog?.kind === "remove" && (
        <ConfirmDialog
          title={tn("removeAlbum.title", albumDialog.ids.length, { name: albumDialog.album.name })}
          text={tn("removeAlbum.text", albumDialog.ids.length)}
          confirm={t("album.removeSelected")}
          onClose={() => setAlbumDialog(null)}
          onConfirm={() => removeFromAlbum(albumDialog.album, albumDialog.ids)}
        />
      )}
      {copyIds && settings && (
        <CopyDialog
          ids={copyIds}
          items={items}
          archive={archive}
          splitByDate={settings.splitByDate}
          onArchive={pickArchive}
          onCancel={() => setCopyIds(null)}
          onCopy={startCopy}
        />
      )}
      {toast}
    </div>
  );
}
