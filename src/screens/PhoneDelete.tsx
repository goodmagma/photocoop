import { useEffect, useRef, useState, type FormEvent } from "react";
import { Trash2, TriangleAlert } from "lucide-react";
import { api, errorText, type DeleteInfo, type Item, type SessionInfo, type UiError } from "../api";
import { items as itemsLabel } from "../format";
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
  const [understood, setUnderstood] = useState(false);
  const check = useRef<HTMLInputElement>(null);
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
  // From the keyboard: Enter deletes what has a copy; what is lost needs the space bar first.
  useEffect(() => {
    if (info) (info.lost.length ? check.current : go.current)?.focus();
  }, [info]);

  const lost = info?.lost.length ?? 0;
  const safe = info ? info.files - lost : 0;
  const one = files.length === 1;
  const ready = info !== null && (lost === 0 || understood);
  const start = (e: FormEvent) => {
    e.preventDefault();
    if (ready) onStart(info);
  };
  return (
    <Dialog onClose={onClose}>
      <form onSubmit={start}>
        <h2>
          {one
            ? t(files[0].kind === "video" ? "phoneDelete.titleVideo" : "phoneDelete.titlePhoto")
            : t("phoneDelete.titleMany", { items: itemsLabel(files.length) })}
        </h2>
        <p>{t("phoneDelete.final")}</p>
        {lost > 0 && <p className="danger-text">{one ? t("phoneDelete.lostOne") : tn("phoneDelete.lost", lost)}</p>}
        {safe > 0 && <p>{one ? t("phoneDelete.safeOne") : tn("phoneDelete.safe", safe)}</p>}
        {files.some((i) => i.origin === "whatsapp") && <p className="muted small">{t("phoneDelete.whatsapp")}</p>}
        {lost > 0 && (
          <label className="check">
            <input
              ref={check}
              type="checkbox"
              checked={understood}
              onChange={(e) => setUnderstood(e.target.checked)}
            />
            <span>{t("free.understand")}</span>
          </label>
        )}
        {error && <ErrorBox error={error} />}
        <div className="actions-row end">
          <button type="button" className="secondary" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button ref={go} className="danger" disabled={!ready}>
            <Trash2 size={16} />
            {t("phoneDelete.confirm")}
          </button>
        </div>
      </form>
    </Dialog>
  );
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
        {run.files > 1 && `${t("free.count", { i: num(run.done), n: num(run.files) })} · `}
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
      {gone > 0 && <p>{doneText(gone)}</p>}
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

/** What to say once `n` of the `files` went, and nothing went wrong. */
export function deletedText(files: Item[], n: number): string {
  if (files.length > 1) return doneText(n);
  return t(files[0].kind === "video" ? "phoneDelete.doneVideo" : "phoneDelete.donePhoto");
}
