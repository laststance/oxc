"use client";

import { useSearchParams } from "next/navigation";
import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import { EMPTY_SEARCH, formatSearch, parseSearch } from "./filters";

/** Browsers refuse more than about 100 URL updates in 30 seconds, and fast typing gets there. */
const URL_DELAY = 200;

/**
 * Keeps the search state in the URL, so a reload or a shared link shows the same list.
 *
 * React state is the source while someone types. The URL follows shortly after. `RuleSearch`
 * renders `UrlReader`, which reports every URL change that came from somewhere else, for example
 * the first load or a click on "Rules" in the header.
 */
export function useSearchState() {
  const [state, setState] = useState(EMPTY_SEARCH);
  const urlText = useRef<string | null>(null);

  /** Writes the URL now. `RuleSearch` calls it before it leaves the page, so Back finds the same list. */
  const flushUrl = () => {
    const text = formatSearch(state);
    // Before the first read, the URL knows more than this component
    if (urlText.current === null || text === urlText.current) return;
    urlText.current = text;
    window.history.replaceState(null, "", `${window.location.pathname}${text}`);
  };

  const writeUrl = useEffectEvent(flushUrl);
  useEffect(() => {
    const timer = setTimeout(() => writeUrl(), URL_DELAY);
    return () => clearTimeout(timer);
  }, [state]);

  const readUrl = (search: string) => {
    const next = parseSearch(search);
    const text = formatSearch(next);
    // This is the update that the effect above just wrote
    if (text === urlText.current) return;
    urlText.current = text;
    setState(next);
  };

  return { state, setState, readUrl, flushUrl };
}

/** Reports the query string. It needs its own `Suspense`, or the whole page would lose its static HTML. */
export function UrlReader({ onRead }: { onRead: (search: string) => void }) {
  const search = useSearchParams().toString();
  const report = useEffectEvent(onRead);

  useLayoutEffect(() => {
    report(search);
    delete document.documentElement.dataset.restoring;
  }, [search]);
  return null;
}
