import { Check, Pause, Trash2 } from "lucide-react";
import { api, errorText, type CopySummary } from "../api";
import { items as itemsLabel } from "../format";
import { num, t, type Key } from "../i18n";
import { rich } from "../ui";
import type { CopyRun } from "./Copying";

interface Props {
  summary: CopySummary;
  run: CopyRun;
  onResume: () => void;
  onBack: () => void;
  /** Shows the archive gallery, when there is one. */
  onArchive?: () => void;
  /** Frees space on the phone the files were copied from. */
  onFree?: () => void;
}

export function SummaryScreen({ summary, run, onResume, onBack, onArchive, onFree }: Props) {
  const stopped = summary.stopped !== null;
  const toArchive = run.dest.kind === "archive";
  const split = run.dest.kind === "archive" && run.dest.splitByDate;
  const safe = summary.copied + (toArchive ? summary.already : 0);
  const path = <b>{summary.destination}</b>;
  const title = stopped
    ? t("summary.stopped")
    : toArchive
      ? t("summary.doneArchive", { items: itemsLabel(safe) })
      : t("summary.doneFolder", { items: itemsLabel(summary.copied) });

  return (
    <div className="center">
      <div className={`done-icon ${stopped || summary.failed.length ? "warn" : ""}`}>
        {stopped ? <Pause size={40} /> : <Check size={40} />}
      </div>
      <h1>{title}</h1>
      <p className="lead">
        {stopped ? (
          <>
            {summary.stopped?.code !== "cancelled" && `${errorText(summary.stopped)} `}
            {t("summary.stoppedLead")}
          </>
        ) : split ? (
          rich("summary.split", "path", path)
        ) : (
          rich("summary.flat", "path", path)
        )}
      </p>
      <ul className="stats">
        <li>
          <b>{num(summary.copied)}</b>
          <span>{t("summary.copied")}</span>
        </li>
        {summary.already > 0 && (
          <li>
            <b>{num(summary.already)}</b>
            <span>{t(toArchive ? "summary.already" : "summary.alreadyFolder")}</span>
          </li>
        )}
        <li>
          <b>{num(summary.failed.length)}</b>
          <span>{t("summary.problems")}</span>
        </li>
      </ul>
      {summary.failed.length > 0 && (
        <>
          <p className="muted">{t("summary.failedTitle")}</p>
          <ul className="failed-list">
            {summary.failed.map((f, k) => (
              <li key={k} title={f.detail}>
                {f.folder ? `${f.folder}/` : ""}
                {f.name}: {t(`reason.${f.reason}` as Key)}
              </li>
            ))}
          </ul>
        </>
      )}
      <div className="actions-row" style={{ marginTop: 20 }}>
        {(stopped || summary.failed.length > 0) && (
          <button className="big" onClick={onResume}>
            {t("summary.resume")}
          </button>
        )}
        {toArchive && onArchive && (
          <button className={`big ${stopped ? "secondary" : ""}`} onClick={onArchive}>
            {t("summary.toArchive")}
          </button>
        )}
        <button className={`big ${stopped || (toArchive && onArchive) ? "secondary" : ""}`} onClick={onBack}>
          {t("summary.back")}
        </button>
        <button className="big secondary" onClick={() => api.openPath(summary.destination)}>
          {t("summary.open")}
        </button>
      </div>
      {onFree && toArchive && !stopped && safe > 0 && (
        <section className="card free">
          <Trash2 size={26} className="ic" />
          <div>
            <h2>{t("summary.freeTitle")}</h2>
            <p className="muted">{t("summary.freeText")}</p>
          </div>
          <button className="secondary" onClick={onFree}>
            {t("summary.free")}
          </button>
        </section>
      )}
    </div>
  );
}
