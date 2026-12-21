import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import L from "leaflet";
import "leaflet/dist/leaflet.css";
import Supercluster from "supercluster";
import { Map as MapIcon } from "lucide-react";
import { api, pickable, thumbUrl, tileTemplate, type Item, type SessionInfo } from "../api";
import { items as itemsLabel } from "../format";
import { num, t, tn } from "../i18n";
import type { Places } from "../places";
import { TriCheck } from "../ui";
import { Tile } from "./Tile";

/** The closest the tiles go. */
const MAX_ZOOM = 19;
/** Side of a group of photos on the map, in pixels. */
const PIN = 52;
/** Photos closer than this make one group, in pixels of a map whose tiles are 256 wide. */
const GROUP_RADIUS = 72;
/** Thumbnails in the side panel; past these, the user zooms in. */
const SIDE_MAX = 90;

/** Where the user left the map of a source, to find it there again when coming back to it. */
let lastView: { session: number; center: L.LatLngTuple; zoom: number } | null = null;

interface Props {
  session: SessionInfo;
  /** The files the filters let through, newest first. */
  list: Item[];
  places: Places;
  /** Whether the map may be downloaded; null until the user is asked. */
  mapOn: boolean | null;
  onMapSetting: (on: boolean) => void;
  /** Back to the grid, when the user does not want the map. */
  onBack: () => void;
  /** Files to show on the map, from the viewer or from a place. */
  focus: number[] | null;
  onFocused: () => void;
  selected: Set<number>;
  /** Files can be chosen: circles to tick on the photos and on their groups. */
  picking: boolean;
  gallery: boolean;
  /** Chooses a file of a list, or with Shift more of them. */
  onChoose: (list: Item[], idx: number, shift: boolean) => void;
  onSelect: (ids: number[], on: boolean) => void;
  /** Shows a file large, among others. */
  onOpen: (id: number, among: number[]) => void;
}

/** The photos where they were taken. The map asks before downloading anything. */
export function MapPane(props: Props) {
  if (props.mapOn !== true) {
    return (
      <div className="center">
        <section className="card map-intro">
          <div className="icon">
            <MapIcon size={26} />
          </div>
          <h2>{t("map.introTitle")}</h2>
          <p>{t("map.intro")}</p>
          <p className="muted">{t("map.introPrivacy")}</p>
          <div className="actions-row">
            <button className="big" onClick={() => props.onMapSetting(true)}>
              {t("map.turnOn")}
            </button>
            <button className="big secondary" onClick={props.onBack}>
              {t("map.notNow")}
            </button>
          </div>
        </section>
      </div>
    );
  }
  return <PhotoMap {...props} />;
}

type Point = { id: number; rank: number };

/** A group of photos on the map, with what a click on it needs. */
interface Pin {
  marker: L.Marker;
  el: HTMLElement;
  /** Newest first. */
  ids: number[];
  /** The zoom that separates the photos, if there is one. */
  splits: number | null;
}

