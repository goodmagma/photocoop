import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { Check, HardDrive, LayoutGrid, MapPin, Plus, Trash2, X } from "lucide-react";
import { errorText, isNew, pickable, type Item, type SessionInfo } from "../api";
import type { Find } from "../find";
import { bytes, dayRange, eta, items as itemsLabel, placeName } from "../format";
import { byPlace, groupsOf, yearOf, type Arranged, type Block, type Group } from "../groups";
import { HenNest, HenReading } from "../hen";
import { num, t, tn, type Key } from "../i18n";
import { usePlaces, type Places } from "../places";
import { findSpot, type Spot } from "../spot";
import { dialogOpen, rich, TriCheck } from "../ui";
import { FindBar, NothingFound } from "./FindBar";
import type { ViewerFolders } from "./Folders";
import { MapPane } from "./MapView";
import { Preview } from "./Preview";
import { ArchiveStep } from "./Reading";
import { Thumb, Tile } from "./Tile";
import { Viewer } from "./Viewer";

export type Filter = "camera" | "video" | "screenshot" | "whatsapp";
/** In the archive: files with a known place, without one, or both. */
export type PlaceFilter = "any" | "with" | "without";

export interface GridView {
  view: "years" | "months" | "days" | "places" | "map";
  /** The only year to show, chosen in the years view, where there is none; null for all of them. */
  year: string | null;
  /** The kinds of files to show, together; none of them means all the files. */
  filters: Filter[];
  place: PlaceFilter;
  onlyNew: boolean;
  /** Smallest tile side, in pixels. */
  zoom: number;
  /** Files to show on the map once it is open. */
  focus: number[] | null;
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
  /** Asks to delete files from the phone; not for a folder. */
  onDelete?: (ids: number[]) => void;
  /** Where the grid was scrolled to, kept while the copy screens are shown. */
  scrolled: { current: number };
  /** Whether the map may be downloaded; null until the user is asked. */
  mapOn: boolean | null;
  onMapSetting: (on: boolean) => void;
  /** The disk of the archive is not connected: what was already copied is not known. */
  archiveAway?: boolean;
  /** For the archive gallery, where a click opens the viewer unless files are being chosen. */
  gallery?: Gallery;
}

export interface CheckCount {
  checked: number;
  total: number;
}

export interface Gallery {
  /** The archive folder is being checked for changes made by hand. */
  checking: boolean;
  /** How far the check is; null while its folders are being walked through. */
  checkCount: CheckCount | null;
  path: string;
  onAdd: () => void;
  /** Shows the place of a file on the map of the archive; without it, the map is in this view. */
  onMap?: (item: Item) => void;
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
  /** Deletes the file shown in the viewer, where that is possible; fails with the reason. */
  onDelete?: (item: Item) => Promise<void>;
  /** The search by description, when it can be used. */
  find?: Find | null;
}

const GAP = 4;
const PAD = 18;
const HEADER = 52;
/** The title of a place, inside a month. */
const PLACE_HEADER = 44;
const GROUP_SPACE = 8;
/** Room for the bar at the bottom; the gallery has none. */
const BOTTOM = 110;
const GALLERY_BOTTOM = 24;
/** Rows drawn beyond the visible area, in pixels. */
const OVERSCAN = 900;
/** How many photos to show when none stands out. */
const NEAREST = 200;
/** Rough copy speeds, verification included, for the time estimate. */
const SPEED = { phone: 30e6, folder: 100e6, archive: 100e6 };

type Row =
  | { kind: "head"; top: number; group: number }
  | { kind: "place"; top: number; group: number; block: number }
  | { kind: "tiles"; top: number; group: number; from: number; to: number };

/** Of a group, how many files are chosen, among those that choosing the group takes. */
interface Chosen {
  n: number;
  of: number;
}

const isDiscarded = (item: Item) => item.discarded;

const chosenOf = (list: Item[], selected: Set<number>, { from, to }: { from: number; to: number }): Chosen => {
  const files = pickable(list.slice(from, to), isDiscarded);
  return { n: files.reduce((n, i) => n + (selected.has(i.id) ? 1 : 0), 0), of: files.length };
};

