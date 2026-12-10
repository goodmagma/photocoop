import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Album, ChevronLeft, FolderOpen, Images, Pencil, Plus, Trash2 } from "lucide-react";
import { api, errorText, type AlbumInfo, type AlbumList, type Item, type SessionInfo, type UiError } from "../api";
import { bytes, items as itemsLabel, monthRange, wallClock } from "../format";
import { language, t, tn } from "../i18n";
import { rich } from "../ui";
import { Thumb } from "./Grid";

const byName = (a: AlbumInfo, b: AlbumInfo) => a.name.localeCompare(b.name, language());
const sum = (list: Item[]) => list.reduce((s, i) => s + i.size, 0);

/** The files of the gallery in an album, in the order of the gallery. */
export function albumItems(album: AlbumInfo | undefined, items: Item[]): Item[] {
  if (!album) return [];
  const ids = new Set(album.ids);
  return items.filter((i) => ids.has(i.id));
}

/** The months of the oldest and the newest file (the gallery lists the newest first). */
function range(list: Item[]): string {
  const dated = list.filter((i) => i.taken !== null);
  if (!dated.length) return "";
  return monthRange(wallClock(dated[dated.length - 1].taken!), wallClock(dated[0].taken!));
}

/** The albums of the archive, as cards. */
export function AlbumsScreen(props: {
  session: SessionInfo;
  list: AlbumList | null;
  items: Item[];
  onOpen: (album: number) => void;
  onNew: () => void;
}) {
  const { session, list, items } = props;
  const albums = useMemo(() => (list ? [...list.albums].sort(byName) : []), [list]);
  if (!list) {
    return (
      <div className="center reading">
        <span className="spinner" />
      </div>
    );
  }
  return (
    <div className="gridscreen archive-view">
      <div className="toolbar">
        <h2 className="tb-title">{t("albums.title")}</h2>
        {albums.length > 0 && (
          <span className="muted small">{rich("albums.where", "path", <code>{list.folder}</code>)}</span>
        )}
        <span className="spacer" />
        {albums.length > 0 && (
          <button className="secondary" onClick={props.onNew}>
            <Plus size={16} />
            {t("albums.new")}
          </button>
        )}
      </div>
      <div className="scroll">
        {albums.length ? (
          <div className="years">
            {albums.map((album) => {
              const members = albumItems(album, items);
              const photos = members.filter((i) => i.kind === "photo");
              const pool = photos.length >= 3 ? photos : members;
              const picks = [0, 1, 2].map((k) => pool[Math.floor((k * pool.length) / 3)]).filter(Boolean);
              return (
                <button key={album.id} className="year album" onClick={() => props.onOpen(album.id)}>
                  <span className="mosaic">
                    {picks.length ? (
                      picks.map((item, k) => (
                        <span key={k}>
                          <Thumb session={session.session} item={item} />
                        </span>
                      ))
                    ) : (
                      <span className="mosaic-empty">
                        <Album size={34} />
                      </span>
                    )}
                  </span>
                  <span className="ytitle">{album.name}</span>
                  <span className="meta">
                    {members.length ? [itemsLabel(members.length), range(members)].filter(Boolean).join(" · ") : t("albums.empty")}
                  </span>
                </button>
              );
            })}
          </div>
        ) : (
          <div className="empty-state">
            <div className="done-icon soft">
              <Album size={40} />
            </div>
            <h1>{t("albums.emptyTitle")}</h1>
            <p className="lead">{t(list.links ? "albums.emptyLead" : "albums.emptyLeadCopies")}</p>
            <button className="big" onClick={props.onNew}>
              <Plus size={18} />
              {t("albums.new")}
            </button>
          </div>
        )}
      </div>
    </div>
  );
}

/** The top of an album: back to the albums, its name, and what can be done with it. */
export function AlbumHead(props: { album: AlbumInfo; members: Item[]; onBack: () => void }) {
  const { album, members } = props;
  return (
    <>
      <button className="ghost small" onClick={props.onBack}>
        <ChevronLeft size={16} />
        {t("album.back")}
      </button>
      <h2 className="tb-title">{album.name}</h2>
      <span className="muted">
        {members.length ? `${itemsLabel(members.length)} · ${bytes(sum(members))}` : t("albums.empty")}
      </span>
    </>
  );
}

export function AlbumActions(props: { onRename: () => void; onReveal: () => void; onDelete: () => void }) {
  return (
    <>
      <button className="ghost small" onClick={props.onRename}>
        <Pencil size={15} />
        {t("album.rename")}
      </button>
      <button className="ghost small" onClick={props.onReveal}>
        <FolderOpen size={15} />
        {t("viewer.reveal")}
      </button>
      <button className="ghost small danger-text" onClick={props.onDelete}>
        <Trash2 size={15} />
        {t("album.delete")}
      </button>
    </>
  );
}

