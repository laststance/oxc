"use client";

import { Check, Equal, EqualNot } from "lucide-react";
import { memo } from "react";
import { BASE_PATH } from "@/site";
import { Highlighted } from "./highlighted";
import type { RuleRow } from "./rule-row";

/** Grid that the header and every row share on wide screens. */
const COLUMNS =
  "md:grid md:grid-cols-[minmax(0,11fr)_minmax(0,14fr)_4.75rem_5.75rem] md:gap-x-4 xl:grid-cols-[minmax(0,11fr)_minmax(0,14fr)_4.75rem_4.75rem_6rem_5.75rem]";

/**
 * The list of rules, one line each.
 *
 * `RuleSearch` renders it. Rows are plain links, so the browser handles Enter, middle click and
 * "open in new tab". Going back restores the list and its scroll position from the page cache,
 * which a client-side route change would lose.
 *
 * @param words - Search words to mark.
 */
export function RuleList({ rows, words }: { rows: RuleRow[]; words: string[] }) {
  return (
    <div className="rule-list">
      <div
        aria-hidden
        className={`${COLUMNS} hidden border-b px-3 py-2 text-sm text-muted-foreground`}
      >
        <span>Rule</span>
        <span>What it does</span>
        <span>Fixable</span>
        <span className="max-xl:hidden">Type-aware</span>
        <span className="max-xl:hidden">Recommended</span>
        <span>ESLint parity</span>
      </div>
      <ul>
        {rows.map((row) => (
          <Row key={row.path} row={row} words={words} />
        ))}
      </ul>
    </div>
  );
}

const Row = memo(function Row({ row, words }: { row: RuleRow; words: string[] }) {
  const prefix = row.id.slice(0, row.id.length - row.name.length);
  return (
    <li
      className={`rule-row ${COLUMNS} relative items-baseline rounded-sm px-3 py-2.5 odd:bg-band hover:bg-band-hover has-[a:focus-visible]:bg-band-hover has-[a:focus-visible]:outline-2 has-[a:focus-visible]:-outline-offset-2 has-[a:focus-visible]:outline-ring`}
    >
      <span className="min-w-0 font-mono text-[1.0625rem] leading-snug wrap-anywhere md:text-base">
        {/* The link covers the row, but its name stays short for screen readers */}
        <a
          href={`${BASE_PATH}${row.path}`}
          data-rule-link
          className="outline-none after:absolute after:inset-0"
        >
          <span className="text-muted-foreground">
            <Highlighted text={prefix} words={words} />
          </span>
          <span className={row.deprecated ? "line-through decoration-1" : "font-medium"}>
            <Highlighted text={row.name} words={words} />
          </span>
        </a>
        {row.deprecated && (
          <span className="ml-2 font-sans text-sm text-muted-foreground">Deprecated</span>
        )}
      </span>
      <span className="block text-[0.9375rem] leading-snug text-muted-foreground max-md:mt-1">
        <Highlighted text={row.description} words={words} />
      </span>
      <Marks row={row} />
    </li>
  );
});

/** On wide screens each mark fills its column. On phones they form one line of words. */
function Marks({ row }: { row: RuleRow }) {
  return (
    <span className="mt-1.5 flex flex-wrap gap-x-4 text-sm md:contents">
      <span className={row.fix === "none" ? "max-md:hidden" : ""}>
        {row.fix === "fix" ? (
          "Fix"
        ) : row.fix === "suggestion" ? (
          "Suggestion"
        ) : (
          <span className="sr-only">No fix</span>
        )}
      </span>
      <Flag on={row.typeAware} label="Type-aware" />
      <Flag on={row.recommended} label="Recommended" />
      {row.parity === "equal" && (
        <span className="flex items-baseline gap-1 max-md:order-first">
          <Equal aria-hidden className="size-4 shrink-0 self-center text-ok" strokeWidth={2.5} />
          Equal<span className="md:sr-only"> to ESLint</span>
        </span>
      )}
      {row.parity === "not supported" && (
        <span className="flex items-baseline gap-1 leading-tight max-md:order-first">
          <EqualNot
            aria-hidden
            className="size-4 shrink-0 self-center text-signal"
            strokeWidth={2.5}
          />
          Not supported
        </span>
      )}
    </span>
  );
}

/** A check mark below a column header, or the words where the header is hidden. */
function Flag({ on, label }: { on: boolean; label: string }) {
  if (!on) return <span aria-hidden className="max-xl:hidden" />;
  return (
    <span className="md:max-xl:hidden">
      <Check aria-hidden className="hidden size-4 xl:inline" />
      <span className="xl:sr-only">{label}</span>
    </span>
  );
}
