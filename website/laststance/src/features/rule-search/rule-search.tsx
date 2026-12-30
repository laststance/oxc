"use client";

import { ListFilter, Search, X } from "lucide-react";
import {
  type KeyboardEvent,
  Suspense,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useSyncExternalStore,
} from "react";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetClose,
  SheetContent,
  SheetFooter,
  SheetHeader,
  SheetTitle,
  SheetTrigger,
} from "@/components/ui/sheet";
import { BASE_PATH } from "@/site";
import {
  activeFilterCount,
  countFilterValues,
  EMPTY_SEARCH,
  type FilterKey,
  filterRules,
} from "./filters";
import { NoResults } from "./no-results";
import { type PluginOption, RuleFilters } from "./rule-filters";
import { RuleList } from "./rule-list";
import type { RuleRow } from "./rule-row";
import { queryWords, searchRules } from "./search";
import { UrlReader, useSearchState } from "./use-search-state";

const subscribeToNothing = () => () => {};

/** The static HTML holds the first screens only. The rest of the list follows right after load. */
const ROWS_IN_HTML = 40;

/**
 * The rule search: a text box, filters with live counts, and the list.
 *
 * The home page renders it with every rule. `/` focuses the box from anywhere on the page. Arrow
 * keys move between the box and the rows, and Enter in the box opens the first row.
 */
