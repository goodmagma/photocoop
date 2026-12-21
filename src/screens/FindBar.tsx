import { Pause, Search, X } from "lucide-react";
import type { SearchStatus } from "../api";
import type { Find } from "../find";
import { t, tn } from "../i18n";
import { stateText } from "./SearchSettings";

/** The box to look for photos by a description: the search starts while one writes, or with Enter. */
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
          onChange={(e) => find.write(e.target.value)}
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
      <Analysed status={find.status} />
    </form>
  );
}

/** How many photos cannot be found yet, or that all can. More of it when pointed at. */
function Analysed({ status }: { status: SearchStatus }) {
  const left = status.total - status.seen - status.without;
  const about = stateText(status);
  const done = status.state === "done";
  const stopped = ["paused", "busy", "battery"].includes(status.state);
  // Those without a picture are done with, too: when nothing is left it is full.
  const part = done ? 1 : status.total > 0 ? (status.seen + status.without) / status.total : 0;
  return (
    <span className="analysed" title={about}>
      <span className={`gauge ${done ? "full" : status.state === "reading" ? "" : "still"}`} aria-hidden="true">
        {part > 0 && <span style={{ width: `${part * 100}%` }} />}
      </span>
      {stopped && <Pause size={14} />}
      <span>{(status.state === "reading" || stopped) && left > 0 ? tn("find.left", left) : about}</span>
    </span>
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
