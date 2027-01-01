/**
 * Writes the list of rules that Oxlint does not have into both READMEs.
 *
 * It reads the data of the rule search, which `tasks/eslint_parity/merge-worktree.sh` writes before it calls this.
 * A test in `write-rule-list.test.mjs` fails when a README has an old list.
 *
 * `node npm/laststance-oxlint/write-rule-list.mjs`
 */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dirname, "../..");
const START = "<!-- rules:start, written by npm/laststance-oxlint/write-rule-list.mjs -->";
const END = "<!-- rules:end -->";

/** The front page on GitHub and the page on npm. */
export const READMES = [".github/README.md", "npm/laststance-oxlint/README.md"].map((file) => join(ROOT, file));

const count = (number, word) => `${number} ${word}${number === 1 ? "" : "s"}`;

/** One entry per ESLint plugin, because `react` in a config holds the rules of several ones. */
function section([original, rules]) {
  // `@eslint-react` has a second name for these, and its docs use the one without `x-`
  const isSecondName = ({ name }) => original === "@eslint-react/eslint-plugin" && name.startsWith("x-");
  const names = (list) => list.map(({ name }) => `\`${name}\``).join(", ");
  const secondNames = rules.filter(isSecondName);
  return [
    "<details>",
    `<summary><code>${rules[0].plugin}</code>: ${count(rules.length, "rule")} of <code>${original}</code> ${rules[0].original.version}</summary>`,
    "",
    names(rules.filter((rule) => !isSecondName(rule))),
    ...(secondNames.length > 0 ? ["", `The plugin has a second name for ${secondNames.length} of them, and both work: ${names(secondNames)}`] : []),
    "",
    "</details>",
  ].join("\n");
}

/** The text between the two marks. */
export function ruleList({ oxlintVersion, rules }) {
  const added = rules.filter((rule) => !rule.inOxlint);
  const better = rules.filter((rule) => rule.inOxlint && rule.parity !== "upstream behavior only");
  const byOriginal = Map.groupBy(added, (rule) => rule.original.package);
  return [
    `This package adds ${count(added.length, "rule")} that \`oxlint\` ${oxlintVersion} does not have. Open a plugin to see them.`,
    "",
    [...byOriginal].sort(([a], [b]) => a.localeCompare(b, "en")).map(section).join("\n"),
    "",
    `\`oxlint\` has ${better.length} more rules of these plugins. For them, this package also has a version that reports what ESLint reports, see [Get the same reports as ESLint](${"https://github.com/laststance/oxc/blob/laststance/oxlint/npm/laststance-oxlint/README.md#get-the-same-reports-as-eslint"}).`,
  ].join("\n");
}

/** Puts a new list between the marks. */
export function withList(readme, list) {
  const [before, rest] = readme.split(START);
  if (rest === undefined || !rest.includes(END)) throw new Error("the marks around the list of rules are missing");
  return `${before}${START}\n\n${list}\n\n${END}${rest.slice(rest.indexOf(END) + END.length)}`;
}

export const currentList = () => ruleList(JSON.parse(readFileSync(join(ROOT, "website/laststance/generated/rules.json"), "utf8")));

if (process.argv[1] === import.meta.filename) {
  for (const file of READMES) writeFileSync(file, withList(readFileSync(file, "utf8"), currentList()));
  console.log(currentList().split("\n")[0]);
}
