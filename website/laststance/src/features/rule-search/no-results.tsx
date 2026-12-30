"use client";

import { Button } from "@/components/ui/button";
import { BASE_PATH, SOURCE_URL } from "@/site";
import type { RuleRow } from "./rule-row";
import { similarRules } from "./search";

/**
 * Says why the list is empty and offers the next step.
 *
 * `RuleSearch` shows it when nothing matches. Filters are the usual reason, so they come first.
 * Without filters it is a typo or a rule that the fork does not have yet.
 *
 * @param foundWithoutFilters - How many rules match the query alone.
 */
export function NoResults({
  query,
  rows,
  foundWithoutFilters,
  onClearFilters,
}: {
  query: string;
  rows: RuleRow[];
  foundWithoutFilters: number;
  onClearFilters: () => void;
}) {
  const hiddenByFilters = foundWithoutFilters > 0;
  const similar = hiddenByFilters ? [] : similarRules(rows, query);
  return (
    <div className="max-w-xl py-10">
      <p className="text-xl font-semibold text-balance">
        {query ? (
          <>
            No rule matches <span className="font-mono wrap-anywhere">{query}</span>
            {hiddenByFilters && " with these filters"}
          </>
        ) : (
          "No rule matches these filters"
        )}
      </p>
      {hiddenByFilters && (
        <Button className="mt-4 h-10 px-4 text-base" onClick={onClearFilters}>
          Clear filters and show {foundWithoutFilters.toLocaleString("en")}{" "}
          {foundWithoutFilters === 1 ? "rule" : "rules"}
        </Button>
      )}
      {similar.length > 0 && (
        <>
          <p className="mt-4">Rules with a similar name:</p>
          <ul className="mt-2 space-y-1">
            {similar.map((row) => (
              <li key={row.path}>
                <a
                  href={`${BASE_PATH}${row.path}`}
                  data-rule-link
                  className="font-mono text-[1.0625rem] text-primary underline underline-offset-4 wrap-anywhere"
                >
                  {row.id}
                </a>
              </li>
            ))}
          </ul>
        </>
      )}
      {!hiddenByFilters && (
        <p className="mt-4 text-muted-foreground">
          The plugin may not be ported yet. The{" "}
          <a
            href={`${SOURCE_URL}/tasks/eslint_parity/ROADMAP.md`}
            className="text-primary underline underline-offset-4"
          >
            list of next plugins
          </a>{" "}
          shows what comes when.
        </p>
      )}
    </div>
  );
}
