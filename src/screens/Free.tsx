import { useEffect, useState } from "react";
import { Check, Pause, ShieldCheck, Smartphone, Trash2, TriangleAlert } from "lucide-react";
import { api, errorText, type FreeInfo, type FreeReport, type FreeRequest, type Item, type SessionInfo, type UiError } from "../api";
import { bytes, items as itemsLabel, monthTitle } from "../format";
import { num, t, tn, type Key } from "../i18n";
import { Dialog, ErrorBox, rich } from "../ui";

/** A deletion under way, as its events told it. */
export interface FreeRun {
  /** Files to delete, as planned when it started. */
  files: number;
  index: number;
  done: number;
  freed: number;
  currentId: number | null;
  currentName: string;
  waiting: UiError | null;
  stopping: boolean;
  /** It could not start: nothing was deleted. */
  error: UiError | null;
  report: FreeReport | null;
}

export const NEW_RUN = (files: number): FreeRun => ({
  files,
  index: 0,
  done: 0,
  freed: 0,
  currentId: null,
  currentName: "",
  waiting: null,
  stopping: false,
  error: null,
  report: null,
});

/** What can stay on the phone: the files of the last days. */
const KEEP: [number, Key][] = [
  [7, "free.keep7"],
  [30, "free.keep30"],
  [90, "free.keep90"],
  [365, "free.keep365"],
  [0, "free.keep0"],
];

interface Props {
  session: SessionInfo;
  /** The files of the phone: the plan is worked out again when they change. */
  items: Item[];
  request: FreeRequest;
  setRequest: (r: FreeRequest) => void;
  /** Whether the phone was read with its WhatsApp files. */
  whatsappListed: boolean;
  run: FreeRun | null;
  onStart: (info: FreeInfo) => Promise<void>;
  onStop: () => void;
  /** Shows the files not in the archive yet, to copy them. */
  onCopyFirst: () => void;
  onCancel: () => void;
  onHome: () => void;
  onContinue: () => void;
}

export function FreeScreen(props: Props) {
  const { run } = props;
  if (run?.error) {
    return (
      <div className="center">
        <div className="copy-card">
          <ErrorBox error={run.error} title={t("free.failed")} />
          <div className="actions-row">
            <button onClick={props.onCancel}>{t("common.back")}</button>
          </div>
        </div>
      </div>
    );
  }
  if (run?.report) return <FreeDone report={run.report} onHome={props.onHome} onContinue={props.onContinue} />;
  if (run) return <FreeProgress run={run} onStop={props.onStop} />;
  return <FreePlan {...props} />;
}