function PhotoMap(props: Props) {
  const { session, list, places, onMapSetting, focus, onFocused, selected, picking, gallery } = props;
  const { known, unread } = places;

  const clusters = useMemo(() => {
    if (!known) return null;
    // Each group shows its newest photo: the first in the list.
    const index = new Supercluster<Point, Point>({
      radius: GROUP_RADIUS,
      extent: 256,
      maxZoom: MAX_ZOOM,
      map: (p) => ({ id: p.id, rank: p.rank }),
      reduce: (acc, p) => {
        if (p.rank < acc.rank) {
          acc.rank = p.rank;
          acc.id = p.id;
        }
      },
    });
    index.load(
      list.flatMap((item, rank) => {
        const p = known.get(item.id);
        if (!p) return [];
        return {
          type: "Feature" as const,
          geometry: { type: "Point" as const, coordinates: [p.lon, p.lat] },
          properties: { id: item.id, rank },
        };
      }),
    );
    return index;
  }, [known, list]);

  const host = useRef<HTMLDivElement>(null);
  const map = useRef<L.Map | null>(null);
  const pins = useRef(new Map<number, Pin>());
  const [bounds, setBounds] = useState<L.LatLngBounds | null>(null);
  /** The map moves by itself, not because of the user. */
  const own = useRef(false);
  /** The user moved the map, or asked for a place: it stays there when more places arrive. */
  const placed = useRef(false);

  useEffect(() => {
    const m = L.map(host.current!, {
      zoomControl: false,
      attributionControl: false,
      minZoom: 2,
      maxZoom: MAX_ZOOM,
      worldCopyJump: true,
    });
    L.tileLayer(tileTemplate, { maxZoom: MAX_ZOOM }).addTo(m);
    map.current = m;
    const left = lastView?.session === session.session ? lastView : null;
    placed.current = left !== null;
    m.setView(left?.center ?? [42.5, 12.5], left?.zoom ?? 5);
    const moved = () => {
      setBounds(m.getBounds());
      if (!placed.current) return;
      const c = m.getCenter();
      lastView = { session: session.session, center: [c.lat, c.lng], zoom: m.getZoom() };
    };
    m.on("movestart zoomstart", () => {
      if (!own.current) placed.current = true;
    });
    m.on("moveend", moved);
    moved();
    // The bar at the bottom comes and goes, and changes the size of the map.
    const observer = new ResizeObserver(() => m.invalidateSize({ pan: false }));
    observer.observe(host.current!);
    return () => {
      observer.disconnect();
      m.remove();
      map.current = null;
      pins.current.clear();
    };
  }, [session.session]);

  // The map shows all the places, wider when others arrive, until the user moves it; from the
  // viewer or from a place, the files asked for.
  useEffect(() => {
    const m = map.current;
    if (!m || !known) return;
    const fit = (points: L.LatLngTuple[], maxZoom: number) => {
      own.current = true;
      m.fitBounds(L.latLngBounds(points), { padding: [48, 48], maxZoom, animate: false });
      own.current = false;
    };
    if (focus) {
      const points = focus.flatMap((id): L.LatLngTuple[] => {
        const p = known.get(id);
        return p ? [[p.lat, p.lon]] : [];
      });
      placed.current = true;
      if (points.length) fit(points, 16);
      onFocused();
    } else if (!placed.current) {
      const points = list.flatMap((item): L.LatLngTuple[] => {
        const p = known.get(item.id);
        return p ? [[p.lat, p.lon]] : [];
      });
      const first = !pins.current.size;
      if (points.length && (first || !points.every((p) => m.getBounds().contains(p)))) fit(points, 14);
    }
  }, [known, list, focus, onFocused]);

  /** The files in view, newest first. */
  const inView = useMemo(() => {
    if (!known || !bounds) return [];
    return list.filter((item) => {
      const p = known.get(item.id);
      return p && bounds.contains([p.lat, p.lon]);
    });
  }, [known, bounds, list]);

  const discarded = useMemo(() => new Set(list.filter((i) => i.discarded).map((i) => i.id)), [list]);
  /** Of a group, the files that choosing it takes. */
  const pick = useCallback((ids: number[]) => pickable(ids, (id) => discarded.has(id)), [discarded]);

  // What the pins do, read when they are clicked.
  const now = useRef({ props, inView, pick });
  now.current = { props, inView, pick };
  const onPin = useCallback((pin: Pin, e: L.LeafletMouseEvent) => {
    const m = map.current;
    if (!m) return;
    const { props, inView, pick } = now.current;
    if ((e.originalEvent.target as Element).closest(".pin-sel")) {
      const offered = pick(pin.ids);
      const on = !offered.every((id) => props.selected.has(id));
      props.onSelect(on ? offered : pin.ids, on);
    } else if (pin.ids.length === 1) {
      const [id] = pin.ids;
      props.onOpen(id, inView.some((i) => i.id === id) ? inView.map((i) => i.id) : pin.ids);
    } else if (pin.splits !== null && m.getZoom() < MAX_ZOOM) {
      m.flyTo(pin.marker.getLatLng(), Math.max(pin.splits, Math.round(m.getZoom()) + 1));
    } else {
      // Taken at the same spot: no zoom separates them.
      props.onOpen(pin.ids[0], pin.ids);
    }
  }, []);

  // A group is known by the photo it shows: while the map moves, or more places arrive, those
  // still there stay as they are, and their pictures do not blink.
  useEffect(() => {
    const m = map.current;
    if (!m || !clusters || !bounds) return;
    const old = pins.current;
    const shown = new Map<number, Pin>();
    const box: [number, number, number, number] = [
      bounds.getWest(),
      bounds.getSouth(),
      bounds.getEast(),
      bounds.getNorth(),
    ];
    for (const feature of clusters.getClusters(box, Math.round(m.getZoom()))) {
      const [lon, lat] = feature.geometry.coordinates;
      const p = feature.properties as Point & { cluster_id?: number };
      let ids = [p.id];
      let splits: number | null = null;
      if (p.cluster_id !== undefined) {
        const leaves = clusters.getLeaves(p.cluster_id, Infinity).map((leaf) => leaf.properties);
        ids = leaves.sort((a, b) => a.rank - b.rank).map((leaf) => leaf.id);
        const zoom = clusters.getClusterExpansionZoom(p.cluster_id);
        splits = zoom <= MAX_ZOOM ? zoom : null;
      }
      let pin = old.get(p.id);
      if (pin) {
        old.delete(p.id);
        pin.marker.setLatLng([lat, lon]);
        Object.assign(pin, { ids, splits });
      } else {
        const el = pinElement(session.session, p.id);
        const icon = L.divIcon({ className: "", iconSize: [PIN, PIN], html: el });
        const marker = L.marker([lat, lon], { icon, keyboard: false }).addTo(m);
        const made: Pin = { marker, el, ids, splits };
        marker.on("click", (e) => onPin(made, e));
        pin = made;
      }
      shown.set(p.id, pin);
    }
    for (const pin of old.values()) pin.marker.remove();
    pins.current = shown;
  }, [clusters, bounds, session.session, onPin]);

  // How many there are in each group, and whether they are chosen.
  useEffect(() => {
    for (const { el, ids } of pins.current.values()) {
      const offered = pick(ids);
      const chosen = picking ? offered.reduce((n, id) => n + (selected.has(id) ? 1 : 0), 0) : 0;
      el.classList.toggle("picking", picking);
      el.classList.toggle("selected", chosen === offered.length);
      el.classList.toggle("partial", chosen > 0 && chosen < offered.length);
      const count = el.querySelector<HTMLElement>(".n")!;
      count.textContent = num(ids.length);
      count.hidden = ids.length === 1;
      const tick = el.querySelector<HTMLElement>(".pin-sel")!;
      tick.title = chosen === offered.length ? t("preview.unselect") : t("map.selectGroup", { items: itemsLabel(ids.length) });
    }
  }, [clusters, bounds, selected, picking, pick]);

  const inViewRef = useRef(inView);
  inViewRef.current = inView;
  const { onChoose, onOpen } = props;
  const onZoom = useCallback(
    (idx: number) =>
      onOpen(
        inViewRef.current[idx].id,
        inViewRef.current.map((i) => i.id),
      ),
    [onOpen],
  );
  const onTile = useCallback(
    (idx: number, shift: boolean) => (picking ? onChoose(inViewRef.current, idx, shift) : onZoom(idx)),
    [picking, onChoose, onZoom],
  );

  const without = known ? list.filter((i) => !known.has(i.id) && !unread.has(i.id)).length : 0;
  const offered = pick(inView.map((i) => i.id));
  const chosen = offered.reduce((n, id) => n + (selected.has(id) ? 1 : 0), 0);
  return (
    <div className="mapscreen">
      <div className="map">
        <div className="map-host" ref={host} />
        <div className="map-ctrl">
          <button title={t("map.zoomIn")} onClick={() => map.current?.zoomIn()}>
            +
          </button>
          <button title={t("map.zoomOut")} onClick={() => map.current?.zoomOut()}>
            −
          </button>
        </div>
        <button className="secondary small map-off" onClick={() => onMapSetting(false)}>
          {t("map.turnOff")}
        </button>
        <button className="map-attr" title={t("map.attributionTitle")} onClick={() => api.openMapCopyright().catch(() => {})}>
          {t("map.attribution")}
        </button>
      </div>
      <aside className="map-side">
        <header>
          <h2>{inView.length ? t("map.here", { items: itemsLabel(inView.length) }) : t("map.nothingHere")}</h2>
          {without > 0 && <p className="muted small">{tn("map.noPlace", without)}</p>}
          {picking && inView.length > 0 && (
            <label className="gsel">
              <TriCheck
                checked={chosen === offered.length}
                partial={chosen > 0 && chosen < offered.length}
                onChange={(on) => props.onSelect(on ? offered : inView.map((i) => i.id), on)}
              />
              {tn("map.selectHere", inView.length)}
            </label>
          )}
        </header>
        <div className={`mini-grid ${picking && (gallery || selected.size) ? "selecting" : ""}`}>
          {inView.slice(0, SIDE_MAX).map((item, k) => (
            <Tile
              key={item.id}
              session={session.session}
              item={item}
              idx={k}
              selected={selected.has(item.id)}
              onTile={onTile}
              onZoom={onZoom}
              gallery={gallery}
              picking={picking}
            />
          ))}
          {inView.length > SIDE_MAX && <div className="more">{t("map.more", { n: num(inView.length - SIDE_MAX) })}</div>}
        </div>
      </aside>
    </div>
  );
}