/** A file that any of the filters asks for: they add up. A video of the camera is asked for by two. */
const matches = (item: Item, filters: Filter[]) =>
  !filters.length || filters.some((f) => (f === "video" ? item.kind === "video" : item.origin === f));

/** An archive folder that already had files when it was chosen: they show up once read. */
function FirstCheck({ gallery }: { gallery: Gallery }) {
  const count = gallery.checkCount;
  return (
    <div className="center reading first-check">
      <HenReading />
      <h1>{t("gallery.checkingTitle")}</h1>
      <p className="lead">{rich("gallery.checkingLead", "path", <b>{gallery.path}</b>)}</p>
      <ul className="places">
        <ArchiveStep checked={count?.checked ?? 0} total={count?.total ?? null} />
      </ul>
    </div>
  );
}

export function GridScreen(props: Props) {
  const { session, items, selected, setSelected, view, setView, onCopy, onDelete } = props;
  const { scrolled, mapOn, gallery, archiveAway } = props;
  const onlyNew = view.onlyNew && !gallery;
  // What was looked for takes the place of the view, whichever it is.
  const find = gallery?.find;
  const found = find?.result ?? null;
  const map = view.view === "map" && !found;
  const place = gallery && !map ? view.place : "any";
  /** What the filters ask for, already copied or not. */
  const asked = useMemo(
    () =>
      items.filter(
        (i) =>
          matches(i, view.filters) &&
          (!view.year || yearOf(i) === view.year) &&
          (place === "any" || i.place === (place === "with")),
      ),
    [items, view.filters, view.year, place],
  );
  const sorted = useMemo(() => (onlyNew ? asked.filter(isNew) : asked), [asked, onlyNew]);
  const places = usePlaces(session, items, map || view.view === "places");
  const { known, unread } = places;
  const nearest = find?.nearest;
  const arranged = useMemo((): Arranged => {
    if (found) {
      const byId = new Map(sorted.map((i) => [i.id, i]));
      const known = (ids: number[]) => ids.map((id) => byId.get(id)).filter((i) => i !== undefined);
      const clear = known(found.ids.slice(0, found.clear));
      const list = clear.length || !nearest ? clear : known(found.ids).slice(0, NEAREST);
      const title = t(clear.length ? "find.title" : "find.nearest", { text: found.text });
      return { list, groups: [{ key: "found", year: "", title, from: 0, to: list.length }], blocks: [] };
    }
    if (view.view === "places" && known) return byPlace(sorted, known, unread);
    const groups = view.view === "months" || view.view === "days" ? groupsOf(sorted, view.view) : [];
    return { list: sorted, groups, blocks: [] };
  }, [sorted, view.view, known, unread, found, nearest]);
  const { list } = arranged;

  // The file shown large, among the files of the grid or some of the map. The order may change
  // meanwhile, and the file may leave the list. In the archive, the one that took its place is
  // shown. From a phone nothing is: it would have to be read, and after a deletion the phone may
  // not answer for a while.
  const [preview, setPreview] = useState<{ id: number; among: number[] | null } | null>(null);
  const previewAt = useRef(0);
  const previewList = useMemo(() => {
    if (!preview?.among) return list;
    const byId = new Map(items.map((i) => [i.id, i]));
    return preview.among.map((id) => byId.get(id)).filter((i) => i !== undefined);
  }, [preview?.among, list, items]);
  let previewIndex = preview ? previewList.findIndex((i) => i.id === preview.id) : -1;
  if (preview && previewIndex < 0 && gallery) previewIndex = Math.min(previewAt.current, previewList.length - 1);
  previewAt.current = previewIndex;
  const setPreviewIndex = (i: number) => setPreview((p) => p && { ...p, id: previewList[i].id });
  const closePreview = () => setPreview(null);
  const previewGone = preview !== null && previewIndex < 0;
  useEffect(() => {
    if (previewGone) setPreview(null);
  }, [previewGone]);

  // The key for the files chosen; for the file shown large, see Preview.
  const canDelete = onDelete !== undefined && previewIndex < 0 && selected.size > 0;
  useEffect(() => {
    if (!canDelete) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Delete" || e.repeat || dialogOpen()) return;
      e.preventDefault();
      onDelete?.([...selected]);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [canDelete, onDelete, selected]);

  const listRef = useRef(list);
  listRef.current = list;
  const lastClicked = useRef<number | null>(null);

  // In the gallery a click opens the file, unless files are being chosen.
  const opens = !!gallery && !gallery.selecting;
  const picking = !gallery || gallery.selecting;
  /** Chooses a file of `list`, or with Shift those from the last one clicked. */
  const choose = useCallback(
    (list: Item[], idx: number, shift: boolean) => {
      const { id } = list[idx];
      const from = shift ? list.findIndex((i) => i.id === lastClicked.current) : -1;
      setSelected((sel) => {
        const next = new Set(sel);
        if (from >= 0) {
          for (const i of pickable(list.slice(Math.min(from, idx), Math.max(from, idx) + 1), isDiscarded)) next.add(i.id);
          next.add(id);
        } else if (!next.delete(id)) {
          next.add(id);
        }
        return next;
      });
      lastClicked.current = id;
    },
    [setSelected],
  );
  const onZoom = useCallback((idx: number) => setPreview({ id: listRef.current[idx].id, among: null }), []);
  const onTile = useCallback(
    (idx: number, shift: boolean) => (opens ? onZoom(idx) : choose(listRef.current, idx, shift)),
    [opens, onZoom, choose],
  );

  const selectAll = useCallback(
    (ids: number[], on: boolean) =>
      setSelected((sel) => {
        const next = new Set(sel);
        for (const id of ids) {
          if (on) next.add(id);
          else next.delete(id);
        }
        return next;
      }),
    [setSelected],
  );
  const setGroup = (from: number, to: number, on: boolean) =>
    selectAll(
      (on ? pickable(list.slice(from, to), isDiscarded) : list.slice(from, to)).map((i) => i.id),
      on,
    );

  const filters: [Filter, Key][] = [
    ["camera", "filter.camera"],
    ["video", "filter.video"],
    ["screenshot", "filter.screenshot"],
  ];
  if (items.some((i) => i.origin === "whatsapp")) filters.push(["whatsapp", "filter.whatsapp"]);
  /** What the map was opened from: coming back to it, the grid is where it was. */
  const beforeMap = useRef<GridView["view"] | null>(null);
  /** Where the user is, for when the filters or the grouping change; null at the top. */
  const spot = useRef<Spot | null>(null);
  const pick = (change: Partial<GridView>) => {
    lastClicked.current = null;
    if (change.view === "years") {
      change = { ...change, year: null };
      spot.current = null;
    }
    if (found && change.view) {
      find?.close();
      // Back to what was there before the search, where it was.
      if (change.view === view.view && !change.focus) return;
    }
    if (change.view === "map") {
      if (!map) beforeMap.current = view.view;
    } else if (!map || change.view !== beforeMap.current) {
      scrolled.current = 0;
      beforeMap.current = null;
    }
    setView((v) => ({ ...v, focus: null, ...change }));
  };
  const toggle = (f: Filter) =>
    pick({ filters: view.filters.includes(f) ? view.filters.filter((o) => o !== f) : [...view.filters, f] });
  const toMap = (ids: number[]) => pick({ view: "map", focus: ids });
  const onFocused = useCallback(() => setView((v) => (v.focus ? { ...v, focus: null } : v)), [setView]);

  return (
    <div className={`gridscreen ${gallery ? "archive-view" : ""} ${map ? "with-map" : ""}`}>
      <div className="toolbar">
        {gallery?.head ?? (
          <>
            <div className="seg" role="group" aria-label={t("grid.groupBy")}>
              {(["years", "months", "days", "places", "map"] as const).map((v) => (
                <button
                  key={v}
                  className={view.view === v && !found ? "on" : ""}
                  onClick={() => pick({ view: v })}
                >
                  {t(`grid.${v}`)}
                </button>
              ))}
            </div>
            <div className="chips">
              {view.year && (
                <>
                  <button className="chip on" title={t("filter.allYears")} onClick={() => pick({ year: null })}>
                    {view.year}
                    <X size={14} className="ic end" />
                  </button>
                  <span className="chip-sep" />
                </>
              )}
              <button
                className={`chip ${view.filters.length ? "" : "on"}`}
                aria-pressed={!view.filters.length}
                onClick={() => pick({ filters: [] })}
              >
                {t("filter.all")}
              </button>
              {filters.map(([f, key]) => {
                const on = view.filters.includes(f);
                return (
                  <button key={f} className={`chip ${on ? "on" : ""}`} aria-pressed={on} onClick={() => toggle(f)}>
                    {t(key)}
                  </button>
                );
              })}
              {!(gallery && map) && <span className="chip-sep" />}
              {gallery && map ? null : gallery ? (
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
            {gallery.checking && items.length > 0 && (
              <span className="checking">
                <span className="spinner small" />
                {gallery.checkCount
                  ? t("gallery.checkingCount", {
                      done: num(gallery.checkCount.checked),
                      total: num(gallery.checkCount.total),
                    })
                  : t("gallery.checking")}
              </span>
            )}
            {items.length > 0 && `${itemsLabel(items.length)} · ${bytes(items.reduce((s, i) => s + i.size, 0))}`}
          </span>
        )}
        {!map && (
          <label className="zoom" title={t("grid.zoom")}>
            <LayoutGrid size={16} />
            <input
              type="range"
              min={90}
              max={240}
              step={10}
              value={view.zoom}
              disabled={view.view === "years" && !found}
              onChange={(e) => setView((v) => ({ ...v, zoom: Number(e.target.value) }))}
            />
          </label>
        )}
      </div>
      {find && items.length > 0 && <FindBar find={find} />}
      {archiveAway && (
        <div className="placebar">
          <HardDrive size={16} className="ic" />
          <span>{t("grid.archiveAway")}</span>
        </div>
      )}
      {((view.view === "places" && !found) || (map && mapOn)) && <PlaceBar places={places} />}
      {items.length === 0 && gallery?.checking ? (
        <FirstCheck gallery={gallery} />
      ) : items.length === 0 && gallery ? (
        <div className="center reading">
          <HenNest />
          <h1>{t("gallery.emptyTitle")}</h1>
          <p className="lead">{rich("gallery.emptyLead", "path", <b>{gallery.path}</b>)}</p>
          <button className="big" onClick={gallery.onAdd}>
            <Plus size={18} />
            {t("home.add")}
          </button>
        </div>
      ) : items.length === 0 ? (
        <div className="empty">{t("grid.nothing")}</div>
      ) : list.length === 0 && find && found ? (
        <NothingFound find={find} filtered={found.clear > 0 || find.nearest} />
      ) : list.length === 0 ? (
        <div className="empty">{t("grid.empty")}</div>
      ) : view.view === "years" && !found ? (
        <Years
          session={session}
          list={list}
          selected={selected}
          gallery={!!gallery}
          picking={picking}
          onGroup={setGroup}
          onYear={(year) => pick({ view: "months", year })}
        />
      ) : map ? (
        <MapPane
          session={session}
          list={list}
          places={places}
          mapOn={mapOn}
          onMapSetting={props.onMapSetting}
          onBack={() => pick({ view: "months" })}
          focus={view.focus}
          onFocused={onFocused}
          selected={selected}
          picking={picking}
          gallery={!!gallery}
          onChoose={choose}
          onSelect={selectAll}
          onOpen={(id, among) => setPreview({ id, among })}
        />
      ) : view.view === "places" && !known && !found ? (
        <div className="center reading">
          <span className="spinner" />
        </div>
      ) : (
        <Tiles
          // The results have a scroll position of their own.
          key={found ? "found" : "all"}
          session={session}
          arranged={arranged}
          view={view}
          looked={found && arranged.groups[0].title}
          selected={selected}
          onTile={onTile}
          onZoom={onZoom}
          onGroup={setGroup}
          onPlace={(block) => toMap(list.slice(block.from, block.to).map((i) => i.id))}
          reading={places.reading}
          scrolled={found && find ? find.scrolled : scrolled}
          spot={found ? null : spot}
          gallery={!!gallery}
          picking={picking}
        />
      )}
      {gallery?.selecting && gallery.bar}
      {!gallery && (
        <BottomBar
          session={session}
          list={list}
          asked={asked}
          items={items}
          hint={map && mapOn ? "map.chooseHint" : view.view === "years" ? "grid.hintYears" : "grid.hint"}
          selected={selected}
          onClear={() => setSelected(() => new Set())}
          onSelect={(ids) => setSelected(() => new Set(ids))}
          onCopy={onCopy}
          onDelete={onDelete}
        />
      )}
      {previewIndex >= 0 && gallery && (
        <Viewer
          session={session}
          list={previewList}
          index={previewIndex}
          setIndex={setPreviewIndex}
          onClose={closePreview}
          mapOn={mapOn === true}
          onMap={(item) => {
            closePreview();
            if (gallery.onMap) gallery.onMap(item);
            else toMap([item.id]);
          }}
          onDelete={gallery.onDelete}
          folders={
            gallery.folders && {
              ...gallery.folders,
              onOpen: (path) => {
                closePreview();
                gallery.folders?.onOpen(path);
              },
            }
          }
        />
      )}
      {previewIndex >= 0 && !gallery && (
        <Preview
          session={session}
          list={previewList}
          index={previewIndex}
          setIndex={setPreviewIndex}
          selected={selected.has(previewList[previewIndex].id)}
          onToggle={() => choose(previewList, previewIndex, false)}
          onDelete={onDelete && ((item) => onDelete([item.id]))}
          onClose={closePreview}
        />
      )}
    </div>
  );
}

/** How far the reading of the places is, or why it stopped. */
function PlaceBar({ places: { progress, error, retry } }: { places: Places }) {
  if (error) {
    return (
      <div className="placebar">
        <span>{errorText(error)}</span>
        {error.code !== "noPlaces" && (
          <button className="secondary small" onClick={retry}>
            {t("common.retry")}
          </button>
        )}
      </div>
    );
  }
  if (!progress) return null;
  return (
    <div className="placebar">
      <span className="spinner small" />
      <span>
        <b>{t("places.reading")}</b> · {t("places.progress", { done: num(progress.done), total: num(progress.total) })}
      </span>
      <div className="bar">
        <div style={{ width: `${(100 * progress.done) / Math.max(1, progress.total)}%` }} />
      </div>
      <span className="muted">{t("places.readingHint")}</span>
    </div>
  );
}

interface TilesProps {
  session: SessionInfo;
  arranged: Arranged;
  view: GridView;
  /** What was looked for, when these are the photos found. */
  looked: string | null;
  selected: Set<number>;
  onTile: (idx: number, shift: boolean) => void;
  onZoom: (idx: number) => void;
  onGroup: (from: number, to: number, on: boolean) => void;
  /** Shows the files of a place on the map. */
  onPlace: (block: Block) => void;
  /** The places are still being read. */
  reading: boolean;
  scrolled: { current: number };
  /** Where the user is in the list; null when a new list starts from the top, as the photos found. */
  spot: { current: Spot | null } | null;
  /** The look of the archive: no marks of what is already in it. */
  gallery: boolean;
  /** Files can be chosen: circles to tick, a button to see one larger. */
  picking: boolean;
}

interface Layout {
  list: Item[];
  width: number;
  tile: number;
  rows: Row[];
  height: number;
}

type TileRow = Extract<Row, { kind: "tiles" }>;

/** The first row of photos not hidden by the title at the top, when scrolled `at`. */
const firstRow = ({ rows, tile }: Layout, at: number) =>
  rows.find((r): r is TileRow => r.kind === "tiles" && r.top + tile >= at + HEADER);

const headOf = ({ rows }: Layout, group: number) => rows.find((r) => r.kind === "head" && r.group === group);

const rowOf = ({ rows }: Layout, item: number) =>
  rows.find((r): r is TileRow => r.kind === "tiles" && r.from <= item && item < r.to);

/** Where the user is when scrolled `at`. The top of all the years is no place, that of one is. */
function spotAt(layout: Layout, at: number, year: string | null): Spot | null {
  const row = at > 0 || year ? firstRow(layout, at) : undefined;
  if (!row) return null;
  const head = (headOf(layout, row.group)?.top ?? 0) >= at;
  return { item: layout.list[row.from], head, offset: row.top - at };
}

/** The months, days or places: only the rows on screen are drawn. */
function Tiles(props: TilesProps) {
  const { session, arranged, view, selected, onTile, onZoom, onGroup, scrolled, spot, gallery, picking } = props;
  const { list, groups, blocks } = arranged;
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

  const layout = useMemo((): Layout => {
    const inner = Math.max(0, box.width - 2 * PAD);
    const cols = Math.max(1, Math.floor((inner + GAP) / (view.zoom + GAP)));
    const tile = Math.max(40, (inner - GAP * (cols - 1)) / cols);
    const rows: Row[] = [];
    let y = 0;
    const tiles = (group: number, from: number, to: number) => {
      for (let i = from; i < to; i += cols) {
        rows.push({ kind: "tiles", top: y, group, from: i, to: Math.min(i + cols, to) });
        y += tile + GAP;
      }
    };
    let block = 0;
    groups.forEach((g, group) => {
      rows.push({ kind: "head", top: y, group });
      y += HEADER;
      if (blocks.length) {
        for (; blocks[block]?.group === group; block++) {
          rows.push({ kind: "place", top: y, group, block });
          y += PLACE_HEADER;
          tiles(group, blocks[block].from, blocks[block].to);
        }
      } else {
        tiles(group, g.from, g.to);
      }
      y += GROUP_SPACE;
    });
    return { list, width: box.width, tile, rows, height: y + (gallery && !picking ? GALLERY_BOTTOM : BOTTOM) };
  }, [list, groups, blocks, box.width, view.zoom, gallery, picking]);

  /** What is listed, and how: the filters are in it by name, since their list is a new one each time. */
  const content = [view.view, view.year, view.filters, view.place, view.onlyNew, props.looked].join();

  // Where the grid was last put, and not by the user: `spot` changes only when the user scrolls,
  // so that filters turned on and off come back to the same photos.
  const placed = useRef<number | null>(null);
  const floor = useRef<HTMLDivElement>(null);
  const moveTo = (el: HTMLElement, y: number) => {
    // The last photos can be at the top too, with room under them: otherwise the title at the top
    // would be of another month, or of another year.
    if (floor.current) floor.current.style.minHeight = `${Math.max(0, y) + el.clientHeight}px`;
    el.scrollTop = Math.max(0, y);
    placed.current = el.scrollTop;
    // The browser tells of a scroll only when the position changes.
    scrolled.current = el.scrollTop;
    setTop(el.scrollTop);
  };

  // A new filter or grouping stays in the same month: at the top of the list, photos of another
  // year could be chosen by mistake. Coming back from a copy goes back to where the grid was.
  const restored = useRef(false);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || !box.width) return;
    const back = restored.current ? 0 : scrolled.current;
    restored.current = true;
    if (back || !spot?.current) {
      moveTo(el, back);
      if (spot) spot.current ??= spotAt(layout, back, view.year);
    } else {
      const { group, item } = findSpot(spot.current, list, groups);
      const row = item === null ? undefined : rowOf(layout, item);
      moveTo(el, row ? row.top - spot.current.offset : (headOf(layout, group)?.top ?? 0));
    }
    // Only when the content changes, not on every scroll or resize.
  }, [content, box.width > 0]);

  // Zooming, and places that arrive meanwhile, keep the first visible photo where it is: it is
  // looked for in the layout on screen. For a new filter or grouping see above.
  const onScreen = useRef({ layout, content });
  useLayoutEffect(() => {
    const el = scroller.current;
    const old = onScreen.current;
    onScreen.current = { layout, content };
    if (!el || !old.layout.width || old.layout === layout || old.content !== content) return;
    const at = el.scrollTop;
    if (!at) return;
    const first = firstRow(old.layout, at);
    if (!first) return;
    const id = old.layout.list[first.from].id;
    const row = rowOf(layout, layout.list.findIndex((i) => i.id === id));
    if (row && row.top !== first.top) moveTo(el, at + row.top - first.top);
  }, [layout, content]);

  const chosenIn = useMemo(() => {
    const count = (part: Group | Block) => chosenOf(list, selected, part);
    return { groups: groups.map(count), blocks: blocks.map(count) };
  }, [groups, blocks, list, selected]);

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
      chosen={chosenIn.groups[group]}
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
        const at = e.currentTarget.scrollTop;
        scrolled.current = at;
        setTop(at);
        if (placed.current !== null && Math.abs(at - placed.current) <= 1) return;
        placed.current = null;
        if (spot) spot.current = spotAt(layout, at, view.year);
        // The room under the last photos goes once it is out of sight.
        if (floor.current && at + e.currentTarget.clientHeight <= layout.height) floor.current.style.minHeight = "";
      }}
    >
      {pinned &&
        top > 0 &&
        head(pinned.group, { marginBottom: -HEADER, transform: `translateY(${pinned.shift}px)`, zIndex: 4 }, "pinned")}
      <div ref={floor} style={{ height: layout.height }} />
      {shown.map((row) =>
        row.kind === "head" ? (
          head(row.group, { top: row.top })
        ) : row.kind === "place" ? (
          <PlaceHeader
            key={`p${row.block}`}
            top={row.top}
            block={blocks[row.block]}
            chosen={chosenIn.blocks[row.block]}
            onGroup={onGroup}
            onPlace={props.onPlace}
            reading={props.reading}
            picking={picking}
          />
        ) : null,
      )}
      {shown.flatMap((row) =>
        row.kind === "tiles"
          ? list.slice(row.from, row.to).map((item, k) => (
              <Tile
                key={item.id}
                session={session.session}
                item={item}
                idx={row.from + k}
                left={PAD + k * (tile + GAP)}
                top={row.top}
                size={tile}
                selected={selected.has(item.id)}
                onTile={onTile}
                onZoom={onZoom}
                gallery={gallery}
                picking={picking}
              />
            ))
          : [],
      )}
    </div>
  );
}

