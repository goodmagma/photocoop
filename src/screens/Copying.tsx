import { Folder, ShieldCheck, TriangleAlert } from "lucide-react";
import type { DestRequest, Item, SessionInfo, UiError } from "../api";
import { bytes, eta, items as itemsLabel, wallClock } from "../format";
import { num, t } from "../i18n";
import { ErrorBox } from "../ui";
import { Thumb } from "./Grid";

/** A copy under way, as its events told it. */
export interface CopyRun {
  ids: number[];
  dest: DestRequest;
  /** The archive or the other folder. */
  destination: string;
  /** Files to copy (those already there are not counted). */
  files: number;
  index: number;
  currentId: number | null;
  currentName: string;
  /** Bytes copied and checked so far, of `total`. */
  done: number;
  total: number;
  waiting: UiError | null;
  waitingSince: number | null;
  waitedMs: number;
  relisting: boolean;
  stopping: boolean;
  error: UiError | null;
  started: number;
}

interface Props {
  session: SessionInfo;
  items: Item[];
  run: CopyRun;
  onStop: () => void;
  onBack: () => void;
}

export function CopyScreen({ session, items, run, onStop, onBack }: Props) {
  if (run.error) {
    return (
      <div className="center">
        <div className="copy-card">
          <ErrorBox error={run.error} title={t("copying.failed")} />
          <div className="actions-row">
            <button onClick={onBack}>{t("summary.back")}</button>
          </div>
        </div>
      </div>
    );
  }
  const phone = session.kind === "phone";
  const paused = run.waiting !== null;
  const item = run.currentId !== null ? items.find((i) => i.id === run.currentId) : undefined;
  const elapsed = Date.now() - run.started - run.waitedMs - (run.waitingSince ? Date.now() - run.waitingSince : 0);
  // Not before a few seconds of copying: the first numbers say little.
  const speed = elapsed > 4000 && run.done > 0 ? run.done / (elapsed / 1000) : 0;
  const share = run.total > 0 ? (100 * run.done) / run.total : 0;
  return (
    <div className="center">
      <div className="copy-card">
        <h1>{paused ? t("copying.paused") : t("copying.title", { items: itemsLabel(run.files) })}</h1>
        <div className="bar">
          <div className={paused ? "paused" : ""} style={{ width: `${share}%` }} />
        </div>
        <div className="cp-row">
          <span>
            {t("copying.count", {
              i: num(Math.min(run.index + 1, run.files)),
              n: num(run.files),
              done: bytes(run.done),
              total: bytes(run.total),
            })}
          </span>
          <span className="muted">
            {paused
              ? t("copying.waitingPhone")
              : speed > 0
                ? t("copying.eta", { eta: eta((run.total - run.done) / speed) })
                : ""}
          </span>
        </div>
        {run.currentName ? (
          <div className="current">
            <div className="thumb">{item && <Thumb session={session.session} item={item} />}</div>
            <div>
              <div>{run.currentName}</div>
              <div className="muted small cp-dest">
                <Folder size={14} className="ic" />
                {t("copying.into", { path: destinationDir(run, item) })}
              </div>
            </div>
          </div>
        ) : (
          <p className="muted">{t("copying.starting")}</p>
        )}
        {run.waiting &&
          (phone && !run.relisting ? (
            <div className="alert">
              <TriangleAlert size={22} className="ic" />
              <div>
                <b>{t("copying.lostTitle")}</b>
                <br />
                {t("copying.lostText")}
              </div>
            </div>
          ) : run.relisting ? (
            <div className="alert info">
              <span className="spinner small" />
              <div>
                <b>{t("copying.relistTitle")}</b>
                <br />
                {t("copying.relistText")}
              </div>
            </div>
          ) : (
            <ErrorBox error={run.waiting} />
          ))}
        <p className="safe">
          <ShieldCheck size={16} className="ic" />
          {phone ? t("copying.safePhone") : t("copying.safeFolder")}
        </p>
        <div className="actions-row">
          <button className="secondary" disabled={run.stopping} onClick={onStop}>
            {run.stopping ? t("copying.stopping") : t("copying.stop")}
          </button>
        </div>
      </div>
    </div>
  );
}

/** The folder a file goes to: its year and month inside the archive, when split. */
function destinationDir(run: CopyRun, item: Item | undefined): string {
  if (run.dest.kind === "folder" || !run.dest.splitByDate || !item || item.taken === null) return run.destination;
  const d = wallClock(item.taken);
  return `${run.destination}\\${d.getUTCFullYear()}\\${String(d.getUTCMonth() + 1).padStart(2, "0")}`;
}
