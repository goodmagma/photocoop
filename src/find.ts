/** Looking for photos of the archive by a description. */
import { useCallback, useEffect, useRef, useState } from "react";
import { api, errorText, type Found, type SearchStatus } from "./api";

export interface Find {
  /** What is written in the box. */
  text: string;
  setText: (text: string) => void;
  /** What the last search found, shown in place of all the photos. */
  result: (Found & { text: string }) | null;
  busy: boolean;
  /** Looks for what is written. */
  run: () => void;
  /** Back to all the photos. */
  close: () => void;
  /** Nothing stands out: the nearest photos are shown all the same. */
  nearest: boolean;
  showNearest: () => void;
  /** Photos that are still to be analysed, and so cannot be found. */
  left: number;
  /** Where the results were scrolled to. */
  scrolled: { current: number };
}

/** Without these there is nothing to look in. */
const NOT_READY: SearchStatus["state"][] = ["unsupported", "off", "downloading", "noModel"];

/** The search in the gallery `session`; null while it is off or its model is not there. */
export function useFind(
  session: number | null,
  status: SearchStatus | null,
  notify: (text: string) => void,
): Find | null {
  const [text, setText] = useState("");
  const [result, setResult] = useState<Find["result"]>(null);
  const [busy, setBusy] = useState(false);
  const [nearest, setNearest] = useState(false);
  const scrolled = useRef(0);
  /** Counts the searches: the answer to an old one is not shown. */
  const last = useRef(0);
  const ready = session !== null && status !== null && !NOT_READY.includes(status.state);

  const close = useCallback(() => {
    last.current++;
    setText("");
    setResult(null);
    setBusy(false);
  }, []);
  // Another archive, or the search was turned off.
  useEffect(() => close, [session, ready, close]);

  if (!ready) return null;
  const run = () => {
    const words = text.trim();
    if (!words) return close();
    const search = ++last.current;
    setBusy(true);
    api
      .find(session, words)
      .then(
        (found) => {
          if (search !== last.current) return;
          scrolled.current = 0;
          setNearest(false);
          setResult({ ...found, text: words });
        },
        (e) => search === last.current && notify(errorText(e)),
      )
      .finally(() => search === last.current && setBusy(false));
  };
  return {
    text,
    setText,
    result,
    busy,
    run,
    close,
    nearest,
    showNearest: () => setNearest(true),
    left: Math.max(0, status.total - status.seen - status.without),
    scrolled,
  };
}
