import { useEffect, useRef, useState, type FormEvent } from "react";
import { Trash2, TriangleAlert } from "lucide-react";
import { api, errorText, type DeleteInfo, type FreeReport, type Item, type SessionInfo, type UiError } from "../api";
import { bytes, items as itemsLabel } from "../format";
import { num, t, tn, type Key } from "../i18n";
import { Dialog, ErrorBox } from "../ui";
import type { FreeRun } from "./Free";

/** The files the user wants off the phone, from the question to the end. */
export interface Removal {
  /** As they were when asked: they leave the list once deleted. */
  files: Item[];
  /** Null while the question is asked. */
  run: FreeRun | null;
  /** Why it could not start: nothing was deleted, and the question is asked again. */
  error: UiError | null;
}

interface Props {
  session: SessionInfo;
  removal: Removal;
  /** Deletes the files, once the user confirms. */
  onStart: (info: DeleteInfo) => void;
  onStop: () => void;
  onClose: () => void;
}

/** Asks before files go from the phone, copied or not, and tells how it goes. */
export function PhoneDeleteDialog(props: Props) {
  const { run } = props.removal;
  if (!run) return <Question {...props} />;
  if (run.error || run.report) return <Outcome run={run} onClose={props.onClose} />;
  return <Working run={run} onStop={props.onStop} />;
}

function Question({ session, removal, onStart, onClose }: Props) {
  const { files } = removal;
  const [info, setInfo] = useState<DeleteInfo | null>(null);
  const [error, setError] = useState<UiError | null>(removal.error);
  const go = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    let closed = false;
    api.planDelete(session.session, files.map((i) => i.id)).then(
      (i) => !closed && setInfo(i),
      (e) => !closed && setError(e as UiError),
    );
    return () => {
      closed = true;
    };
  }, [session.session, files]);
  // From the keyboard, Enter confirms.
  useEffect(() => {
    if (info) go.current?.focus();
  }, [info]);

  const lost = info?.lost.length ?? 0;
  const safe = info ? info.files - lost : 0;
  const one = files.length === 1;
  const start = (e: FormEvent) => {
    e.preventDefault();
    if (info) onStart(info);
  };
  return (
    <Dialog onClose={onClose}>
      <form onSubmit={start}>
        <h2>
          {one
            ? t(files[0].kind === "video" ? "phoneDelete.titleVideo" : "phoneDelete.titlePhoto")
            : t("phoneDelete.titleMany", { items: itemsLabel(files.length) })}
        </h2>
        {info && <p>{t("phoneDelete.frees", { size: bytes(info.bytes) })}</p>}
        <p>{t("phoneDelete.final")}</p>
        {info && lost > 0 && <p className="danger-text">{lostText(info, one)}</p>}
        {safe > 0 && <p>{one ? t("phoneDelete.safeOne") : tn("phoneDelete.safe", safe)}</p>}
        {files.some((i) => i.origin === "whatsapp") && <p className="muted small">{t("phoneDelete.whatsapp")}</p>}
        {error && <ErrorBox error={error} />}
        <div className="actions-row end">
          <button type="button" className="secondary" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button ref={go} className="danger" disabled={!info}>
            <Trash2 size={16} />
            {t("phoneDelete.confirm")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** What is lost for good, as far as it is known: the archive may not be there to look in. */
function lostText({ archive, lost }: DeleteInfo, one: boolean): string {
  if (archive === "unset") return t(one ? "phoneDelete.unsetOne" : "phoneDelete.unsetMany");
  if (archive === "missing") return t(one ? "phoneDelete.awayOne" : "phoneDelete.awayMany");
  return one ? t("phoneDelete.lostOne") : tn("phoneDelete.lost", lost.length);
}

/** It cannot be closed: the phone is being written to. */
function Working({ run, onStop }: { run: FreeRun; onStop: () => void }) {
  const paused = run.waiting !== null;
  return (
    <Dialog onClose={() => {}}>
      <h2>{paused ? t("free.paused") : t("phoneDelete.working")}</h2>
      <div className="bar pd-bar">
        <div className={paused ? "paused" : ""} style={{ width: `${(100 * run.done) / Math.max(run.files, 1)}%` }} />
      </div>
      <p className="muted small">
        {run.files > 1 &&
          `${t("free.count", { i: num(run.done), n: num(run.files) })} · ${t("free.freed", { size: bytes(run.freed) })} · `}
        {run.currentName || t("free.starting")}
      </p>
      {paused && (
        <div className="alert">
          <TriangleAlert size={22} className="ic" />
          <div>
            <b>{t("free.lostTitle")}</b>
            <br />
            {t("free.lostText")}
          </div>
        </div>
      )}
      <div className="actions-row end">
        <button className="secondary" disabled={run.stopping} onClick={onStop}>
          {run.stopping ? t("copying.stopping") : t("free.stop")}
        </button>
      </div>
    </Dialog>
  );
}

/** Shown only when something went wrong: what stays on the phone, and why. */
function Outcome({ run, onClose }: { run: FreeRun; onClose: () => void }) {
  const { report, error } = run;
  const gone = report ? report.deleted + report.gone : 0;
  return (
    <Dialog onClose={onClose}>
      <h2>{report ? tn("phoneDelete.stays", report.kept.length + report.left) : t("free.failed")}</h2>
      {error && <ErrorBox error={error} />}
      {report?.stopped && <p>{errorText(report.stopped)}</p>}
      {report && gone > 0 && <p>{withFreed(doneText(gone), report.bytes)}</p>}
      {report && report.kept.length > 0 && (
        <ul className="failed-list">
          {report.kept.map((f, k) => (
            <li key={k} title={f.detail}>
              {f.name}: {t(`free.reason.${f.reason}` as Key)}
            </li>
          ))}
        </ul>
      )}
      <div className="actions-row end">
        <button onClick={onClose}>{t("common.close")}</button>
      </div>
    </Dialog>
  );
}

const doneText = (n: number) => tn("phoneDelete.done", n, { items: itemsLabel(n) });

/** With the space freed on the phone: none when the files had already gone from it. */
const withFreed = (text: string, freed: number) =>
  freed > 0 ? `${text}, ${t("free.freed", { size: bytes(freed) })}` : text;

/** What to say at the end when nothing went wrong, also if the user stopped it. */
export function deletedText(files: Item[], { deleted, gone, left, bytes: freed }: FreeReport): string {
  if (left) return withFreed(`${t("free.stopped")}: ${tn("free.left", left)}`, freed);
  if (files.length > 1) return withFreed(doneText(deleted + gone), freed);
  return withFreed(t(files[0].kind === "video" ? "phoneDelete.doneVideo" : "phoneDelete.donePhoto"), freed);
}
