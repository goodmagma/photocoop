import { useEffect, useMemo, useState, type ReactNode } from "react";
import { Check, CircleAlert } from "lucide-react";
import {
  api,
  type ArchiveStatus,
  type DestRequest,
  type FolderInfo,
  type Item,
  type PlanInfo,
  type UiError,
} from "../api";
import { bytes, items as itemsLabel, wallClock } from "../format";
import { t, tn } from "../i18n";
import { ErrorBox, rich } from "../ui";
import { FolderPicker, firstPick, pickedFolder, type FolderPick } from "./Folders";

interface Props {
  ids: number[];
  items: Item[];
  archive: ArchiveStatus | null;
  splitByDate: boolean;
  onArchive: () => Promise<boolean>;
  onCancel: () => void;
  onCopy: (ids: number[], dest: DestRequest, plan: PlanInfo) => Promise<void>;
}

/** What a copy to `dest` would do, asked again when it changes; `delay` waits for typing to stop. */
function usePlan(ids: number[], dest: DestRequest | null, archivePath: string | null | undefined, delay = 0) {
  const [plan, setPlan] = useState<PlanInfo | null>(null);
  const [error, setError] = useState<UiError | null>(null);
  const [checking, setChecking] = useState(false);
  const destKey = JSON.stringify(dest);
  useEffect(() => {
    setPlan(null);
    setError(null);
    if (!dest) return;
    let gone = false;
    setChecking(true);
    const timer = setTimeout(() => {
      api
        .planCopy(ids, dest)
        .then(
          (p) => !gone && setPlan(p),
          (e) => !gone && setError(e as UiError),
        )
        .finally(() => !gone && setChecking(false));
    }, delay);
    return () => {
      gone = true;
      clearTimeout(timer);
    };
    // `dest` is rebuilt on every render: `destKey` says when it really changed.
  }, [ids, destKey, archivePath]);
  return { plan, error, setError, checking };
}

function useEscape(onCancel: () => void) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onCancel();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);
}

/** The archive folder, and a way to choose another. */
function ArchiveCard({ archive, onArchive }: { archive: ArchiveStatus | null; onArchive: () => void }) {
  return (
    <div className="dest-opt on">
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
      <button className="secondary" onClick={onArchive}>
        {archive?.path ? t("common.changeDots") : t("common.chooseDots")}
      </button>
    </div>
  );
}

/** Whether the files fit, and the buttons. */
function Footer(props: {
  plan: PlanInfo | null;
  starting: boolean;
  onCancel: () => void;
  onStart: () => void;
  children?: ReactNode;
}) {
  const { plan } = props;
  return (
    <>
      {plan && plan.files > 0 && plan.free !== null && (
        <p className={`space ${plan.fits ? "" : "no"}`}>
          {plan.fits ? <Check size={16} className="ic" /> : <CircleAlert size={16} className="ic" />}
          {t(plan.fits ? "dest.space" : "dest.noSpace", {
            // The safety margin kept free on the disk is not shown: only the files.
            needed: bytes(plan.bytes),
            free: bytes(plan.free),
          })}
        </p>
      )}
      <div className="actions-row end">
        <button className="secondary" onClick={props.onCancel}>
          {t("common.cancel")}
        </button>
        <button disabled={!plan || plan.files === 0 || !plan.fits || props.starting} onClick={props.onStart}>
          {t("dest.copy")}
        </button>
      </div>
    </>
  );
}

/** Starts the copy; the error stays in the dialog. */
function useStart(props: Pick<Props, "ids" | "onCopy">, setError: (e: UiError) => void) {
  const [starting, setStarting] = useState(false);
  const start = async (dest: DestRequest | null, plan: PlanInfo | null) => {
    if (!dest || !plan || plan.files === 0 || !plan.fits || starting) return;
    setStarting(true);
    try {
      await props.onCopy(props.ids, dest, plan);
    } catch (e) {
      setError(e as UiError);
      setStarting(false);
    }
  };
  return { starting, start };
}

