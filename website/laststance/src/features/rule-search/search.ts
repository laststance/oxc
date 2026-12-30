import type { RuleRow } from "./rule-row";

/** Splits a query into lower-case words. Every word has to match. */
export const queryWords = (query: string) => query.toLowerCase().split(/\s+/).filter(Boolean);

/** Rates how well one word fits a rule. `0` means it does not fit. */
function rateWord(row: RuleRow, word: string) {
  if (row.name === word || row.id === word || row.aliases.includes(word)) return 100;
  if (row.name.startsWith(word)) return 60;
  // `key` should find `jsx-key` before `no-monkey-patching`
  if (`-${row.name}`.includes(`-${word}`)) return 40;
  if (row.name.includes(word)) return 25;
  if (row.id.includes(word) || row.aliases.some((alias) => alias.includes(word))) return 20;
  const description = row.description.toLowerCase();
  if (` ${description}`.includes(` ${word}`)) return 8;
  return description.includes(word) ? 4 : 0;
}

/**
 * Finds rules by name, plugin, ESLint name or description, best match first.
 *
 * The search page calls it for every change of the search box.
 *
 * @returns All rows in their given order when the query is empty.
 */
export function searchRules(rows: RuleRow[], query: string): RuleRow[] {
  const words = queryWords(query);
  if (words.length === 0) return rows;
  // `no unused vars` and `nounusedvars` both mean `no-unused-vars`
  const joined = words.join("-");
  const compact = joined.replaceAll("-", "");
  const rated = rows.flatMap((row) => {
    const compactName = row.name.replaceAll("-", "");
    let score =
      compactName === compact
        ? 300
        : compactName.startsWith(compact)
          ? 80
          : compact.length > 3 && compactName.includes(compact)
            ? 50
            : 0;
    const ratings = words.map((word) => rateWord(row, word));
    if (score === 0 && ratings.includes(0)) return [];
    for (const rating of ratings) score += rating;
    return [{ row, score }];
  });
  rated.sort(
    (a, b) =>
      b.score - a.score
      || a.row.name.length - b.row.name.length
      || a.row.id.localeCompare(b.row.id, "en"),
  );
  return rated.map(({ row }) => row);
}

/** Letter pairs of a name, for a cheap comparison that survives typos. */
function pairs(text: string) {
  const letters = text.toLowerCase().replace(/[^a-z0-9]/g, "");
  return new Set(
    Array.from({ length: Math.max(letters.length - 1, 0) }, (_, index) =>
      letters.slice(index, index + 2),
    ),
  );
}

/** Names that look like the query. The empty result shows them, so a typo is one click from its rule. */
export function similarRules(rows: RuleRow[], query: string, count = 3): RuleRow[] {
  const wanted = pairs(query.split("/").at(-1) ?? "");
  if (wanted.size === 0) return [];
  return (
    rows
      .map((row) => {
        const own = pairs(row.name);
        const shared = [...wanted].filter((pair) => own.has(pair)).length;
        return { row, score: (2 * shared) / (wanted.size + own.size) };
      })
      // Below this the names only share common pairs such as `no`
      .filter(({ score }) => score > 0.45)
      .sort((a, b) => b.score - a.score)
      .slice(0, count)
      .map(({ row }) => row)
  );
}
