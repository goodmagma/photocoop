/** Looking for photos of the archive by a description. */
import { useCallback, useEffect, useRef, useState } from "react";
import { api, errorText, type Found, type SearchStatus } from "./api";

export interface Find {
  /** What is written in the box. */
  text: string;
  /** Writes in the box: the search starts by itself after a pause. */
  write: (text: string) => void;
  /** What the last search found, shown in place of all the photos. */
  result: (Found & { text: string }) | null;
  busy: boolean;
  /** Looks for what is written, without waiting for a pause. */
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

/** The search starts this long after the last key, in milliseconds. */
const PAUSE = 500;
/** Fewer letters say too little: they are looked for with Enter only. */
const SHORTEST = 3;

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
  /** What the last search looks for, so that the same words are not looked for again. */
  const asked = useRef("");
  const timer = useRef<number>(undefined);
  const ready = session !== null && status !== null && !NOT_READY.includes(status.state);

  const close = useCallback(() => {
    last.current++;
    asked.current = "";
    clearTimeout(timer.current);
    setText("");
    setResult(null);
    setBusy(false);
  }, []);
  // Another archive, or the search was turned off.
  useEffect(() => close, [session, ready, close]);

  if (!ready) return null;
  const look = (words: string) => {
    clearTimeout(timer.current);
    const search = ++last.current;
    asked.current = words;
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
        (e) => {
          if (search !== last.current) return;
          asked.current = "";
          notify(errorText(e));
        },
      )
      .finally(() => search === last.current && setBusy(false));
  };
  const write = (text: string) => {
    const words = text.trim();
    if (!words) return close();
    setText(text);
    clearTimeout(timer.current);
    if (words.length < SHORTEST || words === asked.current) return;
    timer.current = window.setTimeout(() => look(words), PAUSE);
  };
  return {
    text,
    write,
    result,
    busy,
    run: () => (text.trim() ? look(text.trim()) : close()),
    close,
    nearest,
    showNearest: () => setNearest(true),
    left: Math.max(0, status.total - status.seen - status.without),
    scrolled,
  };
}
