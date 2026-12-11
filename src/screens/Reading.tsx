import type { SessionInfo, UiError } from "../api";
import { num, t, type Key } from "../i18n";
import { HenReading, HenRuffled } from "../hen";
import { ErrorBox } from "../ui";

/** What the listing told so far. */
export interface Listing {
  found: number;
  /** Camera, screenshots, WhatsApp, other. */
  byOrigin: number[];
  /** Inside a big phone folder: details read of the files there. */
  folderDone: number;
  folderTotal: number;
  /** Set once the files are listed and the archive is being checked. */
  archiveChecked: number | null;
  error: UiError | null;
}

const PLACES: [Key, number][] = [
  ["reading.camera", 0],
  ["reading.screenshots", 1],
  ["reading.whatsapp", 2],
  ["reading.other", 3],
];

interface Props {
  session: SessionInfo;
  listing: Listing;
  whatsapp: boolean;
  onCancel: () => void;
}

export function ReadingScreen({ session, listing, whatsapp, onCancel }: Props) {
  const phone = session.kind === "phone";
  const listed = listing.archiveChecked !== null;
  const inFolder = !listed && listing.folderTotal > 0 && listing.folderDone < listing.folderTotal;
  // The phone shows where it looks even before anything is found there.
  const places = PLACES.filter(
    ([, i]) => listing.byOrigin[i] > 0 || (phone && (i < 2 || (i === 2 && whatsapp))),
  );

  if (listing.error) {
    return (
      <div className="center reading">
        <HenRuffled />
        <ErrorBox error={listing.error} title={t("reading.failed")} />
        <button className="secondary" onClick={onCancel}>
          {t("common.back")}
        </button>
      </div>
    );
  }

  return (
    <div className="center reading">
      <HenReading />
      <h1>{phone ? t("reading.phone") : t("reading.folder")}</h1>
      <div className="count">
        <span>{num(listing.found)}</span>
        <small>{t("reading.found")}</small>
      </div>
      {places.length > 0 && (
        <ul className="places">
          {places.map(([key, i]) => {
            const n = listing.byOrigin[i];
            return (
              <li key={key}>
                <span>{t(key)}</span>
                <span className={`pc ${listed ? "ok" : "muted"}`}>
                  {listed ? `✓ ${num(n)}` : n > 0 ? `${num(n)}…` : t("reading.waiting")}
                </span>
              </li>
            );
          })}
        </ul>
      )}
      {!listed && (phone || inFolder) && (
        // The line keeps its place while the phone goes from folder to folder, so that the
        // screen does not jump each time it comes and goes.
        <p className="note" style={{ visibility: inFolder ? "visible" : "hidden" }}>
          {t("reading.phoneList", { done: num(listing.folderDone), total: num(listing.folderTotal) })}
        </p>
      )}
      {listed && (
        <p className="note">
          {listing.archiveChecked ? t("reading.archiveCount", { n: num(listing.archiveChecked) }) : t("reading.archive")}
        </p>
      )}
      {phone && !listed && <p className="note">{t("reading.note")}</p>}
      <button className="secondary" onClick={onCancel}>
        {t("common.cancel")}
      </button>
    </div>
  );
}
