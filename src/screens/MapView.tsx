import { useEffect, useMemo, useRef, useState } from "react";
import L from "leaflet";
import "leaflet/dist/leaflet.css";
import Supercluster from "supercluster";
import { Map as MapIcon, Play } from "lucide-react";
import { api, thumbUrl, tileTemplate, type Item, type Place, type SessionInfo } from "../api";
import { items as itemsLabel } from "../format";
import { num, t, tn } from "../i18n";
import { Thumb } from "./Grid";
import { Viewer } from "./Viewer";

/** The closest the tiles go. */
const MAX_ZOOM = 19;
/** Side of a group of photos on the map, in pixels. */
const PIN = 52;
/** Thumbnails in the side panel; past these, the user zooms in. */
const SIDE_MAX = 90;

/** Where the map was left, to find it there again when coming back to it. */
let lastView: { center: L.LatLngTuple; zoom: number } | null = null;

interface Props {
  session: SessionInfo;
  items: Item[];
  /** Whether the map may be downloaded; null until the user is asked. */
  mapOn: boolean | null;
  onMapSetting: (on: boolean) => void;
  /** A file to show on the map, from the viewer. */
  focus: number | null;
  onFocused: () => void;
  /** Back to the gallery, when the user does not want the map. */
  onBack: () => void;
}

