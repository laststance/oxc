/**
 * Brings the data of the rule search up to a new upstream release.
 *
 * `merge-upstream.sh` calls it. The npm packages of the originals are missing there, so it keeps what they said
 * about each rule. Upstream cannot change that, and a rule that only upstream has needs nothing from them.
 * After a change to our own rules, run `tasks/eslint_parity/rule-data.mjs`, which asks the originals again and
 * builds its rows with the functions of this file.
 *
 * It imports nothing from `tasks/`, because a build of upstream can write there, see `upstream-cargo.sh`.
 *
 * `node npm/laststance-oxlint/refresh-rule-data.mjs <file with the output of website_linter rule-data>`
 */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dirname, "../..");
const DATA = join(ROOT, "website/laststance/generated/rules.json");

/** Falls back to the first sentence of the docs, because older rules have no short description. */
function shortDescription({ description, docs }) {
  if (description) return description;
  const [, text = ""] = /### What it does\s+([^]+?)(?:\n\s*(?:\n|- )|$)/i.exec(docs) ?? [];
  const line = text.replace(/\[(.+?)\]\([^)]*\)/gs, "$1").replace(/\s+/g, " ").trim()
    // The list shows backticks as code, but no other Markdown
    .replace(/(?<=^|\s)(\*\*|_)([^`_*]+)\1(?=[\s,.:]|$)/g, "$2");
  return /^.+?[.!?](?= [A-Z`]|$)/.exec(line)?.[0] ?? line;
}

/** `react-perf`, `react_perf` and `@eslint-react` against the folder name in `originals.json`. */
export const folder = (plugin) => plugin.replace(/^@/, "").replace(/[-/]/g, "_");

/**
 * Puts the lines of `website_linter rule-data` together by rule.
 *
 * @returns One entry per rule, with its `upstream` version, its `parity` version, or both.
 */
export function readPrinted(text) {
  const merged = new Map();
  for (const row of text.split("\n").filter(Boolean).map((line) => JSON.parse(line))) {
    const key = `${row.plugin}/${row.name}`;
    merged.set(key, { ...merged.get(key), [row.eslintParity ? "parity" : "upstream"]: row });
  }
  return merged;
}

/**
 * Builds one row of the data.
 *
 * @param about - What the original says about the rule. Each field replaces the one that Rust printed.
 */
export function rowOf({ upstream, parity }, about) {
  const { eslintParity: _, source: _source, recommended, docsUrl, ...facts } = parity ?? upstream;
  return {
    ...facts,
    description: shortDescription(facts),
    // Categories pick upstream rules, so their category wins
    category: (upstream ?? parity).category.toLowerCase(),
    version: (upstream ?? parity).version,
    recommended,
    deprecated: null,
    docsUrl,
    original: null,
    otherOriginals: [],
    parity: "upstream behavior only",
    cases: null,
    notSupported: null,
    ...about,
    source: { upstream: upstream?.source ?? null, eslintParity: parity?.source ?? null },
  };
}

/** The text of `rules.json`. One rule per line keeps the Git diff of a new rule at one line. */
export function textOf(rules) {
  // ESLint core comes first, then the plugins by name, where `@` does not count
  const order = ({ plugin }) => (plugin === "eslint" ? "" : folder(plugin));
  const sorted = rules.toSorted((a, b) => order(a).localeCompare(order(b), "en") || a.name.localeCompare(b.name, "en"));
  const { version } = JSON.parse(readFileSync(join(ROOT, "npm/oxlint/package.json"), "utf8"));
  return `{"oxlintVersion":${JSON.stringify(version)},"rules":[\n${sorted.map((rule) => JSON.stringify(rule)).join(",\n")}\n]}\n`;
}

/**
 * Takes what Rust prints now, and what the originals said before.
 *
 * @param printed - The result of `readPrinted`.
 * @param old - The rules of the data so far.
 * @throws If a port has no row yet, because only its original knows the rest.
 */
export function refresh(printed, old) {
  const before = new Map(old.map((rule) => [`${rule.plugin}/${rule.name}`, rule]));
  return [...printed].map(([key, versions]) => {
    const rule = before.get(key);
    if (versions.parity && !rule?.original) throw new Error(`${key} is a new port, run node tasks/eslint_parity/rule-data.mjs`);
    if (!rule?.original) return rowOf(versions);
    const { recommended, deprecated, docsUrl, original, otherOriginals, parity, cases, notSupported } = rule;
    return rowOf(versions, { recommended, deprecated, docsUrl, original, otherOriginals, parity, cases, notSupported });
  });
}

if (process.argv[1] === import.meta.filename) {
  const { rules: old } = JSON.parse(readFileSync(DATA, "utf8"));
  const rules = refresh(readPrinted(readFileSync(process.argv[2], "utf8")), old);
  if (rules.length === 0) throw new Error(`${process.argv[2]} has no rule`);
  writeFileSync(DATA, textOf(rules));
  console.log(`${rules.length} rules, ${rules.length - old.length} more than before`);
}