export function RuleSearch({ rows, plugins }: { rows: RuleRow[]; plugins: PluginOption[] }) {
  const { state, setState, readUrl, flushUrl } = useSearchState();
  const isHydrated = useSyncExternalStore(
    subscribeToNothing,
    () => true,
    () => false,
  );
  const input = useRef<HTMLInputElement>(null);
  const results = useRef<HTMLDivElement>(null);

  // The box stays instant, the list may lag one frame behind
  const listed = useDeferredValue(state);
  const { query, filters } = listed;
  const found = useMemo(() => searchRules(rows, query), [rows, query]);
  const visible = useMemo(() => filterRules(found, filters), [found, filters]);
  const counts = useMemo(() => countFilterValues(found, filters), [found, filters]);
  const words = useMemo(() => queryWords(query), [query]);
  const active = activeFilterCount(filters);

  const toggle = (key: FilterKey, value: string) =>
    setState((previous) => {
      const current = previous.filters[key];
      const next = current.includes(value)
        ? current.filter((other) => other !== value)
        : [...current, value];
      return { ...previous, filters: { ...previous.filters, [key]: next } };
    });
  const clearFilters = () =>
    setState((previous) => ({ ...previous, filters: EMPTY_SEARCH.filters }));
  const setQuery = (text: string) => setState((previous) => ({ ...previous, query: text }));

  // A row of an outdated list is about to go, so the focus waits for the new list
  const isOutdated = listed !== state;
  const wantsFirstRow = useRef(false);
  useEffect(() => {
    if (isOutdated || !wantsFirstRow.current) return;
    wantsFirstRow.current = false;
    results.current?.querySelector<HTMLAnchorElement>("[data-rule-link]")?.focus();
  }, [isOutdated]);

  const links = () => [
    ...(results.current?.querySelectorAll<HTMLAnchorElement>("[data-rule-link]") ?? []),
  ];

  const onKeyDown = (event: KeyboardEvent) => {
    // Leave browser shortcuts and text input methods alone
    if (event.metaKey || event.ctrlKey || event.altKey || event.nativeEvent.isComposing) return;
    const all = links();
    const inBox = event.target === input.current;
    const index = all.indexOf(event.target as HTMLAnchorElement);
    if (!inBox && index < 0) return;

    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (isOutdated) wantsFirstRow.current = true;
      else all[Math.min(index + 1, all.length - 1)]?.focus();
    } else if (event.key === "ArrowUp" && !inBox) {
      event.preventDefault();
      // Above the first row is the box
      if (index === 0) input.current?.focus();
      else all[index - 1]?.focus();
    } else if (event.key === "Enter" && inBox) {
      event.preventDefault();
      // The list may lag behind fast typing, so Enter looks the first rule up again
      const [first] = filterRules(searchRules(rows, state.query), state.filters);
      if (!first) return;
      flushUrl();
      window.location.assign(`${BASE_PATH}${first.path}`);
    } else if (event.key === "Escape") {
      event.preventDefault();
      if (inBox) setQuery("");
      else input.current?.focus();
    } else if (!inBox && (event.key === "Home" || event.key === "End")) {
      event.preventDefault();
      all.at(event.key === "Home" ? 0 : -1)?.focus();
    }
  };

  const filterPanel = (
    <RuleFilters plugins={plugins} counts={counts} filters={state.filters} onToggle={toggle} />
  );
  const summary = `${visible.length.toLocaleString("en")} ${visible.length === 1 ? "rule" : "rules"}`;

  return (
    <div
      onKeyDown={onKeyDown}
      className="mx-auto grid max-w-[100rem] gap-x-8 px-4 sm:px-6 lg:grid-cols-[15rem_minmax(0,1fr)]"
    >
      <Suspense>
        <UrlReader onRead={readUrl} />
      </Suspense>

      <aside
        aria-label="Filters"
        className="sticky top-0 hidden max-h-dvh self-start overflow-y-auto overscroll-contain py-6 pr-3 pl-2 lg:-ml-2 lg:block"
      >
        {filterPanel}
      </aside>

      <div className="min-w-0">
        <div className="sticky top-0 z-10 -mx-4 bg-background px-4 pt-4 pb-3 sm:-mx-6 sm:px-6 lg:mx-0 lg:px-0 lg:pt-6">
          <search className="flex gap-2">
            <div className="relative min-w-0 flex-1">
              <Search
                aria-hidden
                className="pointer-events-none absolute top-1/2 left-3.5 size-5 -translate-y-1/2 text-muted-foreground"
              />
              <input
                ref={input}
                data-search-input
                type="search"
                aria-label="Search rules"
                aria-describedby="search-keys"
                placeholder="Name, plugin or what it does"
                autoComplete="off"
                autoCorrect="off"
                autoCapitalize="off"
                spellCheck={false}
                enterKeyHint="search"
                value={state.query}
                onChange={(event) => setQuery(event.target.value)}
                className="h-13 w-full rounded-lg border border-input bg-background pr-3 pl-11 text-base sm:pr-12 sm:text-lg placeholder:text-muted-foreground focus-visible:border-ring focus-visible:outline-offset-0 [&::-webkit-search-cancel-button]:hidden"
              />
              {state.query ? (
                <Button
                  variant="ghost"
                  size="icon-lg"
                  className="absolute top-1/2 right-2 -translate-y-1/2"
                  aria-label="Clear search"
                  onClick={() => {
                    setQuery("");
                    input.current?.focus();
                  }}
                >
                  <X />
                </Button>
              ) : (
                <kbd
                  aria-hidden
                  className="absolute top-1/2 right-4 hidden -translate-y-1/2 rounded-sm border px-2 font-mono text-sm text-muted-foreground lg:block"
                >
                  /
                </kbd>
              )}
            </div>
            <Sheet>
              <SheetTrigger
                render={<Button variant="outline" className="h-13 px-4 text-base lg:hidden" />}
              >
                <ListFilter />
                <span className="max-sm:sr-only">Filters</span>
                {active > 0 && <span className="tabular-nums">{active}</span>}
              </SheetTrigger>
              <SheetContent side="right" className="gap-0 data-[side=right]:w-80">
                <SheetHeader className="border-b">
                  <SheetTitle className="text-lg font-semibold">Filters</SheetTitle>
                </SheetHeader>
                <div className="flex-1 overflow-y-auto overscroll-contain px-6 py-4">
                  {filterPanel}
                </div>
                <SheetFooter className="flex-row border-t">
                  <Button
                    variant="outline"
                    className="h-11 flex-1 text-base"
                    disabled={active === 0}
                    onClick={clearFilters}
                  >
                    Clear
                  </Button>
                  <SheetClose render={<Button className="h-11 flex-1 text-base" />}>
                    Show {summary}
                  </SheetClose>
                </SheetFooter>
              </SheetContent>
            </Sheet>
          </search>

          <div className="mt-2.5 flex min-h-8 items-center gap-x-4 text-[0.9375rem]">
            <p role="status" className="font-semibold tabular-nums">
              {summary}
            </p>
            {active > 0 && (
              <Button variant="link" className="h-8 px-0 text-[0.9375rem]" onClick={clearFilters}>
                Clear {active === 1 ? "filter" : `${active} filters`}
              </Button>
            )}
            <p id="search-keys" className="ml-auto text-sm text-muted-foreground max-lg:sr-only">
              Arrow keys move, Enter opens, / goes to the search
            </p>
          </div>
        </div>

        {/* A click can come before the URL has the newest state, and Back would then show an older list */}
        <div ref={results} onClick={flushUrl} className="pb-16">
          {visible.length > 0 ? (
            <RuleList rows={isHydrated ? visible : visible.slice(0, ROWS_IN_HTML)} words={words} />
          ) : (
            <NoResults
              query={query}
              rows={rows}
              foundWithoutFilters={found.length}
              onClearFilters={clearFilters}
            />
          )}
        </div>
      </div>
    </div>
  );
}
