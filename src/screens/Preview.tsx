import { useEffect, useState } from "react";
import { Check, Film, ImageOff, Trash2, X } from "lucide-react";
import { api, previewUrl, thumbUrl, type Details, type Item, type SessionInfo } from "../api";
import { bytes, duration, longDate, wallClock } from "../format";
import { t, type Key } from "../i18n";
import { dialogOpen, PlaceText } from "../ui";

interface Props {
  session: SessionInfo;
  list: Item[];
  index: number;
  setIndex: (i: number) => void;
  selected: boolean;
  onToggle: () => void;
  /** Asks to delete the file from the phone; not for a folder. */
  onDelete?: (item: Item) => void;
  onClose: () => void;
}

/** A photo, or the first frame of a video, in large, with what is known about it. */
export function Preview({ session, list, index, setIndex, selected, onToggle, onDelete, onClose }: Props) {
  const item = list[index];
  const [details, setDetails] = useState<Details | null>(null);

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
      else if (e.key === "Delete" && onDelete && !e.repeat) onDelete(item);
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [item, index, list.length, onClose, onDelete, setIndex]);

  const whatsapp = item.origin === "whatsapp";
  const when: Key =
    item.origin === "screenshot"
      ? "preview.created"
      : whatsapp
        ? item.sent
          ? "preview.sentOn"
          : "preview.received"
        : item.kind === "video"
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

  return (
    <div className="overlay" onClick={(e) => e.target === e.currentTarget && onClose()}>
      <button className="ov-close" title={t("preview.closeEsc")} onClick={onClose}>
        <X size={22} />
      </button>
      <button className="ov-nav" title={t("preview.prev")} disabled={index === 0} onClick={() => setIndex(index - 1)}>
        ‹
      </button>
      <Picture key={`${session.session}-${item.id}`} session={session.session} item={item} />
      <button
        className="ov-nav"
        title={t("preview.next")}
        disabled={index === list.length - 1}
        onClick={() => setIndex(index + 1)}
      >
        ›
      </button>
      <aside className="ov-info">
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
          <dt>{t("preview.size")}</dt>
          <dd>{bytes(item.size)}</dd>
          {details?.width != null && details.height != null && (
            <>
              <dt>{t("preview.dimensions")}</dt>
              <dd>
                {details.width} × {details.height}
              </dd>
            </>
          )}
          {device && (
            <>
              <dt>{t("preview.device")}</dt>
              <dd>{device}</dd>
            </>
          )}
          {details?.latitude != null && details.longitude != null && (
            <>
              <dt>{t("preview.place")}</dt>
              <dd>
                <PlaceText lat={details.latitude} lon={details.longitude} town={details.town} />
              </dd>
            </>
          )}
          <dt>{t("preview.from")}</dt>
          <dd>{t(origin)}</dd>
          <dt>{t("preview.folder")}</dt>
          <dd>
            <code>{item.folder}</code>
          </dd>
          <dt>{t("preview.status")}</dt>
          <dd>
            {item.archived ? (
              <>
                <span className="ok">
                  <Check size={14} className="ic" /> {t("preview.inArchive")}
                </span>
                <br />
                <code>{item.archived}</code>
              </>
            ) : (
              t(item.discarded ? "grid.badgeDiscarded" : "preview.notCopied")
            )}
          </dd>
        </dl>
        {whatsapp ? (
          <p className="muted small">{t(item.sent ? "preview.waNoteSent" : "preview.waNoteReceived")}</p>
        ) : (
          dateSource === "modified" && <p className="muted small">{t("preview.dateFromFile")}</p>
        )}
        <div className="actions">
          <button onClick={onToggle}>{selected ? t("preview.unselect") : t("preview.select")}</button>
          {onDelete && (
            <button className="secondary" title={t("phoneDelete.key")} onClick={() => onDelete(item)}>
              <Trash2 size={16} />
              {t("phoneDelete.action")}
            </button>
          )}
        </div>
      </aside>
    </div>
  );
}

/**
 * The whole photo when the window can show it, else its thumbnail, else a sign. Of a video, the
 * first frame: it can be watched once copied.
 */
function Picture({ session, item }: { session: number; item: Item }) {
  const sources = [previewUrl(session, item.id), thumbUrl(session, item.id)];
  const video = item.kind === "video";
  const [attempt, setAttempt] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const src = sources[attempt];
  return (
    <div className="ov-img">
      {src ? (
        <>
          {/* The small one is there already, and a phone may take long to give the whole photo. */}
          {!loaded && <img src={thumbUrl(session, item.id)} alt="" />}
          {!loaded && <span className="spinner" style={{ position: "absolute" }} />}
          <img
            src={src}
            alt={item.name}
            style={loaded ? undefined : { opacity: 0 }}
            onLoad={() => setLoaded(true)}
            onError={() => {
              setLoaded(false);
              setAttempt((a) => a + 1);
            }}
          />
          {video && loaded && !item.archived && (
            <span className="ov-cap">
              <Film size={16} />
              {t("preview.video")}
            </span>
          )}
        </>
      ) : (
        <div className="ov-msg">
          {video ? <Film size={56} /> : <ImageOff size={56} />}
          <span>{t(video && !item.archived ? "preview.video" : "preview.noImage")}</span>
        </div>
      )}
    </div>
  );
}
