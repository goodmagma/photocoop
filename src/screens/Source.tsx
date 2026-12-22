import { useEffect, useState } from "react";
import { FolderOpen, HardDrive, ShieldCheck, Smartphone, Trash2 } from "lucide-react";
import { api, type ArchiveStatus, type PhoneState, type UiError } from "../api";
import { bytes } from "../format";
import { HenPuzzled } from "../hen";
import { t } from "../i18n";
import { ErrorBox, rich } from "../ui";

/** How often the phone is looked for. */
const PHONE_POLL_MS = 2000;

interface Props {
  archive: ArchiveStatus | null;
  whatsapp: { received: boolean; sent: boolean };
  setWhatsapp: (w: { received: boolean; sent: boolean }) => void;
  onPhone: () => Promise<UiError | null>;
  /** Opens the phone to free space on it. */
  onFree: () => Promise<UiError | null>;
  onFolder: () => Promise<UiError | null>;
  onArchive: () => Promise<boolean>;
}

export function SourceScreen(props: Props) {
  const phone = usePhone();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ card: "phone" | "folder"; error: UiError } | null>(null);
  const ready = phone?.state === "ready";
  const { received, sent } = props.whatsapp;

  const open = async (card: "phone" | "folder", free = false) => {
    setBusy(true);
    setError(null);
    const failed = await (card === "folder" ? props.onFolder() : free ? props.onFree() : props.onPhone());
    setBusy(false);
    if (failed) setError({ card, error: failed });
  };

  return (
    <div className="center">
      {props.archive?.state === "missing" && (
        <section className="card away" role="status">
          <div className="icon">
            <HardDrive size={26} />
          </div>
          <div>
            <h2>{t("source.awayTitle")}</h2>
            <p className="muted">{rich("source.awayText", "path", <b>{props.archive.path}</b>)}</p>
          </div>
          <button className="secondary small" onClick={props.onArchive}>
            {t("source.awayPick")}
          </button>
        </section>
      )}
      <h1>{t("source.title")}</h1>
      <p className="lead">{t("source.lead")}</p>
      <div className="cards">
        <section className="card">
          <div className="icon">
            <Smartphone size={26} />
          </div>
          <h2>{t("source.phone")}</h2>
          <PhoneStatus phone={phone} />
          {ready ? (
            <>
              <label className="check">
                <input
                  type="checkbox"
                  checked={received}
                  onChange={(e) => props.setWhatsapp({ received: e.target.checked, sent: e.target.checked && sent })}
                />
                <span>
                  {t("source.whatsapp")}
                  <small>{t("source.whatsappHint")}</small>
                </span>
              </label>
              <label className="check sub">
                <input
                  type="checkbox"
                  checked={received && sent}
                  disabled={!received}
                  onChange={(e) => props.setWhatsapp({ received, sent: e.target.checked })}
                />
                <span>
                  {t("source.whatsappSent")}
                  <small>{t("source.whatsappSentHint")}</small>
                </span>
              </label>
            </>
          ) : (
            phone && (
              <>
                <HenPuzzled />
                <ol className="steps">
                  <li>{t("source.step1")}</li>
                  <li>{t("source.step2")}</li>
                  <li>{t("source.step3")}</li>
                  <li>{t("source.step4")}</li>
                </ol>
              </>
            )
          )}
          {error?.card === "phone" && <ErrorBox error={error.error} />}
          <div className="actions stack">
            <button className="big" disabled={!ready || busy} onClick={() => open("phone")}>
              {t("source.goPhone")}
            </button>
            {ready && props.archive?.state === "ready" && (
              <button className="ghost small" disabled={busy} onClick={() => open("phone", true)}>
                <Trash2 size={15} />
                {t("source.free")}
              </button>
            )}
          </div>
        </section>
        <section className="card">
          <div className="icon">
            <FolderOpen size={26} />
          </div>
          <h2>{t("source.folder")}</h2>
          <p className="muted">{t("source.folderHint")}</p>
          {error?.card === "folder" && <ErrorBox error={error.error} />}
          <div className="actions">
            <button className="big secondary" disabled={busy} onClick={() => open("folder")}>
              {t("source.goFolder")}
            </button>
          </div>
        </section>
      </div>
      <div className="footnote">
        <ArchiveNote archive={props.archive} onArchive={props.onArchive} />
        <span>
          <ShieldCheck size={16} className="ic" />
          {t("source.noCloud")}
        </span>
      </div>
    </div>
  );
}

/** The phone's state, asked again every couple of seconds while this screen is open. */
function usePhone(): PhoneState | null {
  const [phone, setPhone] = useState<PhoneState | null>(null);
  useEffect(() => {
    let timer: number | undefined;
    let gone = false;
    const check = () =>
      api
        .phoneStatus()
        .then(
          (s) => !gone && setPhone(s),
          () => {},
        )
        .finally(() => {
          if (!gone) timer = window.setTimeout(check, PHONE_POLL_MS);
        });
    check();
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, []);
  return phone;
}

function PhoneStatus({ phone }: { phone: PhoneState | null }) {
  if (!phone) {
    return (
      <div className="status off">
        <span className="spinner small" />
        <span>{t("source.phoneSearching")}</span>
      </div>
    );
  }
  const [on, text] =
    phone.state === "ready"
      ? [true, t("source.phoneReady", { name: phone.label })]
      : phone.state === "locked"
        ? [false, t("source.phoneLocked", { name: phone.label })]
        : phone.state === "error"
          ? [false, t("source.phoneError")]
          : [false, t("source.phoneNone")];
  return (
    <div className={`status ${on ? "" : "off"}`}>
      <span className="dot" />
      <span>{text}</span>
    </div>
  );
}

function ArchiveNote({ archive, onArchive }: { archive: ArchiveStatus | null; onArchive: () => void }) {
  // Said at the top of the screen when its disk is not connected.
  if (!archive || archive.state === "missing") return <span />;
  const link = (label: string) => (
    <a
      href="#"
      onClick={(e) => {
        e.preventDefault();
        onArchive();
      }}
    >
      {label}
    </a>
  );
  return (
    <span>
      <HardDrive size={16} className="ic" />
      {archive.state === "ready" && archive.path ? (
        <span>
          {rich("source.archiveIn", "path", <b>{archive.path}</b>)}
          {archive.free !== null && ` · ${t("free", { size: bytes(archive.free) })}`} · {link(t("common.change"))}
        </span>
      ) : (
        <span>
          {t("source.archiveUnset")} · {link(t("common.choose"))}
        </span>
      )}
    </span>
  );
}
