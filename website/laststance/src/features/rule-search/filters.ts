import type { RuleRow } from "./rule-row";

export const FILTER_KEYS = [
  "parity",
  "fix",
  "types",
  "recommended",
  "deprecated",
  "plugin",
] as const;
export type FilterKey = (typeof FILTER_KEYS)[number];

/** Everything the URL of the search page holds. An empty list means the filter is off. */
export interface SearchState {
  query: string;
  filters: Record<FilterKey, string[]>;
}

/** Reads the value a filter compares. The same words appear in the URL. */
const FILTER_VALUE: Record<FilterKey, (row: RuleRow) => string> = {
  parity: (row) => row.parity.replaceAll(" ", "-"),
  fix: (row) => row.fix,
  types: (row) => (row.typeAware ? "yes" : "no"),
  recommended: (row) => (row.recommended ? "yes" : "no"),
  deprecated: (row) => (row.deprecated ? "yes" : "no"),
  plugin: (row) => row.plugin,
};

export const EMPTY_SEARCH: SearchState = {
  query: "",
  filters: { parity: [], fix: [], types: [], recommended: [], deprecated: [], plugin: [] },
};

/** Reads the state from a query string such as `?q=hook&plugin=react,vue`. */
export function parseSearch(search: string): SearchState {
  const params = new URLSearchParams(search);
  const filters = Object.fromEntries(
    FILTER_KEYS.map((key) => [
      key,
      [...new Set((params.get(key) ?? "").split(",").filter(Boolean))],
    ]),
  ) as SearchState["filters"];
  return { query: params.get("q") ?? "", filters };
}

/** Writes the state as a query string. It is empty when nothing is set, so the plain page keeps its plain URL. */
export function formatSearch({ query, filters }: SearchState): string {
  const params = new URLSearchParams();
  if (query.trim()) params.set("q", query.trim());
  for (const key of FILTER_KEYS) {
    if (filters[key].length > 0) params.set(key, filters[key].join(","));
  }
  const text = params.toString().replaceAll("%2C", ",");
  return text && `?${text}`;
}

const passes = (row: RuleRow, filters: SearchState["filters"], skip?: FilterKey) =>
  FILTER_KEYS.every(
    (key) =>
      key === skip || filters[key].length === 0 || filters[key].includes(FILTER_VALUE[key](row)),
  );

export const filterRules = (rows: RuleRow[], filters: SearchState["filters"]) =>
  rows.filter((row) => passes(row, filters));

/**
 * Counts what each filter value would show together with the query and all other filters.
 *
 * Values of the same filter add up, so a filter ignores its own selection here.
 *
 * @param found - Rows that match the query, before filters.
 */
export function countFilterValues(found: RuleRow[], filters: SearchState["filters"]) {
  const counts = Object.fromEntries(
    FILTER_KEYS.map((key) => [key, new Map<string, number>()]),
  ) as Record<FilterKey, Map<string, number>>;
  for (const key of FILTER_KEYS) {
    for (const row of found) {
      if (!passes(row, filters, key)) continue;
      const value = FILTER_VALUE[key](row);
      counts[key].set(value, (counts[key].get(value) ?? 0) + 1);
    }
  }
  return counts;
}

export const activeFilterCount = (filters: SearchState["filters"]) =>
  FILTER_KEYS.reduce((sum, key) => sum + filters[key].length, 0);