/** The photos of the archive where they were taken. The map asks before downloading anything. */
export function MapScreen(props: Props) {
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

type Props2 = { id: number; rank: number };

function PhotoMap({ session, items, onMapSetting, focus, onFocused }: Props) {
  const [places, setPlaces] = useState<Place[] | null>(null);
  useEffect(() => {
    let gone = false;
    api.places(session.session).then(
      (p) => !gone && setPlaces(p),
      () => !gone && setPlaces([]),
    );
    return () => {
      gone = true;
    };
  }, [session.session, items]);

  /** Position of each file in the gallery: lower is newer. */
  const rank = useMemo(() => new Map(items.map((item, k) => [item.id, k])), [items]);
  const clusters = useMemo(() => {
    if (!places) return null;
    // Each group shows its newest photo.
    const index = new Supercluster<Props2, Props2>({
      radius: 60,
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
      places
        .filter((p) => rank.has(p.id))
        .map((p) => ({
          type: "Feature" as const,
          geometry: { type: "Point" as const, coordinates: [p.lon, p.lat] },
          properties: { id: p.id, rank: rank.get(p.id)! },
        })),
    );
    return index;
  }, [places, rank]);

  const host = useRef<HTMLDivElement>(null);
  const map = useRef<L.Map | null>(null);
  const pins = useRef<L.LayerGroup | null>(null);
  const [bounds, setBounds] = useState<L.LatLngBounds | null>(null);
  const [viewer, setViewer] = useState<{ list: Item[]; index: number } | null>(null);

  useEffect(() => {
    const m = L.map(host.current!, {
      zoomControl: false,
      attributionControl: false,
      minZoom: 2,
      maxZoom: MAX_ZOOM,
      worldCopyJump: true,
    });
    L.tileLayer(tileTemplate, { maxZoom: MAX_ZOOM }).addTo(m);
    pins.current = L.layerGroup().addTo(m);
    map.current = m;
    const moved = () => {
      setBounds(m.getBounds());
      const c = m.getCenter();
      lastView = { center: [c.lat, c.lng], zoom: m.getZoom() };
    };
    m.on("moveend", moved);
    m.setView(lastView?.center ?? [42.5, 12.5], lastView?.zoom ?? 5);
    moved();
    return () => {
      m.remove();
      map.current = null;
      pins.current = null;
    };
  }, []);

  // The first time, the map shows all the places; from the viewer, the place of one photo.
  const placed = useRef(lastView !== null);
  useEffect(() => {
    const m = map.current;
    if (!m || !places) return;
    if (focus !== null) {
      const p = places.find((p) => p.id === focus);
      if (p) m.setView([p.lat, p.lon], 16);
      placed.current = true;
      onFocused();
    } else if (!placed.current && places.length) {
      m.fitBounds(L.latLngBounds(places.map((p) => [p.lat, p.lon])), { padding: [48, 48], maxZoom: 14 });
      placed.current = true;
    }
  }, [places, focus, onFocused]);

  /** The files in view, newest first. */
  const inView = useMemo(() => {
    if (!places || !bounds) return [];
    const ids = new Set(places.filter((p) => bounds.contains([p.lat, p.lon])).map((p) => p.id));
    return items.filter((item) => ids.has(item.id));
  }, [places, bounds, items]);
  const inViewRef = useRef(inView);
  inViewRef.current = inView;

  useEffect(() => {
    const m = map.current;
    const layer = pins.current;
    if (!m || !layer || !clusters || !bounds) return;
    layer.clearLayers();
    const zoom = Math.round(m.getZoom());
    const open = (ids: number[]) => {
      const near = inViewRef.current;
      const k = near.findIndex((item) => item.id === ids[0]);
      if (k >= 0 && ids.length === 1) {
        setViewer({ list: near, index: k });
      } else {
        const wanted = new Set(ids);
        const list = items.filter((item) => wanted.has(item.id));
        if (list.length) setViewer({ list, index: 0 });
      }
    };
    const box: [number, number, number, number] = [bounds.getWest(), bounds.getSouth(), bounds.getEast(), bounds.getNorth()];
    for (const feature of clusters.getClusters(box, zoom)) {
      const [lon, lat] = feature.geometry.coordinates;
      const p = feature.properties as Props2 & { cluster?: boolean; cluster_id?: number; point_count?: number };
      const icon = L.divIcon({ className: "", iconSize: [PIN, PIN], html: pinElement(session.session, p.id, p.point_count ?? 1) });
      L.marker([lat, lon], { icon, keyboard: false })
        .on("click", () => {
          if (!p.cluster || p.cluster_id === undefined) return open([p.id]);
          const next = clusters.getClusterExpansionZoom(p.cluster_id);
          if (next <= MAX_ZOOM && zoom < MAX_ZOOM) {
            m.flyTo([lat, lon], Math.max(next, zoom + 1));
          } else {
            // Taken at the same spot: no zoom separates them.
            open(clusters.getLeaves(p.cluster_id, Infinity).map((leaf) => leaf.properties.id));
          }
        })
        .addTo(layer);
    }
  }, [clusters, bounds, items, session.session]);

  const without = items.length - (places?.length ?? 0);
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
        </header>
        <div className="mini-grid">
          {inView.slice(0, SIDE_MAX).map((item, k) => (
            <div key={item.id} className="tile" title={item.name} onClick={() => setViewer({ list: inView, index: k })}>
              <Thumb session={session.session} item={item} />
              {item.kind === "video" && (
                <span className="badge-vid">
                  <Play size={12} fill="currentColor" />
                </span>
              )}
            </div>
          ))}
          {inView.length > SIDE_MAX && <div className="more">{t("map.more", { n: num(inView.length - SIDE_MAX) })}</div>}
        </div>
      </aside>
      {viewer && viewer.list[viewer.index] && (
        <Viewer
          session={session}
          list={viewer.list}
          index={viewer.index}
          setIndex={(index) => setViewer((v) => v && { ...v, index })}
          onClose={() => setViewer(null)}
          mapOn
          onMap={(item) => {
            setViewer(null);
            const p = places?.find((p) => p.id === item.id);
            if (p) map.current?.setView([p.lat, p.lon], Math.max(16, map.current.getZoom()));
          }}
        />
      )}
    </div>
  );
}

/** A group of photos on the map: its newest photo, and how many there are. */
function pinElement(session: number, id: number, count: number): HTMLElement {
  const pin = document.createElement("div");
  pin.className = "pin";
  const img = document.createElement("img");
  img.alt = "";
  img.draggable = false;
  img.addEventListener("error", () => img.remove());
  img.src = thumbUrl(session, id);
  pin.append(img);
  if (count > 1) {
    const n = document.createElement("span");
    n.className = "n";
    n.textContent = num(count);
    pin.append(n);
  }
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
