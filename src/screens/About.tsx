import { useEffect, useState } from "react";
import { Download, ExternalLink, FileText, RefreshCw } from "lucide-react";
import { api, type AboutInfo, type UpdateInfo } from "../api";
import { t } from "../i18n";
import { Logo } from "../ui";
import { Dialog } from "./Albums";

/** "Informazioni su PhotoCoop": version, project page, licences and updates, as in Screencup. */
export function AboutDialog(props: {
  /** The automatic check, from the settings. */
  updates: boolean;
  onUpdates: (on: boolean) => void;
  /** A newer version found by the background check or by "Verifica aggiornamenti". */
  found: UpdateInfo | null;
  /** A copy or a deletion is running: no update now. */
  busy: boolean;
  onInstall: () => void;
  notify: (text: string) => void;
  onClose: () => void;
}) {
  const { notify } = props;
  const [info, setInfo] = useState<AboutInfo | null>(null);
  /** Result of "Verifica aggiornamenti": null before, "none" when up to date. */
  const [check, setCheck] = useState<"checking" | "none" | null>(null);

  useEffect(() => {
    api.aboutInfo().then(setInfo, (e) => notify(String(e)));
  }, [notify]);

  const run = (call: () => Promise<void>, error: (e: unknown) => string = String) =>
    call().catch((e) => notify(error(e)));

  const checkNow = () => {
    setCheck("checking");
    api.checkUpdate().then(
      // A version found also arrives as `update-available`, which sets `found`.
      (u) => setCheck(u ? null : "none"),
      (e) => {
        // Usually no network, or no release published yet: the raw text is technical.
        console.warn("update check:", e);
        setCheck(null);
        notify(t("update.unreachable"));
      },
    );
  };

  return (
    <Dialog onClose={props.onClose}>
      <div className="about">
        <div className="about-icon">
          <Logo />
        </div>
        <h2>PhotoCoop</h2>
        <p className="about-version">{t("about.version", { version: info?.version ?? "…" })}</p>
        <p>{t("about.tagline")}</p>
        <div className="about-links">
          <button onClick={() => run(api.openRepository)} title={info?.repository}>
            <ExternalLink size={16} />
            {t("about.github")}
          </button>
          <button
            className="ghost"
            onClick={() => run(api.openLicenses, (e) => t("about.licensesMissing", { path: String(e) }))}
          >
            <FileText size={16} />
            {t("about.licenses")}
          </button>
        </div>
        <div className="about-update">
          {props.found ? (
            <>
              <button onClick={props.onInstall} disabled={props.busy}>
                <Download size={16} />
                {t("update.installVersion", { version: props.found.version })}
              </button>
              {props.busy && <p className="about-version">{t("update.busy")}</p>}
            </>
          ) : (
            <button className="ghost" onClick={checkNow} disabled={check === "checking"}>
              <RefreshCw size={16} />
              {check === "checking" ? t("update.checking") : t("update.check")}
            </button>
          )}
          {check === "none" && !props.found && <p className="about-version">{t("update.upToDate")}</p>}
        </div>
        <label className="check about-auto">
          <input type="checkbox" checked={props.updates} onChange={(e) => props.onUpdates(e.target.checked)} />
          <span>
            {t("about.updates")}
            <small>{t("about.updatesHint")}</small>
          </span>
        </label>
        <p className="about-legal">© 2026 goodmagma · {t("about.license")}</p>
        <div className="actions-row end">
          <button className="ghost" onClick={props.onClose}>
            {t("common.close")}
          </button>
        </div>
      </div>
    </Dialog>
  );
}