const TICK_SVG =
  '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path class="all" d="M20 6 9 17l-5-5"/><path class="some" d="M5 12h14"/></svg>';

/** A group of photos on the map: its newest photo, how many there are, a circle to choose them. */
function pinElement(session: number, id: number): HTMLElement {
  const pin = document.createElement("div");
  pin.className = "pin";
  const img = document.createElement("img");
  img.alt = "";
  img.draggable = false;
  img.addEventListener("error", () => img.remove());
  img.src = thumbUrl(session, id);
  const n = document.createElement("span");
  n.className = "n";
  const tick = document.createElement("span");
  tick.className = "pin-sel";
  tick.innerHTML = TICK_SVG;
  pin.append(img, n, tick);
  return pin;
}

const PIN_SVG =
  '<svg width="30" height="30" viewBox="0 0 24 24" fill="#fff" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 10c0 6-8 12-8 12s-8-6-8-12a8 8 0 0 1 16 0Z"/><circle cx="12" cy="10" r="3"/></svg>';

/** A small map with the place of one photo; a click opens the big map there. */
export function MiniMap({ lat, lon, title, onOpen }: { lat: number; lon: number; title: string; onOpen: () => void }) {
  const host = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const m = L.map(host.current!, {
      zoomControl: false,
      attributionControl: false,
      dragging: false,
      scrollWheelZoom: false,
      doubleClickZoom: false,
      boxZoom: false,
      keyboard: false,
      touchZoom: false,
    });
    L.tileLayer(tileTemplate, { maxZoom: MAX_ZOOM }).addTo(m);
    m.setView([lat, lon], 13);
    const icon = L.divIcon({ className: "mm-pin", iconSize: [30, 30], iconAnchor: [15, 30], html: PIN_SVG });
    L.marker([lat, lon], { icon, interactive: false, keyboard: false }).addTo(m);
    return () => {
      m.remove();
    };
  }, [lat, lon]);
  return (
    <div className="minimap" title={title} onClick={onOpen}>
      <div className="map-host" ref={host} />
      <span className="mm-catch" />
      <span className="osm">{t("map.attribution")}</span>
    </div>
  );
}
