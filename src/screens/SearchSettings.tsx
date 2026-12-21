import { useState } from "react";
import { api, errorText, type SearchStatus, type Settings } from "../api";
import { bytes, eta } from "../format";
import { num, t, tn } from "../i18n";

/** What the reading of the photos is doing, in a sentence. */
export function stateText(s: SearchStatus): string {
  const counts = { seen: num(s.seen), total: num(s.total) };
  switch (s.state) {
    case "downloading":
      return [
        t("search.downloading", { done: bytes(s.model - s.missing), size: bytes(s.model) }),
        s.left !== null && eta(s.left),
      ]
        .filter(Boolean)
        .join(" · ");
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

/** "Ricerca per descrizione" in the settings: on or off, how far the download of the model and the
 * reading of the photos are, and a way to delete all it keeps. */
export function SearchSettings(props: {
  settings: Settings;
  status: SearchStatus;
  onSettings: (settings: Settings) => void;
  notify: (text: string) => void;
}) {
  const { settings, status, notify } = props;
  const [asking, setAsking] = useState(false);
  /** Asks before the model is downloaded. */
  const [agreeing, setAgreeing] = useState(false);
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
  const downloading = status.state === "downloading";
  const stopped = status.state === "failed" || status.state === "noModel";
  // How far the bar is, for the model first and then for the photos.
  const [done, total] =
    downloading || status.state === "noModel"
      ? [status.model - status.missing, status.model]
      : [status.seen + status.without, status.total];
  const details = [
    status.without > 0 && tn("search.without", status.without),
    status.state === "reading" && status.slow && t("search.slow"),
    status.state === "failed" && status.error?.detail,
    status.state === "noModel" && status.error && errorText(status.error),
  ].filter(Boolean);
  return (
    <div className="search-set">
      <label className="check">
        <input
          type="checkbox"
          checked={settings.search || agreeing}
          disabled={removing}
          onChange={(e) => {
            const on = e.target.checked;
            const first = on && status.missing > 0;
            setAgreeing(first);
            setAsking(false);
            if (!first && on !== settings.search) apply(api.setSearch(on));
          }}
        />
        <span>
          {t("search.title")}
          <small>{t("search.hint")}</small>
        </span>
      </label>
      {agreeing && (
        <div className="search-run">
          <p>{t("search.agree", { size: bytes(status.missing) })}</p>
          <div className="actions-row end">
            <button className="ghost small" onClick={() => setAgreeing(false)}>
              {t("common.cancel")}
            </button>
            <button
              className="small"
              onClick={() => {
                setAgreeing(false);
                apply(api.setSearch(true));
              }}
            >
              {t("search.download")}
            </button>
          </div>
        </div>
      )}
      {on && (
        <div className="search-run">
          {total > 0 && (
            <div className={`bar ${status.state === "done" ? "full" : ""}`}>
              <div
                className={downloading || status.state === "reading" || status.state === "done" ? "" : "paused"}
                style={{ width: `${(100 * done) / total}%` }}
              />
            </div>
          )}
          <div className="set-row">
            <span role="status">{stateText(status)}</span>
            {downloading ? (
              <button className="secondary small" onClick={() => apply(api.setSearch(false))}>
                {t("common.cancel")}
              </button>
            ) : stopped ? (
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
        !downloading &&
        !agreeing &&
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
