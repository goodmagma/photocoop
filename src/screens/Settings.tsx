import { useEffect, useState } from "react";
import { Monitor, Moon, Sun } from "lucide-react";
import { api, errorText, type SearchStatus, type Settings } from "../api";
import { bytes } from "../format";
import { t, type Key, type Lang } from "../i18n";
import { applyTheme, type Theme } from "../theme";
import { Dialog } from "../ui";
import { SearchSettings } from "./SearchSettings";

/** The languages besides "auto", each named in its own language. Mirrors `LANGUAGES` in
 * src-tauri/src/lib.rs. */
const LANGUAGES: { value: Lang; label: string }[] = [
  { value: "de", label: "Deutsch" },
  { value: "en", label: "English" },
  { value: "es", label: "Español" },
  { value: "fr", label: "Français" },
  { value: "it", label: "Italiano" },
  { value: "pt", label: "Português" },
];

const THEMES: { value: Theme; label: Key; icon: typeof Sun }[] = [
  { value: "auto", label: "settings.themeAuto", icon: Monitor },
  { value: "light", label: "settings.themeLight", icon: Sun },
  { value: "dark", label: "settings.themeDark", icon: Moon },
];

/** "Impostazioni": language, light or dark look, the map, the automatic updates, the search by
 * description and the cache. */
export function SettingsDialog(props: {
  settings: Settings;
  onSettings: (settings: Settings) => void;
  onMap: (on: boolean) => void;
  onUpdates: (on: boolean) => void;
  /** How far the reading for the search is; null until known. */
  search: SearchStatus | null;
  /** A copy or a deletion is running: the page cannot reload for another language now. */
  busy: boolean;
  notify: (text: string) => void;
  onClose: () => void;
}) {
  const { settings, notify } = props;
  /** The bytes of the cache, once measured. */
  const [cache, setCache] = useState<number | null>(null);
  const [clearing, setClearing] = useState(false);

  useEffect(() => {
    api.cacheSize().then(setCache, () => {});
  }, []);

  const setLanguage = (language: string) =>
    api.setLanguage(language).then(
      () => window.location.reload(),
      (e) => notify(errorText(e)),
    );

  const setTheme = (theme: Theme) => {
    applyTheme(theme);
    api.setTheme(theme).then(props.onSettings, (e) => {
      applyTheme(settings.theme);
      notify(errorText(e));
    });
  };

  const clearCache = () => {
    setClearing(true);
    api
      .clearCache()
      .then(
        (freed) => notify(t("settings.cacheCleared", { size: bytes(freed) })),
        (e) => notify(errorText(e)),
      )
      .then(() => api.cacheSize())
      .then(setCache, () => {})
      .finally(() => setClearing(false));
  };

  return (
    <Dialog onClose={props.onClose}>
      <div className="settings">
        <h2>{t("settings.title")}</h2>
        <div className="set-row">
          <label htmlFor="set-language">{t("settings.language")}</label>
          <select
            id="set-language"
            className="field"
            value={settings.language}
            disabled={props.busy}
            onChange={(e) => setLanguage(e.target.value)}
          >
            <option value="auto">{t("settings.languageAuto")}</option>
            {LANGUAGES.map((l) => (
              <option key={l.value} value={l.value}>
                {l.label}
              </option>
            ))}
          </select>
        </div>
        {props.busy && <p className="set-hint">{t("settings.languageBusy")}</p>}
        <div className="set-row">
          <span id="set-theme">{t("settings.theme")}</span>
          <div className="seg" role="radiogroup" aria-labelledby="set-theme">
            {THEMES.map(({ value, label, icon: Icon }) => (
              <button
                key={value}
                role="radio"
                aria-checked={settings.theme === value}
                className={settings.theme === value ? "on" : ""}
                onClick={() => setTheme(value)}
              >
                <Icon size={15} />
                {t(label)}
              </button>
            ))}
          </div>
        </div>
        <p className="set-hint">{t("settings.themeHint")}</p>
        <label className="check">
          <input type="checkbox" checked={settings.map === true} onChange={(e) => props.onMap(e.target.checked)} />
          <span>
            {t("settings.map")}
            <small>{t("settings.mapHint")}</small>
          </span>
        </label>
        <label className="check">
          <input type="checkbox" checked={settings.updates} onChange={(e) => props.onUpdates(e.target.checked)} />
          <span>
            {t("about.updates")}
            <small>{t("about.updatesHint")}</small>
          </span>
        </label>
        {props.search && props.search.state !== "unsupported" && (
          <SearchSettings settings={settings} status={props.search} onSettings={props.onSettings} notify={notify} />
        )}
        <div className="set-row">
          <span>{t("settings.cache")}</span>
          <button className="secondary small" disabled={clearing || !cache} onClick={clearCache}>
            {t("settings.cacheClear")}
          </button>
        </div>
        <p className="set-hint">
          {t("settings.cacheSize", { size: cache === null ? "…" : bytes(cache) })} {t("settings.cacheHint")}
        </p>
        <div className="actions-row end">
          <button className="ghost" onClick={props.onClose}>
            {t("common.close")}
          </button>
        </div>
      </div>
    </Dialog>
  );
}