/** An album with nothing in it yet. */
export function AlbumEmpty(props: { album: AlbumInfo; onChoose: () => void }) {
  return (
    <div className="empty-state">
      <div className="done-icon soft">
        <Album size={40} />
      </div>
      <h1>{t("album.emptyTitle")}</h1>
      <p className="lead">{t("album.emptyLead", { name: props.album.name })}</p>
      <button className="big" onClick={props.onChoose}>
        <Images size={18} />
        {t("album.choose")}
      </button>
    </div>
  );
}

/** The bar at the bottom of the gallery while files are chosen. */
export function GalleryBar(props: {
  chosen: Item[];
  /** The album the files go to, when it was chosen first. */
  target: AlbumInfo | null;
  /** In an album: the files are taken out of it. */
  inAlbum: boolean;
  onCancel: () => void;
  onDone: () => void;
}) {
  const { chosen, target } = props;
  const n = chosen.length;
  return (
    <div className="bottombar">
      <div className="bb-text">
        <span>
          <b>{n ? tn("grid.selected", n) : t("gallery.choose")}</b>
          {n > 0 && ` · ${bytes(sum(chosen))}`}
        </span>
        <span className="bb-hint">
          {target && `${t("gallery.chooseFor", { name: target.name })} · `}
          {t("gallery.chooseHint")}
        </span>
      </div>
      <span className="spacer" />
      <button className="ghost" onClick={props.onCancel}>
        {t("common.cancel")}
      </button>
      {props.inAlbum ? (
        <button disabled={!n} onClick={props.onDone}>
          {t("album.removeSelected")}
        </button>
      ) : (
        <button disabled={!n} onClick={props.onDone}>
          <Album size={16} />
          {target ? t("gallery.toThisAlbum", { name: target.name }) : t("gallery.toAlbum")}
        </button>
      )}
    </div>
  );
}

/** Esc closes a dialog. The viewer below leaves the keys alone while one is open (see `dialogOpen`). */
function useDialogKeys(onClose: () => void) {
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && close.current();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}

export function Dialog(props: { wide?: boolean; onClose: () => void; children: ReactNode }) {
  useDialogKeys(props.onClose);
  return (
    <div className="dialog-back top" onClick={(e) => e.target === e.currentTarget && props.onClose()}>
      <div className={`dialog ${props.wide ? "wide" : ""}`} role="dialog" aria-modal="true">
        {props.children}
      </div>
    </div>
  );
}

/** Where chosen files go: an album there is, or a new one. */
export function AddToAlbumDialog(props: {
  session: SessionInfo;
  list: AlbumList;
  ids: number[];
  items: Item[];
  /** Proposed first: the album chosen last time. */
  last: number | null;
  onClose: () => void;
  /** Adds the files to the album; resolves once done. */
  onAdd: (album: number, name: string) => Promise<void>;
}) {
  const { list, ids } = props;
  const albums = useMemo(() => [...list.albums].sort(byName), [list]);
  const first = albums.find((a) => a.id === props.last) ?? albums[0];
  const [pick, setPick] = useState<number | "new">(first ? first.id : "new");
  const [name, setName] = useState("");
  const [error, setError] = useState<UiError | null>(null);
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (pick === "new") input.current?.focus();
  }, [pick === "new"]);

  const n = ids.length;
  const already = (album: AlbumInfo) => {
    const inside = new Set(album.ids);
    const k = ids.filter((id) => inside.has(id)).length;
    if (!k) return "";
    return ` · ${k === n ? tn("addAlbum.allThere", n) : tn("addAlbum.someThere", k)}`;
  };
  const chosen = props.items.filter((i) => ids.includes(i.id));

  const add = async () => {
    setError(null);
    setBusy(true);
    try {
      if (pick !== "new") {
        await props.onAdd(pick, albums.find((a) => a.id === pick)!.name);
      } else {
        const id = await api.createAlbum(props.session.session, name);
        await props.onAdd(id, name.trim());
      }
    } catch (e) {
      setError(e as UiError);
      setBusy(false);
    }
  };

  return (
    <Dialog wide onClose={props.onClose}>
      <h2>{tn("addAlbum.title", n)}</h2>
      <div className="album-pick">
        {albums.map((album) => {
          const cover = albumItems(album, props.items)[0];
          return (
            <div
              key={album.id}
              className={`dest-opt ${pick === album.id ? "on" : ""}`}
              role="radio"
              aria-checked={pick === album.id}
              onClick={() => setPick(album.id)}
            >
              <span className="radio" />
              <span className="ab-cover">{cover && <Thumb session={props.session.session} item={cover} />}</span>
              <div className="dest-text">
                <b>{album.name}</b>
                <span className="muted small">
                  {album.ids.length ? itemsLabel(album.ids.length) : t("albums.empty")}
                  {already(album)}
                </span>
              </div>
            </div>
          );
        })}
        <div
          className={`dest-opt ${pick === "new" ? "on" : ""}`}
          role="radio"
          aria-checked={pick === "new"}
          onClick={() => setPick("new")}
        >
          <span className="radio" />
          <div className="dest-text">
            <b>{t("albums.new")}</b>
            <input
              ref={input}
              className="name-input"
              maxLength={80}
              placeholder={t("addAlbum.placeholder")}
              value={name}
              onChange={(e) => {
                setName(e.target.value);
                setPick("new");
                setError(null);
              }}
              onKeyDown={(e) => e.key === "Enter" && !busy && name.trim() && add()}
            />
          </div>
        </div>
      </div>
      {error && <p className="err">{errorText(error)}</p>}
      <p className="muted small">
        {list.links ? t("addAlbum.noSpace") : t("addAlbum.copies", { size: bytes(sum(chosen)) })}
      </p>
      <div className="actions-row end">
        <button className="secondary" onClick={props.onClose}>
          {t("common.cancel")}
        </button>
        <button disabled={busy || (pick === "new" && !name.trim())} onClick={add}>
          {t("addAlbum.add")}
        </button>
      </div>
    </Dialog>
  );
}

