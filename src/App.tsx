import { useCallback, useEffect, useRef, useState } from "react";
import { FolderOpen, HardDrive, Smartphone } from "lucide-react";
import {
  api,
  errorText,
  onEngine,
  type ArchiveStatus,
  type CopySummary,
  type DestRequest,
  type EngineEvent,
  type Item,
  type PlanInfo,
  type SessionInfo,
  type Settings,
  type UiError,
} from "./api";
import { t } from "./i18n";
import { Logo, useToast } from "./ui";
import { SourceScreen } from "./screens/Source";
import { ReadingScreen, type Listing } from "./screens/Reading";
import { GridScreen, type GridView } from "./screens/Grid";
import { CopyDialog } from "./screens/CopyDialog";
import { CopyScreen, type CopyRun } from "./screens/Copying";
import { SummaryScreen } from "./screens/Summary";

type Screen = "source" | "reading" | "grid" | "copy" | "summary";

const NO_LISTING: Listing = {
  found: 0,
  byOrigin: [0, 0, 0, 0],
  folderDone: 0,
  folderTotal: 0,
  archiveChecked: null,
  error: null,
};

const DEFAULT_VIEW: GridView = { view: "months", filter: "all", onlyNew: false, zoom: 140, scrollTo: null };

export function App() {
  const [screen, setScreen] = useState<Screen>("source");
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
      api.items().then(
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

  useEffect(() => {
    api.settings().then((s) => {
      setSettings(s);
      setWhatsapp((w) => ({ ...w, received: s.whatsapp }));
    });
    refreshArchive();
  }, [refreshArchive]);

  const handle = (e: EngineEvent) => {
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
        reloadItems(() => setScreen((s) => (s === "reading" ? "grid" : s)));
        break;
      case "listingFailed":
        setListing((l) => ({ ...l, error: e.error }));
        break;
      case "itemsChanged":
        reloadItems(() => showToast(t("grid.marksChanged")));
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

  const startReading = (info: SessionInfo) => {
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

  const closeSource = () => {
    sessionRef.current = null;
    setSession(null);
    api.closeSession();
    setScreen("source");
  };

  /** Lets the user choose the archive folder; false when nothing changed. */
  const pickArchive = async (): Promise<boolean> => {
    const path = await api.pickFolder(t("archive.pickTitle"), archive?.path);
    if (!path) return false;
    try {
      setArchive(await api.setArchive(path));
      return true;
    } catch (e) {
      showToast(errorText(e));
      return false;
    }
  };

  const openPhone = async (): Promise<UiError | null> => {
    try {
      startReading(await api.openPhone(whatsapp.received, whatsapp.received && whatsapp.sent));
      return null;
    } catch (e) {
      return e as UiError;
    }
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

  const showSource = session && screen !== "source";
  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <Logo />
          <span>PhotoCoop</span>
        </div>
        {showSource && (
          <>
            <span className="crumb">/</span>
            <span className="where">
              {session.kind === "phone" ? <Smartphone size={16} /> : <FolderOpen size={16} />}
              {session.label}
            </span>
            {screen === "grid" && (
              <button className="ghost small" onClick={closeSource}>
                {t("common.change")}
              </button>
            )}
          </>
        )}
        <span className="spacer" />
        <button
          className="archive-chip"
          title={t("archive.chipTitle")}
          disabled={screen === "copy" || screen === "reading"}
          onClick={pickArchive}
        >
          <HardDrive size={16} />
          {archive?.state === "ready" && archive.path
            ? t("archive.chip", { path: archive.path })
            : archive?.state === "missing"
              ? t("archive.chipMissing")
              : t("archive.chipUnset")}
        </button>
      </header>
      <main>
        {screen === "source" && (
          <SourceScreen
            archive={archive}
            whatsapp={whatsapp}
            setWhatsapp={setWhatsapp}
            onPhone={openPhone}
            onFolder={openFolder}
            onArchive={pickArchive}
          />
        )}
        {screen === "reading" && session && (
          <ReadingScreen session={session} listing={listing} whatsapp={whatsapp.received} onCancel={closeSource} />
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
          />
        )}
      </main>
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