/** Chooses all the files of a year, a month, a day or a place. */
function SelectGroup({ chosen, onChange }: { chosen: Chosen; onChange: (on: boolean) => void }) {
  return (
    <label className="gsel">
      <TriCheck checked={chosen.n === chosen.of} partial={chosen.n > 0 && chosen.n < chosen.of} onChange={onChange} />
      {t("grid.select")}
    </label>
  );
}

function GroupHeader(props: {
  className: string;
  style: CSSProperties;
  group: Group;
  list: Item[];
  chosen: Chosen;
  onGroup: (from: number, to: number, on: boolean) => void;
  gallery: boolean;
  picking: boolean;
}) {
  const { group, list, chosen } = props;
  const members = list.slice(group.from, group.to);
  const videos = members.filter((i) => i.kind === "video").length;
  const photos = members.length - videos;
  const fresh = members.filter(isNew).length;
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
          ) : members.some(isDiscarded) ? (
            t("grid.noneToCopy")
          ) : (
            <span className="ok">
              <Check size={14} className="ic" /> {t("grid.inArchive")}
            </span>
          ))}
      </span>
      {props.picking && <SelectGroup chosen={chosen} onChange={(on) => props.onGroup(group.from, group.to, on)} />}
    </div>
  );
}

/** Inside a month: the days in a place, and its name. */
function PlaceHeader(props: {
  top: number;
  block: Block;
  chosen: Chosen;
  onGroup: (from: number, to: number, on: boolean) => void;
  onPlace: (block: Block) => void;
  reading: boolean;
  picking: boolean;
}) {
  const { block, chosen } = props;
  const total = block.to - block.from;
  return (
    <div className="place-h" style={{ top: props.top, height: PLACE_HEADER }}>
      {block.place ? (
        <>
          {block.first && block.last && <b>{dayRange(block.first, block.last)}</b>}
          <button className="place-name" title={t("viewer.openMap")} onClick={() => props.onPlace(block)}>
            <MapPin size={14} />
            {placeName(block.place)}
          </button>
        </>
      ) : block.kind === "none" ? (
        <b>{t("filter.withoutPlace")}</b>
      ) : props.reading ? (
        <span className="place-none">
          <span className="spinner small" />
          {t("places.readingOne")}
        </span>
      ) : (
        <span className="place-none">{t("places.unread")}</span>
      )}
      <span className="meta">{num(total)}</span>
      {props.picking && <SelectGroup chosen={chosen} onChange={(on) => props.onGroup(block.from, block.to, on)} />}
    </div>
  );
}

