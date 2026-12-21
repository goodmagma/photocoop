import { useState } from "react";
import { api, errorText, type SearchStatus, type Settings } from "../api";
import { bytes, eta } from "../format";
import { num, t, tn } from "../i18n";

/** What the reading of the photos is doing, in a sentence. */
function stateText(s: SearchStatus): string {
  const counts = { seen: num(s.seen), total: num(s.total) };
  switch (s.state) {
    case "noModel":
      return t("search.noModel");
    case "waiting":
      return t("search.waiting");
    case "reading":
      return [t("search.reading", counts), s.left !== null && eta(s.left)].filter(Boolean).join(" · ");
    case "paused":
      return t("search.paused", counts);
    case "busy":
      return t("search.busy", counts);
    case "battery":
      return t("search.battery", counts);
    case "failed":
      return t("search.failed");
    case "done":
      return tn("search.done", s.seen);
    default:
      return "";
  }
}

/** "Ricerca per descrizione" in the settings: on or off, how far the reading of the photos is, and a
 * way to delete all it keeps. */
export function SearchSettings(props: {
  settings: Settings;
  status: SearchStatus;
  onSettings: (settings: Settings) => void;
  notify: (text: string) => void;
}) {
  const { settings, status, notify } = props;
  const [asking, setAsking] = useState(false);
  const [removing, setRemoving] = useState(false);
  const apply = (change: Promise<Settings>) => change.then(props.onSettings, (e) => notify(errorText(e)));

  const remove = () => {
    const size = bytes(status.bytes);
    setRemoving(true);
    apply(
      api.removeSearch().then((s) => {
        notify(t("search.removed", { size }));
        return s;
      }),
    ).finally(() => {
      setRemoving(false);
      setAsking(false);
    });
  };

  const on = settings.search && status.state !== "off";
  const handled = status.seen + status.without;
  const details = [
    status.without > 0 && tn("search.without", status.without),
    status.state === "reading" && status.slow && t("search.slow"),
    status.state === "failed" && status.error?.detail,
  ].filter(Boolean);
  return (
    <div className="search-set">
      <label className="check">
        <input
          type="checkbox"
          checked={settings.search}
          disabled={removing}
          onChange={(e) => apply(api.setSearch(e.target.checked))}
        />
        <span>
          {t("search.title")}
          <small>{t("search.hint")}</small>
        </span>
      </label>
      {on && (
        <div className="search-run">
          {status.total > 0 && (
            <div className={`bar ${status.state === "done" ? "full" : ""}`}>
              <div
                className={status.state === "reading" || status.state === "done" ? "" : "paused"}
                style={{ width: `${(100 * handled) / status.total}%` }}
              />
            </div>
          )}
          <div className="set-row">
            <span role="status">{stateText(status)}</span>
            {status.state === "failed" ? (
              <button className="secondary small" onClick={() => apply(api.setSearch(true))}>
                {t("common.retry")}
              </button>
            ) : settings.searchPaused ? (
              <button className="secondary small" onClick={() => apply(api.pauseSearch(false))}>
                {t("search.resume")}
              </button>
            ) : (
              status.state === "reading" && (
                <button className="secondary small" onClick={() => apply(api.pauseSearch(true))}>
                  {t("search.pause")}
                </button>
              )
            )}
          </div>
          {details.length > 0 && <p className="set-hint">{details.join(" · ")}</p>}
        </div>
      )}
      {status.bytes > 0 &&
        (asking ? (
          <div className="search-run">
            <p>{t("search.removeAsk")}</p>
            <div className="actions-row end">
              <button className="ghost small" disabled={removing} onClick={() => setAsking(false)}>
                {t("common.cancel")}
              </button>
              <button className="danger small" disabled={removing} onClick={remove}>
                {t("search.remove")}
              </button>
            </div>
          </div>
        ) : (
          <div className="search-run set-row">
            <span className="muted">{t("search.size", { size: bytes(status.bytes) })}</span>
            <button className="ghost small" onClick={() => setAsking(true)}>
              {t("search.remove")}
            </button>
          </div>
        ))}
    </div>
  );
}
