/** Small pieces shared by the screens. */
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { CircleAlert } from "lucide-react";
import { errorDetail, errorText, type Town } from "./api";
import { coordinates, townName } from "./format";
import { t, type Key } from "./i18n";

/** A text with the placeholder `{name}` replaced by `node`, for example a path in bold. */
export function rich(key: Key, name: string, node: ReactNode, params?: Record<string, string | number>): ReactNode {
  const [before, after = ""] = t(key, { ...params, [name]: "\u0000" }).split("\u0000");
  return (
    <>
      {before}
      {node}
      {after}
    </>
  );
}

/** Whether a dialog is open: the screens below it leave the keyboard to it. */
export const dialogOpen = () => document.querySelector(".dialog-back") !== null;

export function Logo() {
  return <img src="/app-icon.svg" alt="" />;
}

/** Where a photo was taken: the town, when there is one near, and the coordinates. */
export function PlaceText({ lat, lon, town }: { lat: number; lon: number; town: Town | null }) {
  if (!town) return coordinates(lat, lon);
  return (
    <>
      {townName(town)}
      <br />
      <span className="muted small">{coordinates(lat, lon)}</span>
    </>
  );
}

/** A checkbox that can show "some of them" (indeterminate). */
export function TriCheck(props: { checked: boolean; partial: boolean; onChange: (on: boolean) => void }) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = props.partial;
  }, [props.partial]);
  return <input ref={ref} type="checkbox" checked={props.checked} onChange={(e) => props.onChange(e.target.checked)} />;
}

/** An error in the user's words, with its technical detail in small print. */
export function ErrorBox(props: { error: unknown; title?: string; children?: ReactNode }) {
  const detail = errorDetail(props.error);
  return (
    <div className="error-box" role="alert">
      <CircleAlert size={20} className="ic" />
      <div>
        {props.title && <b>{props.title}</b>}
        <div>{errorText(props.error)}</div>
        {detail && <div className="small">{t("common.details", { detail })}</div>}
        {props.children}
      </div>
    </div>
  );
}

/** A message that goes away by itself. */
export function useToast(): [ReactNode, (text: string) => void] {
  const [text, setText] = useState<string | null>(null);
  const timer = useRef<number | undefined>(undefined);
  // The same function at every render: callers list it among the dependencies of effects.
  const show = useCallback((value: string) => {
    window.clearTimeout(timer.current);
    setText(value);
    timer.current = window.setTimeout(() => setText(null), 4000);
  }, []);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return [
    text ? (
      <div className="toast" role="status">
        {text}
      </div>
    ) : null,
    show,
  ];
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