/** A card for each year: a click opens it, in the months. */
function Years(props: {
  session: SessionInfo;
  list: Item[];
  selected: Set<number>;
  gallery: boolean;
  picking: boolean;
  onGroup: (from: number, to: number, on: boolean) => void;
  onYear: (year: string) => void;
}) {
  const { session, list, selected, onGroup, onYear } = props;
  const years = useMemo(() => groupsOf(list, "years"), [list]);
  const chosen = useMemo(() => years.map((g) => chosenOf(list, selected, g)), [years, list, selected]);
  return (
    <div className="scroll">
      <div className="years">
        {years.map((g, y) => {
          const members = list.slice(g.from, g.to);
          const photos = members.filter((i) => i.kind === "photo");
          const pool = photos.length >= 3 ? photos : members;
          const picks = [0, 1, 2].map((k) => pool[Math.floor((k * pool.length) / 3)]).filter(Boolean);
          const fresh = members.filter(isNew).length;
          return (
            <div key={g.key} className="year">
              <span className="mosaic">
                {picks.map((item, k) => (
                  <span key={k}>
                    <Thumb session={session.session} item={item} />
                  </span>
                ))}
              </span>
              <div className="yhead">
                {g.year ? (
                  <button className="ytitle" onClick={() => onYear(g.year)}>
                    {g.title}
                  </button>
                ) : (
                  <span className="ytitle">{g.title}</span>
                )}
                {props.picking && <SelectGroup chosen={chosen[y]} onChange={(on) => onGroup(g.from, g.to, on)} />}
              </div>
              <span className="meta">
                {itemsLabel(members.length)}
                {!props.gallery && " · "}
                {!props.gallery &&
                  (fresh ? (
                    <span className="new">{t("grid.toCopy", { n: num(fresh) })}</span>
                  ) : (
                    t(members.some(isDiscarded) ? "grid.noneToCopy" : "grid.allInArchive")
                  ))}
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

function BottomBar(props: {
  session: SessionInfo;
  list: Item[];
  /** What the filters ask for: with only the new ones asked for, `list` does not have the others. */
  asked: Item[];
  items: Item[];
  /** How to choose the files in what is shown. */
  hint: Key;
  selected: Set<number>;
  onClear: () => void;
  onSelect: (ids: number[]) => void;
  onCopy: (ids: number[], toFolder: boolean) => void;
  onDelete?: (ids: number[]) => void;
}) {
  const sum = (l: Item[]) => l.reduce((s, i) => s + i.size, 0);
  if (props.selected.size) {
    const chosen = props.items.filter((i) => props.selected.has(i.id));
    const archived = chosen.filter((i) => i.archived).length;
    const discarded = chosen.filter(isDiscarded).length;
    return (
      <div className="bottombar">
        <div className="bb-text">
          <span>
            <b>{tn("grid.selected", chosen.length)}</b> · {bytes(sum(chosen))}
          </span>
          {archived > 0 && <span className="bb-hint">{tn("grid.selectedArchived", archived)}</span>}
          {discarded > 0 && <span className="bb-hint">{tn("grid.selectedDiscarded", discarded)}</span>}
        </div>
        <span className="spacer" />
        <button className="ghost" onClick={props.onClear}>
          {t("grid.clearSelection")}
        </button>
        {props.onDelete && (
          <button
            className="ghost"
            title={t("phoneDelete.key")}
            onClick={() => props.onDelete?.(chosen.map((i) => i.id))}
          >
            <Trash2 size={16} />
            {t("phoneDelete.action")}
          </button>
        )}
        <button className="secondary" onClick={() => props.onCopy(chosen.map((i) => i.id), true)}>
          {t("grid.copyToFolder")}
        </button>
        <button onClick={() => props.onCopy(chosen.map((i) => i.id), false)}>{t("grid.copySelected")}</button>
      </div>
    );
  }
  const fresh = props.list.filter(isNew);
  if (!fresh.length) {
    // Nothing is asked for that could be in the archive: "all done" would be wrong.
    if (!props.asked.length) return null;
    return (
      <div className="bottombar">
        <div className="bb-text">
          <span>
            <Check size={18} className="ic" /> {t(props.asked.some(isDiscarded) ? "grid.allDoneSome" : "grid.allDone")}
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
        <span className="bb-hint">{t(props.hint)}</span>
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