/** The name of a new album, or a new name for one. */
export function NameDialog(props: {
  session: SessionInfo;
  folder: string;
  album: AlbumInfo | null;
  onClose: () => void;
  onDone: (album: number) => void;
}) {
  const { album } = props;
  const [name, setName] = useState(album?.name ?? "");
  const [error, setError] = useState<UiError | null>(null);
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.select(), []);

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      if (album) {
        await api.renameAlbum(props.session.session, album.id, name);
        props.onDone(album.id);
      } else {
        props.onDone(await api.createAlbum(props.session.session, name));
      }
    } catch (e) {
      setError(e as UiError);
      setBusy(false);
    }
  };

  return (
    <Dialog wide onClose={props.onClose}>
      <h2>{t(album ? "nameDialog.rename" : "albums.new")}</h2>
      <input
        ref={input}
        className="name-input"
        maxLength={80}
        placeholder={t("addAlbum.placeholder")}
        value={name}
        onChange={(e) => {
          setName(e.target.value);
          setError(null);
        }}
        onKeyDown={(e) => e.key === "Enter" && name.trim() && save()}
      />
      {error && <p className="err">{errorText(error)}</p>}
      <p className="muted small">
        {album
          ? rich("nameDialog.renameNote", "path", <code>{`Album\\${album.name}`}</code>)
          : rich("nameDialog.newNote", "path", <code>{`${props.folder}\\${name.trim() || "…"}`}</code>)}
      </p>
      <div className="actions-row end">
        <button className="secondary" onClick={props.onClose}>
          {t("common.cancel")}
        </button>
        <button disabled={busy || !name.trim()} onClick={save}>
          {t(album ? "nameDialog.save" : "nameDialog.create")}
        </button>
      </div>
    </Dialog>
  );
}

/** Asks before an album is deleted, or files are taken out of it. */
export function ConfirmDialog(props: {
  title: string;
  text: ReactNode;
  confirm: string;
  danger?: boolean;
  onClose: () => void;
  onConfirm: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  return (
    <Dialog onClose={props.onClose}>
      <h2>{props.title}</h2>
      <p>{props.text}</p>
      <div className="actions-row end">
        <button className="secondary" onClick={props.onClose}>
          {t("common.cancel")}
        </button>
        <button
          className={props.danger ? "danger" : ""}
          disabled={busy}
          onClick={() => {
            setBusy(true);
            props.onConfirm().finally(() => setBusy(false));
          }}
        >
          {props.danger && <Trash2 size={16} />}
          {props.confirm}
        </button>
      </div>
    </Dialog>
  );
}

/** The albums a file is in, for the viewer. */
export interface ViewerAlbums {
  of: (item: Item) => AlbumInfo[];
  onOpen: (album: number) => void;
  onAdd: (item: Item) => void;
}

/** The size of what would be added, for the toast after adding copies. */
export const chosenBytes = (ids: number[], items: Item[]) => {
  const set = new Set(ids);
  return bytes(sum(items.filter((i) => set.has(i.id))));
};