/** Copying into the archive by date: shown before anything is copied. */
export function CopyDialog(props: Props) {
  const { ids, items, archive, onCancel } = props;
  const [split, setSplit] = useState(props.splitByDate);
  const archiveReady = archive?.state === "ready";
  const dest: DestRequest | null = archiveReady ? { kind: "archive", splitByDate: split, folder: null } : null;
  const { plan, error, setError, checking } = usePlan(ids, dest, archive?.path);
  const { starting, start } = useStart(props, setError);
  useEscape(onCancel);

  // The year and month folders the new files go into.
  const months = useMemo(() => {
    const chosen = new Set(ids);
    const found = new Set<string>();
    for (const item of items) {
      if (!chosen.has(item.id) || item.archived || item.taken === null) continue;
      found.add(wallClock(item.taken).toISOString().slice(0, 7).replace("-", "\\"));
    }
    const sorted = [...found].sort();
    return sorted.length > 3 ? `${sorted[0]}, ${sorted[1]} … ${sorted[sorted.length - 1]}` : sorted.join(", ");
  }, [ids, items]);

  return (
    <div className="dialog-back" onClick={(e) => e.target === e.currentTarget && onCancel()}>
      <div className="dialog wide" role="dialog" aria-modal="true">
        <h2>{t("dest.title", { items: itemsLabel(ids.length) })}</h2>
        <ArchiveCard archive={archive} onArchive={props.onArchive} />
        <div className="dest-info">
          {error && error.code !== "noArchive" && <ErrorBox error={error} />}
          {checking && !plan && <p className="muted">{t("dest.checking")}</p>}
          {plan && archive?.path && (
            <>
              {plan.files > 0 && (
                <label className="check split">
                  <input type="checkbox" checked={split} onChange={(e) => setSplit(e.target.checked)} />
                  <span>
                    {t("dest.split")}
                    <small>
                      {split && months
                        ? rich("dest.splitOn", "folders", <b>{months}</b>)
                        : rich("dest.splitOff", "path", <b>{archive.path}</b>)}
                    </small>
                  </span>
                </label>
              )}
              {plan.already > 0 && (
                <p className="muted">
                  {plan.files > 0
                    ? tn("dest.already", plan.already, { items: itemsLabel(plan.already) })
                    : t("dest.allAlready")}
                </p>
              )}
            </>
          )}
        </div>
        <Footer plan={plan} starting={starting} onCancel={onCancel} onStart={() => start(dest, plan)} />
      </div>
    </div>
  );
}

/** Copying into a folder of the user in the archive: which one, then what it takes. */
export function CopyToFolderDialog(props: Props & { folders: FolderInfo[]; covers: { session: number; items: Item[] } | null }) {
  const { ids, archive, onCancel } = props;
  const [pick, setPick] = useState<FolderPick>(() => firstPick(props.folders));
  const [name, setName] = useState("");
  const folder = pickedFolder(pick, name);
  const archiveReady = archive?.state === "ready";
  const dest: DestRequest | null =
    archiveReady && folder ? { kind: "archive", splitByDate: props.splitByDate, folder } : null;
  const { plan, error, setError, checking } = usePlan(ids, dest, archive?.path, pick.kind === "new" ? 300 : 0);
  const { starting, start } = useStart(props, setError);
  useEscape(onCancel);

  return (
    <div className="dialog-back" onClick={(e) => e.target === e.currentTarget && onCancel()}>
      <div className="dialog wide" role="dialog" aria-modal="true">
        <h2>{tn("toFolder.title", ids.length)}</h2>
        {!archiveReady && <ArchiveCard archive={archive} onArchive={props.onArchive} />}
        <FolderPicker
          folders={props.folders}
          pick={pick}
          setPick={setPick}
          name={name}
          setName={setName}
          onEnter={() => start(dest, plan)}
          covers={props.covers}
        />
        <div className="dest-info">
          {error && error.code !== "noArchive" && <ErrorBox error={error} />}
          {checking && !plan && folder && <p className="muted">{t("dest.checking")}</p>}
          {plan && (
            <>
              {plan.files > 0 && <p className="muted">{rich("toFolder.into", "path", <b>{plan.destination}</b>)}</p>}
              {plan.already > 0 && (
                <p className="muted">
                  {plan.files > 0
                    ? tn("toFolder.already", plan.already, { items: itemsLabel(plan.already) })
                    : t("toFolder.allAlready")}
                </p>
              )}
            </>
          )}
          <p className="muted small">{t("toFolder.note")}</p>
        </div>
        <Footer plan={plan} starting={starting} onCancel={onCancel} onStart={() => start(dest, plan)} />
      </div>
    </div>
  );
}
