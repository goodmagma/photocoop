import { useEffect, useMemo, useRef, useState } from "react";
import { CalendarDays, ChevronLeft, Folder, FolderInput, FolderOpen, FolderPlus } from "lucide-react";
import { type FolderInfo, type Item, type UiError, errorText } from "../api";
import { bytes, items as itemsLabel, monthRange, wallClock } from "../format";
import { HenNest } from "../hen";
import { t, tn } from "../i18n";
import { Dialog, rich } from "../ui";
import { Thumb } from "./Tile";

const sum = (list: Item[]) => list.reduce((s, i) => s + i.size, 0);

/** How a folder is shown: `Viaggi/Giappone` as `Viaggi › Giappone`. */
export const folderName = (path: string) => path.split("/").join(" › ");

/** The files of the gallery in a folder, in the order of the gallery. */
export function folderItems(folder: FolderInfo | undefined, items: Item[]): Item[] {
  if (!folder) return [];
  const ids = new Set(folder.ids);
  return items.filter((i) => ids.has(i.id));
}

/** The months of the oldest and the newest file (the gallery lists the newest first). */
function range(list: Item[]): string {
  const dated = list.filter((i) => i.taken !== null);
  if (!dated.length) return "";
  return monthRange(wallClock(dated[dated.length - 1].taken!), wallClock(dated[0].taken!));
}

/** The folders of the user, as cards. */
export function FoldersScreen(props: {
  session: number;
  folders: FolderInfo[] | null;
  items: Item[];
  archivePath: string;
  onOpen: (path: string) => void;
}) {
  const { session, folders, items } = props;
  const byName = useMemo(
    () => (folders ? [...folders].sort((a, b) => a.path.localeCompare(b.path, undefined, { numeric: true })) : []),
    [folders],
  );
  if (!folders) {
    return (
      <div className="center reading">
        <span className="spinner" />
      </div>
    );
  }
  return (
    <div className="gridscreen archive-view">
      <div className="toolbar">
        <h2 className="tb-title">{t("folders.title")}</h2>
        {byName.length > 0 && (
          <span className="muted small">{rich("folders.where", "path", <code>{props.archivePath}</code>)}</span>
        )}
      </div>
      <div className="scroll">
        {byName.length ? (
          <div className="years">
            {byName.map((folder) => {
              const members = folderItems(folder, items);
              const photos = members.filter((i) => i.kind === "photo");
              const pool = photos.length >= 3 ? photos : members;
              const picks = [...new Set([0, 1, 2].map((k) => Math.floor((k * pool.length) / 3)))]
                .map((k) => pool[k])
                .filter(Boolean);
              return (
                <button key={folder.path} className="year folder-card" onClick={() => props.onOpen(folder.path)}>
                  <span className="mosaic">
                    {picks.length ? (
                      picks.map((item, k) => (
                        <span key={k}>
                          <Thumb session={session} item={item} />
                        </span>
                      ))
                    ) : (
                      <span className="mosaic-empty">
                        <Folder size={34} />
                      </span>
                    )}
                  </span>
                  <span className="ytitle">{folderName(folder.path)}</span>
                  <span className="meta">{[itemsLabel(folder.ids.length), range(members)].filter(Boolean).join(" · ")}</span>
                </button>
              );
            })}
          </div>
        ) : (
          <div className="empty-state">
            <HenNest />
            <h1>{t("folders.emptyTitle")}</h1>
            <p className="lead">{t("folders.emptyLead")}</p>
          </div>
        )}
      </div>
    </div>
  );
}

/** The top of a folder: back to the folders, its name, its size, and a way to open it on the disk. */
export function FolderHead(props: { folder: FolderInfo; members: Item[]; onBack: () => void; onReveal: () => void }) {
  const { folder, members } = props;
  return (
    <>
      <button className="ghost small" onClick={props.onBack}>
        <ChevronLeft size={16} />
        {t("folder.back")}
      </button>
      <h2 className="tb-title">{folderName(folder.path)}</h2>
      <span className="muted">{`${itemsLabel(members.length)} · ${bytes(sum(members))}`}</span>
      <button className="ghost small" onClick={props.onReveal}>
        <FolderOpen size={15} />
        {t("folder.reveal")}
      </button>
    </>
  );
}

/** The bar at the bottom of the gallery while files are chosen. */
export function GalleryBar(props: { chosen: Item[]; onCancel: () => void; onMove: () => void; map: boolean }) {
  const n = props.chosen.length;
  return (
    <div className="bottombar">
      <div className="bb-text">
        <span>
          <b>{n ? tn("grid.selected", n) : t("gallery.choose")}</b>
          {n > 0 && ` · ${bytes(sum(props.chosen))}`}
        </span>
        <span className="bb-hint">{t(props.map ? "map.chooseHint" : "gallery.chooseHint")}</span>
      </div>
      <span className="spacer" />
      <button className="ghost" onClick={props.onCancel}>
        {t("common.cancel")}
      </button>
      <button disabled={!n} onClick={props.onMove}>
        <FolderInput size={16} />
        {t("gallery.toFolder")}
      </button>
    </div>
  );
}

/** What the folder list can be set to: a folder there is, a new one, or the year and month folders. */
export type FolderPick = { kind: "folder"; path: string } | { kind: "new" } | { kind: "byDate" };

