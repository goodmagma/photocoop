/** Where the files shown were taken. From a phone or a folder it is read now, while one looks. */
import { useCallback, useEffect, useRef, useState } from "react";
import { api, onEngine, type Item, type Place, type SessionInfo, type UiError } from "./api";

/** While the places are read, those found are shown this often, in milliseconds. */
const REFRESH_EVERY = 1000;

export interface Places {
  /** By file; null until the first answer. */
  known: Map<number, Place> | null;
  /** Files whose place is not known yet. */
  unread: Set<number>;
  reading: boolean;
  /** How far the reading is, when there is something to read. */
  progress: { done: number; total: number } | null;
  /** Why the reading stopped before its end. */
  error: UiError | null;
  retry: () => void;
}

const NONE = new Set<number>();

/** The places of the files of `session`, asked for only when `wanted`. */
export function usePlaces({ session, kind }: SessionInfo, items: Item[], wanted: boolean): Places {
  const [found, setFound] = useState<{ known: Map<number, Place>; unread: Set<number> } | null>(null);
  const [reading, setReading] = useState(false);
  const [progress, setProgress] = useState<Places["progress"]>(null);
  const [error, setError] = useState<UiError | null>(null);
  const [attempt, setAttempt] = useState(0);

  // An answer that comes after a newer one is dropped.
  const asked = useRef(0);
  const shown = useRef(0);
  const load = useCallback(() => {
    const request = ++asked.current;
    api.places(session).then(
      ({ places, unread }) => {
        if (request < shown.current) return;
        shown.current = request;
        setFound({ known: new Map(places.map((p) => [p.id, p])), unread: new Set(unread) });
      },
      () => setFound((f) => f ?? { known: new Map(), unread: NONE }),
    );
  }, [session]);

  useEffect(() => {
    if (wanted) load();
  }, [wanted, load, items]);

  useEffect(() => {
    if (!wanted || kind === "archive") return;
    let gone = false;
    let unlisten: (() => void) | undefined;
    let timer: number | undefined;
    const end = (error: UiError | null) => {
      window.clearTimeout(timer);
      timer = undefined;
      setReading(false);
      setProgress(null);
      setError(error);
      load();
    };
    setReading(true);
    setError(null);
    onEngine((e) => {
      if (gone) return;
      if (e.type === "placesProgress" && e.session === session) {
        setProgress({ done: e.done, total: e.total });
        timer ??= window.setTimeout(() => {
          timer = undefined;
          load();
        }, REFRESH_EVERY);
      } else if (e.type === "placesDone" && e.session === session) {
        end(e.error);
      }
    }).then((stop) => {
      if (gone) return stop();
      unlisten = stop;
      // Only now, or its first events would be lost.
      api.readPlaces(session).catch((e) => !gone && end(e as UiError));
    });
    return () => {
      gone = true;
      unlisten?.();
      window.clearTimeout(timer);
    };
  }, [wanted, session, kind, attempt, load]);

  const retry = useCallback(() => setAttempt((n) => n + 1), []);
  return { known: found?.known ?? null, unread: found?.unread ?? NONE, reading, progress, error, retry };
}
