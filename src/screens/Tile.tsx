import { memo, useEffect, useState, type CSSProperties } from "react";
import { Check, Expand, Film, Image as ImageIcon, MessageCircle, Play, Trash2 } from "lucide-react";
import { thumbUrl, type Item } from "../api";
import { t } from "../i18n";

/** A file in the grid or next to the map. */
export const Tile = memo(function Tile(props: {
  session: number;
  item: Item;
  idx: number;
  /** Where the grid puts it, in pixels. Next to the map, the page does. */
  left?: number;
  top?: number;
  size?: number;
  selected: boolean;
  onTile: (idx: number, shift: boolean) => void;
  onZoom: (idx: number) => void;
  /** The look of the archive: no marks of what is already in it. */
  gallery: boolean;
  /** Files can be chosen: circles to tick, a button to see one larger. */
  picking: boolean;
}) {
  const { item, idx, left, top, size } = props;
  const archived = item.archived !== null && !props.gallery;
  const whatsapp = item.origin === "whatsapp";
  const style: CSSProperties | undefined =
    size === undefined ? undefined : { position: "absolute", left, top, width: size, height: size };
  return (
    <div
      className={`tile ${archived || item.discarded ? "copied" : ""} ${props.selected ? "selected" : ""}`}
      style={style}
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
      {(whatsapp || archived || item.discarded) && (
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
          {item.discarded && (
            <span className="badge gone" title={t("grid.badgeDiscarded")}>
              <Trash2 size={12} />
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
