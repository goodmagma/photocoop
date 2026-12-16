import type { ListingStep, SessionInfo, UiError } from "../api";
import { num, t, type Key } from "../i18n";
import { HenReading, HenRuffled } from "../hen";
import { ErrorBox } from "../ui";

/** What the listing told so far. */
export interface Listing {
  found: number;
  /** Camera, screenshots, WhatsApp, other. */
  byOrigin: number[];
  /** The folder of the phone being read. */
  step: ListingStep | null;
  /** Nothing is left to read. */
  listed: boolean;
  /** The check of the archive, when there is one; `total` is not known until it is counted. */
  archive: { checked: number; total: number | null } | null;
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

/** A step with its bar. `part`: from 0 to 1, or null while it is not known how much there is. */
function Step({ name, state, part, done }: { name: string; state: string; part: number | null; done: boolean }) {
  return (
    <li>
      <div className="place">
        <span>{name}</span>
        <span className={`pc ${done ? "ok" : "muted"}`}>{state}</span>
      </div>
      <div
        className={`bar ${done ? "full" : ""} ${part === null ? "moving" : ""}`}
        role="progressbar"
        aria-label={name}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={part === null ? undefined : Math.round(part * 100)}
      >
        <div style={part === null ? undefined : { width: `${part * 100}%` }} />
      </div>
    </li>
  );
}

/** The files of the phone from one place: waiting, being read folder by folder, or done. */
function PhoneStep({ name, place, listing }: { name: string; place: number; listing: Listing }) {
  const { step, listed } = listing;
  if (listed || (step && step.place > place)) {
    return <Step name={name} state={`✓ ${num(listing.byOrigin[place])}`} part={1} done />;
  }
  if (!step || step.place < place) {
    return <Step name={name} state={t("reading.waiting")} part={0} done={false} />;
  }
  if (step.total === 0) {
    return <Step name={name} state={t("reading.counting")} part={null} done={false} />;
  }
  const files = { done: num(step.done), total: num(step.total) };
  return (
    <Step
      // Each folder has its own bar: it must not run back to the start.
      key={step.folder}
      name={name}
      state={step.folder > 1 ? t("reading.folderFiles", { ...files, n: step.folder }) : t("reading.files", files)}
      part={step.done / step.total}
      done={false}
    />
  );
}

export function ArchiveStep({ checked, total }: { checked: number; total: number | null }) {
  const name = t("reading.archive");
  if (total === null) return <Step name={name} state={t("reading.counting")} part={null} done={false} />;
  if (checked >= total) return <Step name={name} state={`✓ ${num(total)}`} part={1} done />;
  return (
    <Step
      name={name}
      state={t("reading.files", { done: num(checked), total: num(total) })}
      part={checked / total}
      done={false}
    />
  );
}

export function ReadingScreen({ session, listing, whatsapp, onCancel }: Props) {
  const phone = session.kind === "phone";
  const { listed } = listing;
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
      <ul className="places">
        {places.map(([key, i]) =>
          phone ? (
            <PhoneStep key={key} name={t(key)} place={i} listing={listing} />
          ) : (
            // How many files a folder of the computer has is known only at the end.
            <Step
              key={key}
              name={t(key)}
              state={`${listed ? "✓ " : ""}${num(listing.byOrigin[i])}`}
              part={listed ? 1 : null}
              done={listed}
            />
          ),
        )}
        {listing.archive && <ArchiveStep {...listing.archive} />}
      </ul>
      {phone && (
        // It keeps its place when it is not needed any more: the button below must not move.
        <p className="note" style={{ visibility: listed ? "hidden" : "visible" }}>
          {t("reading.note")}
        </p>
      )}
      <button className="secondary" onClick={onCancel}>
        {t("common.cancel")}
      </button>
    </div>
  );
}
