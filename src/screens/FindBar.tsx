import { Search, X } from "lucide-react";
import type { Find } from "../find";
import { t, tn } from "../i18n";

/** The box to look for photos by a description. */
export function FindBar({ find }: { find: Find }) {
  return (
    <form
      className="findbar"
      role="search"
      onSubmit={(e) => {
        e.preventDefault();
        find.run();
      }}
    >
      <div className="find-box">
        {find.busy ? <span className="spinner small" /> : <Search size={16} />}
        <input
          value={find.text}
          maxLength={300}
          placeholder={t("find.placeholder")}
          aria-label={t("search.title")}
          onChange={(e) => find.setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") find.close();
          }}
        />
        {(find.text || find.result) && (
          <button
            type="button"
            className="ghost icon"
            title={t("find.clear")}
            aria-label={t("find.clear")}
            onClick={find.close}
          >
            <X size={15} />
          </button>
        )}
      </div>
      <button type="submit" className="secondary small" disabled={!find.text.trim()}>
        {t("find.go")}
      </button>
      {find.result && find.left > 0 && (
        <span className="muted">{tn("find.left", find.left)}</span>
      )}
    </form>
  );
}

/** In place of the photos, when none is close enough to the description. */
export function NothingFound({ find, filtered }: { find: Find; filtered: boolean }) {
  const { result } = find;
  if (!result) return null;
  if (result.ids.length === 0) {
    return (
      <div className="empty-state">
        <h1>{t("find.nothingYet")}</h1>
        <p className="lead">{t("find.nothingYetLead")}</p>
      </div>
    );
  }
  return (
    <div className="empty-state">
      <h1>{filtered ? t("grid.empty") : t("find.none", { text: result.text })}</h1>
      {!filtered && <p className="lead">{t("find.noneLead")}</p>}
      {!find.nearest && (
        <button className="secondary" onClick={find.showNearest}>
          {t("find.showNearest")}
        </button>
      )}
    </div>
  );
}