function FreePlan(props: Props) {
  const { request, setRequest } = props;
  const [info, setInfo] = useState<FreeInfo | null>(null);
  const [error, setError] = useState<UiError | null>(null);
  const [confirming, setConfirming] = useState(false);
  const count = props.items.length;

  useEffect(() => {
    let gone = false;
    api.planFree(request).then(
      (i) => {
        if (gone) return;
        setInfo(i);
        setError(null);
      },
      (e) => !gone && setError(e as UiError),
    );
    return () => {
      gone = true;
    };
  }, [request, count]);

  if (error) {
    return (
      <div className="center">
        <div className="copy-card">
          <ErrorBox error={error} />
          <div className="actions-row">
            <button onClick={props.onCancel}>{t("common.back")}</button>
          </div>
        </div>
      </div>
    );
  }
  if (!info) {
    return (
      <div className="center reading">
        <span className="spinner" />
      </div>
    );
  }
  const keep = KEEP.find(([d]) => d === request.keepDays) ?? KEEP[1];
  return (
    <div className="center">
      <div className="copy-card free-card">
        <h1>{t("free.title")}</h1>
        <p className="muted">{t("free.lead")}</p>
        <div className="free-sum">
          <b className="free-big">{bytes(info.bytes)}</b>
          <span>{info.files ? rich("free.can", "items", <b>{itemsLabel(info.files)}</b>) : t("free.nothing")}</span>
        </div>
        <label className="keep">
          {t("free.keep")}
          <select value={request.keepDays} onChange={(e) => setRequest({ ...request, keepDays: Number(e.target.value) })}>
            {KEEP.map(([d, key]) => (
              <option key={d} value={d}>
                {t(key)}
              </option>
            ))}
          </select>
        </label>
        {props.whatsappListed && (
          <label className="check">
            <input
              type="checkbox"
              checked={request.whatsapp}
              onChange={(e) => setRequest({ ...request, whatsapp: e.target.checked })}
            />
            <span>
              {t("free.whatsapp")}
              <small>{t("free.whatsappHint")}</small>
            </span>
          </label>
        )}
        {(info.recent.files > 0 || info.whatsapp.files > 0 || info.notArchived.files > 0 || info.discarded.files > 0) && (
          <div className="keep-list">
            <b>{t("free.stays")}</b>
            <ul>
              {info.recent.files > 0 && (
                <li>{t("free.staysRecent", { items: itemsLabel(info.recent.files), keep: t(keep[1]) })}</li>
              )}
              {info.whatsapp.files > 0 && <li>{t("free.staysWhatsapp", { items: itemsLabel(info.whatsapp.files) })}</li>}
              {info.notArchived.files > 0 && (
                <li>
                  {t("free.staysNew", { items: itemsLabel(info.notArchived.files) })} ·{" "}
                  <a
                    href="#"
                    onClick={(e) => {
                      e.preventDefault();
                      props.onCopyFirst();
                    }}
                  >
                    {t("free.copyFirst")}
                  </a>
                </li>
              )}
              {info.discarded.files > 0 && (
                <li>{t("free.staysDiscarded", { items: itemsLabel(info.discarded.files) })}</li>
              )}
            </ul>
          </div>
        )}
        {info.months.length > 0 && (
          <details className="free-months">
            <summary>{t("free.months")}</summary>
            <div className="wrap">
              <table>
                <tbody>
                  {info.months.map((m) => (
                    <tr key={m.month ?? ""}>
                      <td>{m.month ? monthTitle(new Date(Date.UTC(+m.month.slice(0, 4), +m.month.slice(5) - 1, 15))) : t("free.noDate")}</td>
                      <td>{itemsLabel(m.files)}</td>
                      <td>{bytes(m.bytes)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </details>
        )}
        <div className="actions-row">
          <button className="secondary" onClick={props.onCancel}>
            {t("common.cancel")}
          </button>
          <button className="danger" disabled={info.files === 0} onClick={() => setConfirming(true)}>
            <Trash2 size={16} />
            {t("free.go")}
          </button>
        </div>
      </div>
      {confirming && <FreeConfirm info={info} onClose={() => setConfirming(false)} onStart={props.onStart} />}
    </div>
  );
}

function FreeConfirm(props: { info: FreeInfo; onClose: () => void; onStart: (info: FreeInfo) => Promise<void> }) {
  const { info } = props;
  const [understood, setUnderstood] = useState(false);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog onClose={props.onClose}>
      <h2>{t("free.confirmTitle", { items: itemsLabel(info.files) })}</h2>
      <p>{t("free.confirmText", { size: bytes(info.bytes) })}</p>
      <p className="danger-text">{rich("free.confirmWarn", "path", <b>{info.archive}</b>)}</p>
      <label className="check">
        <input type="checkbox" checked={understood} onChange={(e) => setUnderstood(e.target.checked)} />
        <span>{t("free.understand")}</span>
      </label>
      <div className="actions-row end">
        <button className="secondary" onClick={props.onClose}>
          {t("common.cancel")}
        </button>
        <button
          className="danger"
          disabled={!understood || busy}
          onClick={() => {
            setBusy(true);
            props.onStart(info).finally(() => setBusy(false));
          }}
        >
          <Trash2 size={16} />
          {t("free.confirm")}
        </button>
      </div>
    </Dialog>
  );
}

function FreeProgress(props: { run: FreeRun; onStop: () => void }) {
  const { run } = props;
  const paused = run.waiting !== null;
  const share = run.files > 0 ? (100 * run.done) / run.files : 0;
  return (
    <div className="center">
      <div className="copy-card">
        <h1>{paused ? t("free.paused") : t("free.deleting")}</h1>
        <div className="bar">
          <div className={paused ? "paused" : ""} style={{ width: `${share}%` }} />
        </div>
        <div className="cp-row">
          <span>{t("free.count", { i: num(run.done), n: num(run.files) })}</span>
          <span className="muted">{t("free.freed", { size: bytes(run.freed) })}</span>
        </div>
        {paused ? (
          <div className="alert">
            <TriangleAlert size={22} className="ic" />
            <div>
              <b>{t("free.lostTitle")}</b>
              <br />
              {t("free.lostText")}
            </div>
          </div>
        ) : run.currentName ? (
          <div className="current">
            {/* No thumbnail: nothing else is read from the phone while it deletes. */}
            <div className="thumb">
              <Smartphone size={22} />
            </div>
            <div>
              <div>{run.currentName}</div>
              <div className="muted small">{t("free.checking")}</div>
            </div>
          </div>
        ) : (
          <p className="muted">{t("free.starting")}</p>
        )}
        <p className="safe">
          <ShieldCheck size={16} className="ic" />
          {t("free.safe")}
        </p>
        <div className="actions-row">
          <button className="secondary" disabled={run.stopping} onClick={props.onStop}>
            {run.stopping ? t("copying.stopping") : t("free.stop")}
          </button>
        </div>
      </div>
    </div>
  );
}

function FreeDone(props: { report: FreeReport; onHome: () => void; onContinue: () => void }) {
  const { report } = props;
  const stopped = report.stopped !== null && report.left > 0;
  const path = <b>{report.archive}</b>;
  return (
    <div className="center">
      <div className={`done-icon ${stopped || report.kept.length ? "warn" : ""}`}>
        {stopped ? <Pause size={40} /> : <Check size={40} />}
      </div>
      <h1>{stopped ? t("free.stopped") : t("free.done", { size: bytes(report.bytes) })}</h1>
      <p className="lead">
        {stopped ? (
          <>
            {report.stopped?.code !== "cancelled" && `${errorText(report.stopped)} `}
            {t("free.stoppedLead", { items: itemsLabel(report.deleted), left: tn("free.left", report.left) })}
          </>
        ) : (
          rich("free.doneLead", "path", path)
        )}
      </p>
      <ul className="stats">
        <li>
          <b>{num(report.deleted)}</b>
          <span>{t("free.deleted")}</span>
        </li>
        {report.gone > 0 && (
          <li>
            <b>{num(report.gone)}</b>
            <span>{t("free.gone")}</span>
          </li>
        )}
        {report.kept.length > 0 && (
          <li className="warn-li">
            <b>{num(report.kept.length)}</b>
            <span>{t("free.kept")}</span>
          </li>
        )}
      </ul>
      {report.kept.length > 0 && (
        <ul className="failed-list">
          {report.kept.map((f, k) => (
            <li key={k} title={f.detail}>
              {f.folder ? `${f.folder}/` : ""}
              {f.name}: {t(`free.reason.${f.reason}` as Key)}
            </li>
          ))}
        </ul>
      )}
      <p className="muted small free-log">{rich("free.logNote", "path", <code>{report.log}</code>)}</p>
      <div className="actions-row" style={{ marginTop: 8 }}>
        {stopped && (
          <button className="big" onClick={props.onContinue}>
            {t("free.continue")}
          </button>
        )}
        <button className={`big ${stopped ? "secondary" : ""}`} onClick={props.onHome}>
          {t("free.home")}
        </button>
        <button className="big secondary" onClick={() => api.openFreeLog().catch(() => {})}>
          {t("free.openLog")}
        </button>
      </div>
    </div>
  );
}