/** A new folder, when moving the year and month folders, then the folders to choose from. */
export function FolderPicker(props: {
  folders: FolderInfo[];
  pick: FolderPick;
  setPick: (pick: FolderPick) => void;
  name: string;
  setName: (name: string) => void;
  onEnter: () => void;
  /** Thumbnails of the gallery for the covers, when it is open. */
  covers: { session: number; items: Item[] } | null;
  /** The files chosen in the gallery: each folder tells how many are in it already. */
  ids?: number[];
  /** Offers the year and month folders: moving files back. */
  byDate?: boolean;
}) {
  const { folders, pick, ids } = props;
  const input = useRef<HTMLInputElement>(null);
  const isNew = pick.kind === "new";
  useEffect(() => {
    if (isNew) input.current?.focus();
  }, [isNew]);
  const byId = useMemo(() => new Map((props.covers?.items ?? []).map((i) => [i.id, i])), [props.covers]);

  const already = (folder: FolderInfo) => {
    if (!ids?.length) return "";
    const inside = new Set(folder.ids);
    const k = ids.filter((id) => inside.has(id)).length;
    if (!k) return "";
    return ` · ${k === ids.length ? tn("folderPick.allThere", k) : tn("folderPick.someThere", k)}`;
  };

  return (
    <div className="folder-pick">
      {/* First, so that it is there without scrolling a long list. */}
      <div
        className={`dest-opt ${isNew ? "on" : ""}`}
        role="radio"
        aria-checked={isNew}
        onClick={() => props.setPick({ kind: "new" })}
      >
        <span className="radio" />
        <span className="ab-cover">
          <FolderPlus size={20} />
        </span>
        <div className="dest-text">
          <b>{t("folderPick.new")}</b>
          <input
            ref={input}
            className="name-input"
            maxLength={80}
            placeholder={t("folderPick.placeholder")}
            value={props.name}
            onChange={(e) => {
              props.setName(e.target.value);
              props.setPick({ kind: "new" });
            }}
            onKeyDown={(e) => e.key === "Enter" && props.onEnter()}
          />
        </div>
      </div>
      {props.byDate && (
        <div
          className={`dest-opt ${pick.kind === "byDate" ? "on" : ""}`}
          role="radio"
          aria-checked={pick.kind === "byDate"}
          onClick={() => props.setPick({ kind: "byDate" })}
        >
          <span className="radio" />
          <span className="ab-cover">
            <CalendarDays size={20} />
          </span>
          <div className="dest-text">
            <b>{t("folderPick.byDate")}</b>
            <span className="muted small">{t("folderPick.byDateHint")}</span>
          </div>
        </div>
      )}
      {folders.map((folder) => {
        const on = pick.kind === "folder" && pick.path === folder.path;
        const cover = byId.get(folder.ids[0]);
        return (
          <div
            key={folder.path}
            className={`dest-opt ${on ? "on" : ""}`}
            role="radio"
            aria-checked={on}
            onClick={() => props.setPick({ kind: "folder", path: folder.path })}
          >
            <span className="radio" />
            <span className="ab-cover">
              {cover && props.covers ? <Thumb session={props.covers.session} item={cover} /> : <Folder size={20} />}
            </span>
            <div className="dest-text">
              <b>{folderName(folder.path)}</b>
              <span className="muted small">
                {itemsLabel(folder.ids.length)}
                {already(folder)}
              </span>
            </div>
          </div>
        );
      })}
    </div>
  );
}

/** The folder a pick names: its path, `null` for the year and month folders, `undefined` while a new one has no name. */
export function pickedFolder(pick: FolderPick, name: string): string | null | undefined {
  if (pick.kind === "folder") return pick.path;
  if (pick.kind === "byDate") return null;
  return name.trim() || undefined;
}

/** The first choice of the list: the folder used last, or a new one. */
export const firstPick = (folders: FolderInfo[]): FolderPick =>
  folders.length ? { kind: "folder", path: folders[0].path } : { kind: "new" };

/** Where files of the gallery go: a folder there is, a new one, or back by date. */
export function MoveDialog(props: {
  folders: FolderInfo[];
  ids: number[];
  covers: { session: number; items: Item[] };
  onClose: () => void;
  /** Moves the files; resolves once done, fails with the reason. */
  onMove: (folder: string | null) => Promise<void>;
}) {
  const { ids } = props;
  // A folder that holds all of them is no place to move them to: the next one is proposed.
  const first = props.folders.find((f) => !ids.every((id) => f.ids.includes(id)));
  const [pick, setPick] = useState<FolderPick>(first ? { kind: "folder", path: first.path } : { kind: "new" });
  const [name, setName] = useState("");
  const [error, setError] = useState<UiError | null>(null);
  const [busy, setBusy] = useState(false);
  const folder = pickedFolder(pick, name);

  const move = async () => {
    if (folder === undefined || busy) return;
    setError(null);
    setBusy(true);
    try {
      await props.onMove(folder);
    } catch (e) {
      setError(e as UiError);
      setBusy(false);
    }
  };

  return (
    <Dialog wide onClose={props.onClose}>
      <h2>{tn("move.title", ids.length)}</h2>
      <FolderPicker
        folders={props.folders}
        pick={pick}
        setPick={(p) => {
          setPick(p);
          setError(null);
        }}
        name={name}
        setName={(n) => {
          setName(n);
          setError(null);
        }}
        onEnter={move}
        covers={props.covers}
        ids={ids}
        byDate
      />
      {error && <p className="err">{errorText(error)}</p>}
      <p className="muted small">{t("move.note")}</p>
      <div className="actions-row end">
        <button className="secondary" onClick={props.onClose}>
          {t("common.cancel")}
        </button>
        <button disabled={busy || folder === undefined} onClick={move}>
          {t("move.move")}
        </button>
      </div>
    </Dialog>
  );
}

/** The folder of a file, for the viewer, and the way to move it. */
export interface ViewerFolders {
  /** The folder of the user it is in, or `null` in the year and month folders. */
  of: (item: Item) => string | null;
  onOpen: (path: string) => void;
  onMove: (item: Item) => void;
}
