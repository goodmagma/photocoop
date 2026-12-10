import { useEffect, useMemo, useState } from "react";
import { Check, CircleAlert } from "lucide-react";
import { api, type ArchiveStatus, type DestRequest, type Item, type PlanInfo, type UiError } from "../api";
import { bytes, items as itemsLabel, wallClock } from "../format";
import { t, tn } from "../i18n";
import { ErrorBox, rich } from "../ui";

interface Props {
  ids: number[];
  items: Item[];
  archive: ArchiveStatus | null;
  splitByDate: boolean;
  onArchive: () => Promise<boolean>;
  onCancel: () => void;
  onCopy: (ids: number[], dest: DestRequest, plan: PlanInfo) => Promise<void>;
}

/** Where the chosen files go: shown before anything is copied. */
export function CopyDialog({ ids, items, archive, splitByDate, onArchive, onCancel, onCopy }: Props) {
  const [kind, setKind] = useState<"archive" | "folder">("archive");
  const [folder, setFolder] = useState<string | null>(null);
  const [split, setSplit] = useState(splitByDate);
  const [plan, setPlan] = useState<PlanInfo | null>(null);
  const [error, setError] = useState<UiError | null>(null);
  const [checking, setChecking] = useState(false);
  const [starting, setStarting] = useState(false);

  const archiveReady = archive?.state === "ready";
  const dest: DestRequest | null =
    kind === "archive" ? (archiveReady ? { kind, splitByDate: split } : null) : folder ? { kind, path: folder } : null;
  const destKey = JSON.stringify(dest);

  useEffect(() => {
    setPlan(null);
    setError(null);
    if (!dest) return;
    let gone = false;
    setChecking(true);
    api
      .planCopy(ids, dest)
      .then(
        (p) => !gone && setPlan(p),
        (e) => !gone && setError(e as UiError),
      )
      .finally(() => !gone && setChecking(false));
    return () => {
      gone = true;
    };
    // `dest` is rebuilt on every render: `destKey` says when it really changed.
  }, [ids, destKey, archive?.path]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onCancel();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  // The year and month folders the new files go into.
  const folders = useMemo(() => {
    const chosen = new Set(ids);
    const months = new Set<string>();
    for (const item of items) {
      if (!chosen.has(item.id) || item.archived || item.taken === null) continue;
      months.add(wallClock(item.taken).toISOString().slice(0, 7).replace("-", "\\"));
    }
    const sorted = [...months].sort();
    return sorted.length > 3 ? `${sorted[0]}, ${sorted[1]} … ${sorted[sorted.length - 1]}` : sorted.join(", ");
  }, [ids, items]);

  const chooseFolder = async () => {
    const path = await api.pickFolder(t("dest.otherPickTitle"), folder);
    if (path) {
      setFolder(path);
      setKind("folder");
    }
  };

  const chooseArchive = async () => {
    if (await onArchive()) setKind("archive");
  };

  const start = async () => {
    if (!dest || !plan) return;
    setStarting(true);
    try {
      await onCopy(ids, dest, plan);
    } catch (e) {
      setError(e as UiError);
      setStarting(false);
    }
  };

  const toArchive = kind === "archive";
  const target = toArchive ? archive?.path : folder;
  return (
    <div className="dialog-back" onClick={(e) => e.target === e.currentTarget && onCancel()}>
      <div className="dialog wide" role="dialog" aria-modal="true">
        <h2>{t("dest.title", { items: itemsLabel(ids.length) })}</h2>
        <div
          className={`dest-opt ${toArchive ? "on" : ""}`}
          role="radio"
          aria-checked={toArchive}
          onClick={() => setKind("archive")}
        >
          <span className="radio" />
          <div className="dest-text">
            <b>{t("dest.archive")}</b>
            {archive?.path && archive.state !== "unset" ? (
              <>
                <span>{archive.path}</span>
                <span className="muted small">
                  {archive.state === "missing"
                    ? t("error.archiveMissing")
                    : [
                        t("dest.archiveInfo", { items: itemsLabel(archive.files ?? 0) }),
                        archive.free !== null ? t("free", { size: bytes(archive.free) }) : "",
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                </span>
              </>
            ) : (
              <span className="muted small">{t("dest.archiveUnset")}</span>
            )}
          </div>
          <button
            className="secondary"
            onClick={(e) => {
              e.stopPropagation();
              chooseArchive();
            }}
          >
            {archive?.path ? t("common.changeDots") : t("common.chooseDots")}
          </button>
        </div>
        <div
          className={`dest-opt ${toArchive ? "" : "on"}`}
          role="radio"
          aria-checked={!toArchive}
          onClick={() => (folder ? setKind("folder") : chooseFolder())}
        >
          <span className="radio" />
          <div className="dest-text">
            <b>{t("dest.other")}</b>
            {folder && <span>{folder}</span>}
            <span className="muted small">{t("dest.otherHint")}</span>
          </div>
          <button
            className="secondary"
            onClick={(e) => {
              e.stopPropagation();
              chooseFolder();
            }}
          >
            {t("common.chooseDots")}
          </button>
        </div>

        <div className="dest-info">
          {error && error.code !== "noArchive" && <ErrorBox error={error} />}
          {checking && !plan && <p className="muted">{t("dest.checking")}</p>}
          {plan && target && (
            <>
              {plan.files > 0 &&
                (toArchive ? (
                  <label className="check split">
                    <input type="checkbox" checked={split} onChange={(e) => setSplit(e.target.checked)} />
                    <span>
                      {t("dest.split")}
                      <small>
                        {split && folders
                          ? rich("dest.splitOn", "folders", <b>{folders}</b>)
                          : rich("dest.splitOff", "path", <b>{target}</b>)}
                      </small>
                    </span>
                  </label>
                ) : (
                  <p className="muted">{rich("dest.flat", "path", <b>{target}</b>)}</p>
                ))}
              {toArchive && plan.already > 0 && (
                <p className="muted">
                  {plan.files > 0
                    ? tn("dest.already", plan.already, { items: itemsLabel(plan.already) })
                    : t("dest.allAlready")}
                </p>
              )}
              {plan.files > 0 && plan.free !== null && (
                <p className={`space ${plan.fits ? "" : "no"}`}>
                  {plan.fits ? <Check size={16} className="ic" /> : <CircleAlert size={16} className="ic" />}
                  {t(plan.fits ? "dest.space" : "dest.noSpace", {
                    // The safety margin kept free on the disk is not shown: only the files.
                    needed: bytes(plan.bytes),
                    free: bytes(plan.free),
                  })}
                </p>
              )}
            </>
          )}
        </div>
        <div className="actions-row end">
          <button className="secondary" onClick={onCancel}>
            {t("common.cancel")}
          </button>
          <button disabled={!plan || plan.files === 0 || !plan.fits || starting} onClick={start}>
            {t("dest.copy")}
          </button>
        </div>
      </div>
    </div>
  );
}
