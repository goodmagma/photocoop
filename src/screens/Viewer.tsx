import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { Album, Film, FolderOpen, ImageOff, Info, Map as MapIcon, Pause, Play, X } from "lucide-react";
import { api, previewUrl, thumbUrl, videoUrl, type Details, type Item, type SessionInfo } from "../api";
import { bytes, coordinates, duration, longDate, wallClock } from "../format";
import { t, type Key } from "../i18n";
import { dialogOpen } from "../ui";
import type { ViewerAlbums } from "./Albums";
import { MiniMap } from "./MapView";

interface Props {
  session: SessionInfo;
  list: Item[];
  index: number;
  setIndex: (i: number) => void;
  onClose: () => void;
  /** The map may be downloaded: the panel shows a small one. */
  mapOn: boolean;
  /** Shows the place of a file on the map. */
  onMap: (item: Item) => void;
  /** The albums of the file, and the way to put it into one. */
  albums?: ViewerAlbums;
}

/** Whether the panel of details is open; kept while the app runs. */
let infoOpen = true;

/** Archive paths are kept with `/`; Windows users know them with `\`. */
const localPath = (path: string) => (navigator.userAgent.includes("Windows") ? path.replaceAll("/", "\\") : path);

/** A file of the archive in full screen, with what is known about it. Nothing is changed. */
export function Viewer({ session, list, index, setIndex, onClose, mapOn, onMap, albums }: Props) {
  const item = list[index];
  const [details, setDetails] = useState<Details | null>(null);
  const [info, setInfo] = useState(infoOpen);
  const toggleInfo = () =>
    setInfo((open) => {
      infoOpen = !open;
      return !open;
    });

  useEffect(() => {
    let gone = false;
    setDetails(null);
    api.details(session.session, item.id).then(
      (d) => !gone && setDetails(d),
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [session.session, item.id]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (dialogOpen()) return;
      if (e.key === "Escape") onClose();
      else if (e.key === "ArrowLeft" && index > 0) setIndex(index - 1);
      else if (e.key === "ArrowRight" && index < list.length - 1) setIndex(index + 1);
      else if (e.key === "i" || e.key === "I") toggleInfo();
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [index, list.length, onClose, setIndex]);

  const video = item.kind === "video";
  const whatsapp = item.origin === "whatsapp";
  const when: Key =
    item.origin === "screenshot"
      ? "preview.created"
      : whatsapp
        ? item.sent
          ? "preview.sentOn"
          : "preview.received"
        : video
          ? "viewer.recorded"
          : "preview.taken";
  const origin: Key =
    item.origin === "camera"
      ? "preview.originCamera"
      : item.origin === "screenshot"
        ? "preview.originScreenshot"
        : whatsapp
          ? item.sent
            ? "preview.originWaSent"
            : "preview.originWaReceived"
          : "preview.originOther";
  const taken = details?.taken ?? item.taken;
  const hasTime = details ? details.hasTime : item.hasTime;
  const dateSource = details?.dateSource ?? item.dateSource;
  const device = [details?.make, details?.model].filter(Boolean).join(" ");
  const place =
    details?.latitude != null && details.longitude != null ? { lat: details.latitude, lon: details.longitude } : null;

  return (
    <div className="overlay viewer">
      <div className="vw-stage">
        <div className="vw-top">
          <button className={info ? "on" : ""} title={t("viewer.info")} onClick={toggleInfo}>
            <Info size={20} />
          </button>
          <button title={t("preview.closeEsc")} onClick={onClose}>
            <X size={22} />
          </button>
        </div>
        <button
          className="ov-nav prev"
          title={t("viewer.prev")}
          disabled={index === 0}
          onClick={() => setIndex(index - 1)}
        >
          ‹
        </button>
        {video ? (
          <Video key={`${session.session}-${item.id}`} session={session.session} item={item} />
        ) : (
          <Photo key={`${session.session}-${item.id}`} session={session.session} item={item} />
        )}
        <button
          className="ov-nav next"
          title={t("viewer.next")}
          disabled={index === list.length - 1}
          onClick={() => setIndex(index + 1)}
        >
          ›
        </button>
        {!video && <span className="vw-hint">{t("viewer.zoomHint")}</span>}
      </div>
      {info && (
        <aside className="ov-info vw">
          <h3>{item.name}</h3>
          <dl>
            {taken !== null && (
              <>
                <dt>{t(when)}</dt>
                <dd>{longDate(wallClock(taken), hasTime)}</dd>
              </>
            )}
            {details?.durationMs != null && (
              <>
                <dt>{t("preview.duration")}</dt>
                <dd>{duration(details.durationMs)}</dd>
              </>
            )}
            <dt>{t("preview.place")}</dt>
            <dd>
              {place ? coordinates(place.lat, place.lon) : <span className="muted">{t("viewer.noPlace")}</span>}
            </dd>
            {device && (
              <>
                <dt>{t("preview.device")}</dt>
                <dd>{device}</dd>
              </>
            )}
            {details?.width != null && details.height != null && (
              <>
                <dt>{t("preview.dimensions")}</dt>
                <dd>
                  {details.width} × {details.height}
                </dd>
              </>
            )}
            <dt>{t("preview.size")}</dt>
            <dd>{bytes(item.size)}</dd>
            <dt>{t("preview.from")}</dt>
            <dd>{t(origin)}</dd>
            {albums && (
              <>
                <dt>{t("viewer.albums")}</dt>
                <dd>
                  {albums.of(item).length ? (
                    albums.of(item).map((album, k) => (
                      <span key={album.id}>
                        {k > 0 && ", "}
                        <a href="#" onClick={(e) => (e.preventDefault(), albums.onOpen(album.id))}>
                          {album.name}
                        </a>
                      </span>
                    ))
                  ) : (
                    <span className="muted">{t("viewer.noAlbum")}</span>
                  )}
                </dd>
              </>
            )}
          </dl>
          {place &&
            (mapOn ? (
              <MiniMap lat={place.lat} lon={place.lon} title={t("viewer.openMap")} onOpen={() => onMap(item)} />
            ) : (
              <p>
                <button className="ghost small" onClick={() => onMap(item)}>
                  <MapIcon size={16} />
                  {t("viewer.seeOnMap")}
                </button>
              </p>
            ))}
          {whatsapp ? (
            <p className="muted small">{t(item.sent ? "preview.waNoteSent" : "preview.waNoteReceived")}</p>
          ) : (
            dateSource === "modified" && <p className="muted small">{t("preview.dateFromFile")}</p>
          )}
          {item.archived && (
            <p className="muted small">
              {t("viewer.inArchive")}
              <br />
              <code>{localPath(item.archived)}</code>
            </p>
          )}
          <div className="actions vw-actions">
            {albums && (
              <button className="secondary" onClick={() => albums.onAdd(item)}>
                <Album size={16} />
                {t("viewer.addAlbum")}
              </button>
            )}
            <button className="secondary" onClick={() => api.revealFile(session.session, item.id).catch(() => {})}>
              <FolderOpen size={16} />
              {t("viewer.reveal")}
            </button>
          </div>
        </aside>
      )}
    </div>
  );
}

const MAX_ZOOM = 6;

/**
 * The whole photo when the window can show it, else its thumbnail. Double click or the wheel
 * zoom in where the pointer is; zoomed in, the photo is dragged.
 */
function Photo({ session, item }: { session: number; item: Item }) {
  const sources = [previewUrl(session, item.id), thumbUrl(session, item.id)];
  const [attempt, setAttempt] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const [view, setView] = useState({ z: 1, x: 0, y: 0 });
  const box = useRef<HTMLDivElement>(null);
  const drag = useRef<{ px: number; py: number; x: number; y: number } | null>(null);
  const src = sources[attempt];

  /** Keeps the photo over the whole box once zoomed in. */
  const clamp = (z: number, x: number, y: number) => {
    const el = box.current;
    if (!el || z <= 1) return { z: 1, x: 0, y: 0 };
    const w = el.clientWidth;
    const h = el.clientHeight;
    return { z, x: Math.min(0, Math.max(w - w * z, x)), y: Math.min(0, Math.max(h - h * z, y)) };
  };

  /** Zooms to `zoom(current)`, keeping the point under the pointer where it is. */
  const zoomTo = (zoom: (z: number) => number, clientX: number, clientY: number) => {
    const el = box.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    const sx = clientX - r.left;
    const sy = clientY - r.top;
    setView((v) => {
      const nz = Math.max(1, Math.min(MAX_ZOOM, zoom(v.z)));
      return clamp(nz, sx - (nz * (sx - v.x)) / v.z, sy - (nz * (sy - v.y)) / v.z);
    });
  };

  const onPointerDown = (e: ReactPointerEvent) => {
    if (view.z <= 1 || e.button !== 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { px: e.clientX, py: e.clientY, x: view.x, y: view.y };
  };
  const onPointerMove = (e: ReactPointerEvent) => {
    const d = drag.current;
    if (d) setView((v) => clamp(v.z, d.x + e.clientX - d.px, d.y + e.clientY - d.py));
  };

  if (!src) {
    return (
      <div className="vw-photo">
        <div className="ov-msg">
          <ImageOff size={56} />
          <span>{t("preview.noImage")}</span>
        </div>
      </div>
    );
  }
  return (
    <div
      ref={box}
      className={`vw-photo ${view.z > 1 ? "zoomed" : ""}`}
      onDoubleClick={(e) => zoomTo((z) => (z > 1 ? 1 : 2.5), e.clientX, e.clientY)}
      onWheel={(e) => zoomTo((z) => z * (e.deltaY < 0 ? 1.25 : 0.8), e.clientX, e.clientY)}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={() => (drag.current = null)}
      onPointerCancel={() => (drag.current = null)}
    >
      {!loaded && <span className="spinner" />}
      <img
        src={src}
        alt={item.name}
        draggable={false}
        style={{
          opacity: loaded ? 1 : 0,
          transform: view.z > 1 ? `translate(${view.x}px, ${view.y}px) scale(${view.z})` : undefined,
        }}
        onLoad={() => setLoaded(true)}
        onError={() => {
          setLoaded(false);
          setAttempt((a) => a + 1);
        }}
      />
    </div>
  );
}

/**
 * A video, played by the window when it knows the format. When it does not (some phones
 * record in a format Windows plays only with an extension), it opens in the system's player.
 */
function Video({ session, item }: { session: number; item: Item }) {
  const ref = useRef<HTMLVideoElement>(null);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [length, setLength] = useState(0);
  const [failed, setFailed] = useState(false);

  const toggle = () => {
    const v = ref.current;
    if (!v) return;
    if (v.paused) v.play().catch(() => setFailed(true));
    else v.pause();
  };
  const toggleRef = useRef(toggle);
  toggleRef.current = toggle;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== " " || dialogOpen()) return;
      e.preventDefault();
      toggleRef.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  if (failed) {
    return (
      <div className="vw-photo">
        <div className="ov-msg">
          <Film size={56} />
          <span>{t("viewer.videoFailed")}</span>
          <button onClick={() => api.openFile(session, item.id).catch(() => {})}>{t("viewer.openPlayer")}</button>
        </div>
      </div>
    );
  }
  return (
    <div className="vw-photo video">
      <video
        ref={ref}
        src={videoUrl(session, item.id)}
        preload="metadata"
        onClick={toggle}
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onEnded={() => setPlaying(false)}
        onTimeUpdate={(e) => setTime(e.currentTarget.currentTime)}
        onLoadedMetadata={(e) => {
          // Sound but no picture: the format of the picture is not known.
          if (e.currentTarget.videoWidth === 0) setFailed(true);
          setLength(e.currentTarget.duration);
        }}
        onError={() => setFailed(true)}
      />
      {!playing && (
        <button className="ov-play" title={t("viewer.play")} onClick={toggle}>
          <Play size={34} fill="currentColor" />
        </button>
      )}
      <div className="player">
        <button title={t(playing ? "viewer.pause" : "viewer.play")} onClick={toggle}>
          {playing ? <Pause size={16} fill="currentColor" /> : <Play size={16} fill="currentColor" />}
        </button>
        <span>
          {duration(time * 1000)} / {duration((Number.isFinite(length) ? length : 0) * 1000)}
        </span>
        <div
          className="bar"
          onClick={(e) => {
            const v = ref.current;
            if (!v || !Number.isFinite(v.duration)) return;
            const r = e.currentTarget.getBoundingClientRect();
            v.currentTime = ((e.clientX - r.left) / r.width) * v.duration;
          }}
        >
          <div style={{ width: `${length ? (time / length) * 100 : 0}%` }} />
        </div>
      </div>
    </div>
  );
}
