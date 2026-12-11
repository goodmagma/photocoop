import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { Check, Expand, Film, Image as ImageIcon, Images, LayoutGrid, MapPin, MessageCircle, Play, Plus } from "lucide-react";
import { thumbUrl, type Item, type SessionInfo } from "../api";
import { bytes, dayTitle, eta, items as itemsLabel, monthTitle, wallClock } from "../format";
import { num, t, tn, type Key } from "../i18n";
import { rich, TriCheck } from "../ui";
import type { ViewerFolders } from "./Folders";
import { Preview } from "./Preview";
import { Viewer } from "./Viewer";

export type Filter = "all" | "camera" | "video" | "screenshot" | "whatsapp";
/** In the archive: files with a known place, without one, or both. */
export type PlaceFilter = "any" | "with" | "without";

export interface GridView {
  view: "years" | "months" | "days";
  filter: Filter;
  place: PlaceFilter;
  onlyNew: boolean;
  /** Smallest tile side, in pixels. */
  zoom: number;
  /** A year to show at the top once the months are laid out. */
  scrollTo: string | null;
}

interface Props {
  session: SessionInfo;
  items: Item[];
  selected: Set<number>;
  setSelected: (update: (s: Set<number>) => Set<number>) => void;
  view: GridView;
  setView: (update: (v: GridView) => GridView) => void;
  /** Copies the files chosen: into the archive by date, or into a folder of the user. */
  onCopy: (ids: number[], toFolder: boolean) => void;
  /** Where the grid was scrolled to, kept while the copy screens are shown. */
  scrolled: { current: number };
  /** For the archive gallery, where a click opens the viewer unless files are being chosen. */
  gallery?: Gallery;
}

export interface Gallery {
  /** The archive folder is being checked for changes made by hand. */
  checking: boolean;
  path: string;
  onAdd: () => void;
  mapOn: boolean;
  /** Shows the place of a file on the map. */
  onMap: (item: Item) => void;
  /** Files are being chosen, to move them: a click selects instead of opening. */
  selecting: boolean;
  /** Starts choosing files. */
  onSelect: () => void;
  /** The bar at the bottom while files are chosen. */
  bar: ReactNode;
  /** Replaces the grouping and the filters: the top of a folder. */
  head?: ReactNode;
  /** The folder of the file shown in the viewer. */
  folders?: ViewerFolders;
}

const GAP = 4;
const PAD = 18;
const HEADER = 52;
const GROUP_SPACE = 8;
/** Room for the bar at the bottom; the gallery has none. */
const BOTTOM = 110;
const GALLERY_BOTTOM = 24;
/** Rows drawn beyond the visible area, in pixels. */
const OVERSCAN = 900;
/** Rough copy speeds, verification included, for the time estimate. */
const SPEED = { phone: 30e6, folder: 100e6, archive: 100e6 };

interface Group {
  key: string;
  year: string;
  title: string;
  from: number;
  to: number;
}

type Row =
  | { kind: "head"; top: number; group: number }
  | { kind: "tiles"; top: number; group: number; from: number; to: number };

const matches = (item: Item, filter: Filter) => {
  switch (filter) {
    case "camera":
      return item.origin === "camera";
    case "video":
      return item.kind === "video";
    case "screenshot":
      return item.origin === "screenshot";
    case "whatsapp":
      return item.origin === "whatsapp";
    default:
      return true;
  }
};

function groupsOf(list: Item[], view: GridView["view"]): Group[] {
  const groups: Group[] = [];
  for (let i = 0; i < list.length; i++) {
    const taken = list[i].taken;
    const d = taken === null ? null : wallClock(taken);
    const year = d ? String(d.getUTCFullYear()) : "";
    const key = !d
      ? "none"
      : view === "days"
        ? d.toISOString().slice(0, 10)
        : view === "months"
          ? d.toISOString().slice(0, 7)
          : year;
    const last = groups[groups.length - 1];
    if (last && last.key === key) {
      last.to = i + 1;
    } else {
      const title = !d ? t("grid.noDate") : view === "days" ? dayTitle(d) : view === "months" ? monthTitle(d) : year;
      groups.push({ key, year, title, from: i, to: i + 1 });
    }
  }
  return groups;
}

