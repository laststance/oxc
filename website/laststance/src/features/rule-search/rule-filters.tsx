"use client";

import { useId } from "react";
import { Checkbox } from "@/components/ui/checkbox";
import type { countFilterValues, FilterKey, SearchState } from "./filters";

interface FilterGroup {
  key: FilterKey;
  label: string;
  options: { value: string; label: string }[];
  /** Puts both values on one line, for filters that only say yes or no. */
  inline?: boolean;
}

const YES_NO = [
  { value: "yes", label: "Yes" },
  { value: "no", label: "No" },
];

const GROUPS: FilterGroup[] = [
  {
    key: "parity",
    label: "Compared with ESLint",
    options: [
      { value: "equal", label: "Equal" },
      { value: "upstream-behavior-only", label: "Upstream behavior only" },
      { value: "not-supported", label: "Not supported" },
    ],
  },
  {
    key: "fix",
    label: "Fixable",
    options: [
      { value: "fix", label: "Fix" },
      { value: "suggestion", label: "Suggestion" },
      { value: "none", label: "No" },
    ],
  },
  { key: "types", label: "Type-aware", options: YES_NO, inline: true },
  { key: "recommended", label: "Recommended", options: YES_NO, inline: true },
  { key: "deprecated", label: "Deprecated", options: YES_NO, inline: true },
];

export interface PluginOption {
  value: string;
  label: string;
}

/**
 * All filters with a live count per value.
 *
 * `RuleSearch` renders it twice: beside the list on wide screens, and in a sheet on phones.
 *
 * @param plugins - Plugins in the data, because workers add new ones all the time.
 * @param onToggle - Runs when a value is switched on or off.
 */
export function RuleFilters({
  plugins,
  counts,
  filters,
  onToggle,
}: {
  plugins: PluginOption[];
  counts: ReturnType<typeof countFilterValues>;
  filters: SearchState["filters"];
  onToggle: (key: FilterKey, value: string) => void;
}) {
  const id = useId();
  return (
    <div className="space-y-4">
      {[...GROUPS, { key: "plugin", label: "Plugin", options: plugins } as FilterGroup].map(
        (group) => (
          <div
            key={group.key}
            role="group"
            aria-labelledby={`${id}-${group.key}`}
            className={group.inline ? "grid grid-cols-2 gap-x-6" : ""}
          >
            <h2 id={`${id}-${group.key}`} className="col-span-full mb-0.5 text-sm font-semibold">
              {group.label}
            </h2>
            {group.options.map((option) => (
              <FilterValue
                key={option.value}
                label={option.label}
                count={counts[group.key].get(option.value) ?? 0}
                checked={filters[group.key].includes(option.value)}
                onToggle={() => onToggle(group.key, option.value)}
              />
            ))}
          </div>
        ),
      )}
    </div>
  );
}

function FilterValue({
  label,
  count,
  checked,
  onToggle,
}: {
  label: string;
  count: number;
  checked: boolean;
  onToggle: () => void;
}) {
  // A value that would show nothing stays clickable, so a selected one can always be cleared
  const isEmpty = count === 0 && !checked;
  return (
    <label
      className={`-mx-2 flex min-h-8 items-center gap-2 rounded-sm px-2 text-[0.9375rem] hover:bg-band max-lg:min-h-11 ${isEmpty ? "text-muted-foreground" : ""}`}
    >
      <Checkbox checked={checked} onCheckedChange={onToggle} />
      <span className="min-w-0 wrap-anywhere">{label}</span>
      <span className="ml-auto text-sm text-muted-foreground tabular-nums">
        {count.toLocaleString("en")}
      </span>
    </label>
  );
}