export function GridScreen({ session, items, selected, setSelected, view, setView, onCopy, scrolled, gallery }: Props) {
  const onlyNew = view.onlyNew && !gallery;
  const place = gallery ? view.place : "any";
  const list = useMemo(
    () =>
      items.filter(
        (i) =>
          matches(i, view.filter) && !(onlyNew && i.archived) && (place === "any" || i.place === (place === "with")),
      ),
    [items, view.filter, onlyNew, place],
  );
  const [preview, setPreview] = useState<number | null>(null);
  const listRef = useRef(list);
  listRef.current = list;
  const lastClicked = useRef<number | null>(null);

  // In the gallery a click opens the file, unless files are being chosen.
  const opens = !!gallery && !gallery.selecting;
  const picking = !gallery || gallery.selecting;
  const onTile = useCallback(
    (idx: number, shift: boolean) => {
      if (opens) {
        setPreview(idx);
        return;
      }
      const list = listRef.current;
      const from = lastClicked.current;
      setSelected((sel) => {
        const next = new Set(sel);
        if (shift && from !== null && from < list.length) {
          for (let k = Math.min(from, idx); k <= Math.max(from, idx); k++) next.add(list[k].id);
        } else if (next.has(list[idx].id)) {
          next.delete(list[idx].id);
        } else {
          next.add(list[idx].id);
        }
        return next;
      });
      lastClicked.current = idx;
    },
    [setSelected, opens],
  );

  const setGroup = (from: number, to: number, on: boolean) =>
    setSelected((sel) => {
      const next = new Set(sel);
      for (let k = from; k < to; k++) {
        if (on) next.add(list[k].id);
        else next.delete(list[k].id);
      }
      return next;
    });

  const filters: [Filter, Key][] = [
    ["all", "filter.all"],
    ["camera", "filter.camera"],
    ["video", "filter.video"],
    ["screenshot", "filter.screenshot"],
  ];
  if (items.some((i) => i.origin === "whatsapp")) filters.push(["whatsapp", "filter.whatsapp"]);
  const pick = (change: Partial<GridView>) => {
    lastClicked.current = null;
    scrolled.current = 0;
    setView((v) => ({ ...v, ...change }));
  };

  return (
    <div className={`gridscreen ${gallery ? "archive-view" : ""}`}>
      <div className="toolbar">
        {gallery?.head ?? (
          <>
            <div className="seg" role="group" aria-label={t("grid.groupBy")}>
              {(["years", "months", "days"] as const).map((v) => (
                <button key={v} className={view.view === v ? "on" : ""} onClick={() => pick({ view: v })}>
                  {t(`grid.${v}`)}
                </button>
              ))}
            </div>
            <div className="chips">
              {filters.map(([f, key]) => (
                <button key={f} className={`chip ${view.filter === f ? "on" : ""}`} onClick={() => pick({ filter: f })}>
                  {t(key)}
                </button>
              ))}
              <span className="chip-sep" />
              {gallery ? (
                (["with", "without"] as const).map((p) => (
                  <button
                    key={p}
                    className={`chip ${view.place === p ? "on" : ""}`}
                    onClick={() => pick({ place: view.place === p ? "any" : p })}
                  >
                    {p === "with" && <MapPin size={14} className="ic" />}
                    {t(p === "with" ? "filter.withPlace" : "filter.withoutPlace")}
                  </button>
                ))
              ) : (
                <button className={`chip ${view.onlyNew ? "on" : ""}`} onClick={() => pick({ onlyNew: !view.onlyNew })}>
                  {t("filter.onlyNew")}
                </button>
              )}
            </div>
          </>
        )}
        <span className="spacer" />
        {gallery && !gallery.selecting && items.length > 0 && (
          <button className="secondary small" onClick={gallery.onSelect}>
            {t("grid.select")}
          </button>
        )}
        {gallery && !gallery.head && (
          <span className="astats">
            {gallery.checking && (
              <span className="checking">
                <span className="spinner small" />
                {t("gallery.checking")}
              </span>
            )}
            {items.length > 0 && `${itemsLabel(items.length)} · ${bytes(items.reduce((s, i) => s + i.size, 0))}`}
          </span>
        )}
        <label className="zoom" title={t("grid.zoom")}>
          <LayoutGrid size={16} />
          <input
            type="range"
            min={90}
            max={240}
            step={10}
            value={view.zoom}
            disabled={view.view === "years"}
            onChange={(e) => setView((v) => ({ ...v, zoom: Number(e.target.value) }))}
          />
        </label>
      </div>
      {items.length === 0 && gallery ? (
        <div className="center reading">
          <div className="done-icon">
            <Images size={40} />
          </div>
          <h1>{t("gallery.emptyTitle")}</h1>
          <p className="lead">{rich("gallery.emptyLead", "path", <b>{gallery.path}</b>)}</p>
          <button className="big" onClick={gallery.onAdd}>
            <Plus size={18} />
            {t("home.add")}
          </button>
        </div>
      ) : items.length === 0 ? (
        <div className="empty">{t("grid.nothing")}</div>
      ) : list.length === 0 ? (
        <div className="empty">{t("grid.empty")}</div>
      ) : view.view === "years" ? (
        <Years
          session={session}
          list={list}
          gallery={!!gallery}
          onYear={(year) => pick({ view: "months", scrollTo: year })}
        />
      ) : (
        <Tiles
          session={session}
          list={list}
          view={view}
          selected={selected}
          onTile={onTile}
          onZoom={setPreview}
          onGroup={setGroup}
          onScrolled={() => setView((v) => (v.scrollTo ? { ...v, scrollTo: null } : v))}
          scrolled={scrolled}
          gallery={!!gallery}
          picking={picking}
        />
      )}
      {gallery?.selecting && gallery.bar}
      {!gallery && (
        <BottomBar
          session={session}
          list={list}
          items={items}
          selected={selected}
          onClear={() => setSelected(() => new Set())}
          onSelect={(ids) => setSelected(() => new Set(ids))}
          onCopy={onCopy}
        />
      )}
      {preview !== null && list[preview] && gallery && (
        <Viewer
          session={session}
          list={list}
          index={preview}
          setIndex={setPreview}
          onClose={() => setPreview(null)}
          mapOn={gallery.mapOn}
          onMap={(item) => {
            setPreview(null);
            gallery.onMap(item);
          }}
          folders={
            gallery.folders && {
              ...gallery.folders,
              onOpen: (path) => {
                setPreview(null);
                gallery.folders?.onOpen(path);
              },
            }
          }
        />
      )}
      {preview !== null && list[preview] && !gallery && (
        <Preview
          session={session}
          list={list}
          index={preview}
          setIndex={setPreview}
          selected={selected.has(list[preview].id)}
          onToggle={() => {
            const id = list[preview].id;
            setSelected((sel) => {
              const next = new Set(sel);
              if (!next.delete(id)) next.add(id);
              return next;
            });
          }}
          onClose={() => setPreview(null)}
        />
      )}
    </div>
  );
}

interface TilesProps {
  session: SessionInfo;
  list: Item[];
  view: GridView;
  selected: Set<number>;
  onTile: (idx: number, shift: boolean) => void;
  onZoom: (idx: number) => void;
  onGroup: (from: number, to: number, on: boolean) => void;
  onScrolled: () => void;
  scrolled: { current: number };
  /** The look of the archive: no marks of what is already in it. */
  gallery: boolean;
  /** Files can be chosen: circles to tick, a button to see one larger. */
  picking: boolean;
}

/** The months or days: only the rows on screen are drawn. */
function Tiles(props: TilesProps) {
  const { session, list, view, selected, onTile, onZoom, onGroup, onScrolled, scrolled, gallery, picking } = props;
  const scroller = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState({ width: 0, height: 0 });
  const [top, setTop] = useState(0);

  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const measure = () => setBox({ width: el.clientWidth, height: el.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const groups = useMemo(() => groupsOf(list, view.view), [list, view.view]);

  const layout = useMemo(() => {
    const inner = Math.max(0, box.width - 2 * PAD);
    const cols = Math.max(1, Math.floor((inner + GAP) / (view.zoom + GAP)));
    const tile = Math.max(40, (inner - GAP * (cols - 1)) / cols);
    const rows: Row[] = [];
    let y = 0;
    groups.forEach((g, group) => {
      rows.push({ kind: "head", top: y, group });
      y += HEADER;
      for (let i = g.from; i < g.to; i += cols) {
        rows.push({ kind: "tiles", top: y, group, from: i, to: Math.min(i + cols, g.to) });
        y += tile + GAP;
      }
      y += GROUP_SPACE;
    });
    return { cols, tile, rows, height: y + (gallery && !picking ? GALLERY_BOTTOM : BOTTOM) };
  }, [groups, box.width, view.zoom, gallery, picking]);

  // A new filter or grouping starts from the top; a year picked in the years view goes to it;
  // coming back from a copy goes back to where the grid was.
  const restored = useRef(false);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || !box.width) return;
    let y = restored.current ? 0 : scrolled.current;
    restored.current = true;
    if (view.scrollTo) {
      const g = groups.findIndex((g) => g.year === view.scrollTo);
      const row = layout.rows.find((r) => r.kind === "head" && r.group === g);
      y = row?.top ?? 0;
      onScrolled();
    }
    el.scrollTop = y;
    setTop(y);
    // Only when the content changes, not on every scroll or resize.
  }, [view.view, view.filter, view.place, view.onlyNew, box.width > 0]);

  // Zooming keeps the first visible photo in place: it is looked for in the layout on screen.
  const anchor = useRef<number | null>(null);
  const zoomRef = useRef(view.zoom);
  const onScreen = useRef(layout);
  if (zoomRef.current !== view.zoom) {
    zoomRef.current = view.zoom;
    const old = onScreen.current;
    const first = old.rows.find((r) => r.kind === "tiles" && r.top + old.tile >= top);
    anchor.current = first && first.kind === "tiles" ? first.from : null;
  }
  onScreen.current = layout;
  useLayoutEffect(() => {
    const el = scroller.current;
    if (anchor.current === null || !el) return;
    const row = layout.rows.find((r) => r.kind === "tiles" && r.from <= anchor.current! && anchor.current! < r.to);
    anchor.current = null;
    if (row) {
      el.scrollTop = Math.max(0, row.top - HEADER);
      setTop(el.scrollTop);
    }
  }, [layout]);

  const selectedIn = useMemo(
    () => groups.map((g) => list.slice(g.from, g.to).reduce((n, i) => n + (selected.has(i.id) ? 1 : 0), 0)),
    [groups, list, selected],
  );

  // The rows near the visible area.
  const { rows, tile } = layout;
  let first = 0;
  for (let lo = 0, hi = rows.length - 1; lo <= hi; ) {
    const mid = (lo + hi) >> 1;
    if (rows[mid].top < top - OVERSCAN) {
      first = mid;
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  const shown: Row[] = [];
  for (let r = first; r < rows.length && rows[r].top < top + box.height + OVERSCAN; r++) shown.push(rows[r]);

  // The header of the group at the top stays pinned, pushed up by the next one.
  let below = first;
  while (below < rows.length && rows[below].top <= top) below++;
  let pinned: { group: number; shift: number } | null = null;
  for (let r = below - 1; r >= 0 && !pinned; r--) {
    if (rows[r].kind === "head") pinned = { group: rows[r].group, shift: 0 };
  }
  for (let r = below; pinned && r < rows.length; r++) {
    if (rows[r].kind === "head") {
      pinned.shift = Math.min(0, rows[r].top - top - HEADER);
      break;
    }
  }

  const head = (group: number, style: CSSProperties, extra = "") => (
    <GroupHeader
      key={`h${group}${extra}`}
      className={extra}
      style={style}
      group={groups[group]}
      list={list}
      chosen={selectedIn[group]}
      onGroup={onGroup}
      gallery={gallery}
      picking={picking}
    />
  );

  return (
    <div
      className={`scroll ${selected.size || (gallery && picking) ? "selecting" : ""}`}
      ref={scroller}
      onScroll={(e) => {
        scrolled.current = e.currentTarget.scrollTop;
        setTop(scrolled.current);
      }}
    >
      {pinned &&
        top > 0 &&
        head(pinned.group, { marginBottom: -HEADER, transform: `translateY(${pinned.shift}px)`, zIndex: 4 }, "pinned")}
      <div style={{ height: layout.height }} />
      {shown.map((row) =>
        row.kind === "head" ? (
          head(row.group, { top: row.top })
        ) : (
          <div key={`r${row.from}`} className="vrow" style={{ top: row.top, height: tile }}>
            {list.slice(row.from, row.to).map((item, k) => (
              <Tile
                key={item.id}
                session={session.session}
                item={item}
                idx={row.from + k}
                size={tile}
                selected={selected.has(item.id)}
                onTile={onTile}
                onZoom={onZoom}
                gallery={gallery}
                picking={picking}
              />
            ))}
          </div>
        ),
      )}
    </div>
  );
}

function GroupHeader(props: {
  className: string;
  style: CSSProperties;
  group: Group;
  list: Item[];
  chosen: number;
  onGroup: (from: number, to: number, on: boolean) => void;
  gallery: boolean;
  picking: boolean;
}) {
  const { group, list, chosen } = props;
  const members = list.slice(group.from, group.to);
  const videos = members.filter((i) => i.kind === "video").length;
  const photos = members.length - videos;
  const fresh = members.filter((i) => !i.archived).length;
  const total = group.to - group.from;
  const meta = [photos ? tn("grid.photos", photos) : "", videos ? tn("grid.videos", videos) : ""]
    .filter(Boolean)
    .join(" · ");
  return (
    <div className={`group-h ${props.className}`} style={props.style}>
      <h3>{group.title}</h3>
      <span className="meta">
        {meta}
        {!props.gallery && " · "}
        {!props.gallery &&
          (fresh ? (
            <span className="new">{t("grid.toCopy", { n: num(fresh) })}</span>
          ) : (
            <span className="ok">
              <Check size={14} className="ic" /> {t("grid.inArchive")}
            </span>
          ))}
      </span>
      {props.picking && (
        <label className="gsel">
          <TriCheck
            checked={chosen === total}
            partial={chosen > 0 && chosen < total}
            onChange={(on) => props.onGroup(group.from, group.to, on)}
          />
          {t("grid.select")}
        </label>
      )}
    </div>
  );
}

const Tile = memo(function Tile(props: {
  session: number;
  item: Item;
  idx: number;
  size: number;
  selected: boolean;
  onTile: (idx: number, shift: boolean) => void;
  onZoom: (idx: number) => void;
  gallery: boolean;
  picking: boolean;
}) {
  const { item, idx } = props;
  const archived = item.archived !== null && !props.gallery;
  const whatsapp = item.origin === "whatsapp";
  return (
    <div
      className={`tile ${archived ? "copied" : ""} ${props.selected ? "selected" : ""}`}
      style={{ width: props.size, height: props.size }}
      title={item.name}
      onClick={(e) => props.onTile(idx, e.shiftKey)}
      onDoubleClick={() => props.onZoom(idx)}
    >
      <Thumb session={props.session} item={item} />
      {props.picking && (
        <>
          <span className="sel">
            <Check size={14} />
          </span>
          <button
            className="tile-zoom"
            title={t("grid.zoomIn")}
            onClick={(e) => {
              e.stopPropagation();
              props.onZoom(idx);
            }}
          >
            <Expand size={14} />
          </button>
        </>
      )}
      {item.kind === "video" && (
        <span className="badge-vid">
          <Play size={12} fill="currentColor" />
        </span>
      )}
      {(whatsapp || archived) && (
        <span className="badges">
          {whatsapp && (
            <span className="badge wa" title={t("grid.badgeWhatsapp")}>
              <MessageCircle size={12} />
            </span>
          )}
          {archived && (
            <span className="badge done" title={t("grid.badgeArchived")}>
              <Check size={13} />
            </span>
          )}
        </span>
      )}
    </div>
  );
});

/** The thumbnail of a file, or a plain sign when there is none. */
export function Thumb({ session, item }: { session: number; item: Item }) {
  const [failed, setFailed] = useState(false);
  useEffect(() => setFailed(false), [session, item.id]);
  if (failed) {
    return <span className="ph">{item.kind === "video" ? <Film size={22} /> : <ImageIcon size={22} />}</span>;
  }
  return (
    <img
      src={thumbUrl(session, item.id)}
      alt=""
      decoding="async"
      draggable={false}
      onError={() => setFailed(true)}
    />
  );
}

function Years(props: { session: SessionInfo; list: Item[]; gallery: boolean; onYear: (year: string) => void }) {
  const { session, list, onYear } = props;
  const years = useMemo(() => groupsOf(list, "years"), [list]);
  return (
    <div className="scroll">
      <div className="years">
        {years.map((g) => {
          const members = list.slice(g.from, g.to);
          const photos = members.filter((i) => i.kind === "photo");
          const pool = photos.length >= 3 ? photos : members;
          const picks = [0, 1, 2].map((k) => pool[Math.floor((k * pool.length) / 3)]).filter(Boolean);
          const fresh = members.filter((i) => !i.archived).length;
          return (
            <button key={g.key} className="year" onClick={() => g.year && onYear(g.year)}>
              <span className="mosaic">
                {picks.map((item, k) => (
                  <span key={k}>
                    <Thumb session={session.session} item={item} />
                  </span>
                ))}
              </span>
              <span className="ytitle">{g.title}</span>
              <span className="meta">
                {itemsLabel(members.length)}
                {!props.gallery && " · "}
                {!props.gallery &&
                  (fresh ? <span className="new">{t("grid.toCopy", { n: num(fresh) })}</span> : t("grid.allInArchive"))}
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

function BottomBar(props: {
  session: SessionInfo;
  list: Item[];
  items: Item[];
  selected: Set<number>;
  onClear: () => void;
  onSelect: (ids: number[]) => void;
  onCopy: (ids: number[], toFolder: boolean) => void;
}) {
  const sum = (l: Item[]) => l.reduce((s, i) => s + i.size, 0);
  if (props.selected.size) {
    const chosen = props.items.filter((i) => props.selected.has(i.id));
    const archived = chosen.filter((i) => i.archived).length;
    return (
      <div className="bottombar">
        <div className="bb-text">
          <span>
            <b>{tn("grid.selected", chosen.length)}</b> · {bytes(sum(chosen))}
          </span>
          {archived > 0 && <span className="bb-hint">{tn("grid.selectedArchived", archived)}</span>}
        </div>
        <span className="spacer" />
        <button className="ghost" onClick={props.onClear}>
          {t("grid.clearSelection")}
        </button>
        <button className="secondary" onClick={() => props.onCopy(chosen.map((i) => i.id), true)}>
          {t("grid.copyToFolder")}
        </button>
        <button onClick={() => props.onCopy(chosen.map((i) => i.id), false)}>{t("grid.copySelected")}</button>
      </div>
    );
  }
  const fresh = props.list.filter((i) => !i.archived);
  if (!fresh.length) {
    return (
      <div className="bottombar">
        <div className="bb-text">
          <span>
            <Check size={18} className="ic" /> {t("grid.allDone")}
          </span>
        </div>
      </div>
    );
  }
  // Nothing is copied without a choice: the new ones are one click away, but still a click.
  const size = sum(fresh);
  return (
    <div className="bottombar">
      <div className="bb-text">
        <span>
          <b>{t("grid.newCount", { n: num(fresh.length) })}</b> · {bytes(size)} · {eta(size / SPEED[props.session.kind])}
        </span>
        <span className="bb-hint">{t("grid.hint")}</span>
      </div>
      <span className="spacer" />
      <button className="ghost" onClick={() => props.onSelect(fresh.map((i) => i.id))}>
        {tn("grid.selectNew", fresh.length)}
      </button>
      <button className="secondary" disabled>
        {t("grid.copyToFolder")}
      </button>
      <button disabled>{t("grid.copySelected")}</button>
    </div>
  );
}
