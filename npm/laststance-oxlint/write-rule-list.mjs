/**
 * Writes two lists into both READMEs: the rules that Oxlint does not have, and the known differences from ESLint.
 *
 * It reads the data of the rule search, which `tasks/eslint_parity/merge-worktree.sh` writes before it calls this,
 * and `tasks/eslint_parity/not-supported.jsonl`. A test in `write-rule-list.test.mjs` fails when a README has an old list.
 *
 * `node npm/laststance-oxlint/write-rule-list.mjs`
 */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dirname, "../..");
const marks = (name) => [`<!-- ${name}:start, written by npm/laststance-oxlint/write-rule-list.mjs -->`, `<!-- ${name}:end -->`];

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

/** For a rule that only differs since a merge of upstream, when nobody has looked for the cause yet. */
const CAUSE_IN_CORE = "The rule runs a part of Oxlint that answers some code in another way than the npm package of the original.";

/** A program behind its cause, if it fits into the line. */
function example(code) {
  const text = code.trim();
  if (text === "" || text.includes("\n") || text.length > 90) return "";
  return text.includes("`") ? ` Example: \`\` ${text} \`\`` : ` Example: \`${text}\``;
}

/**
 * The rules that report something else than ESLint for some code, with every cause that we know.
 *
 * @param rules - The rules of the rule search, for the name that a config uses.
 * @param programs - The lines of `not-supported.jsonl`.
 */
export function differenceList(rules, programs) {
  const byRule = Map.groupBy(programs, (it) => `${it.package} ${it.rule}`);
  const sections = Map.groupBy(rules.filter((rule) => byRule.has(`${rule.original.package} ${rule.name}`)), (rule) => rule.original.package);
  const entry = (rule) => {
    const causes = Map.groupBy(byRule.get(`${rule.original.package} ${rule.name}`), ({ cause }) => cause.trim());
    return [`- \`${rule.name}\``, ...[...causes].map(([cause, [{ code }]]) => `  - ${cause}${example(code)}`)].join("\n");
  };
  const total = [...sections.values()].flat().length;
  return [
    `${count(total, "rule")} of ${rules.length} can differ from ESLint for the code below. To stay close to upstream, this package never changes the core of Oxlint, such as its parser, its formatter and its React Compiler. Where a rule cannot make up for that, the difference stays.`,
    "",
    [...sections]
      .sort(([a], [b]) => a.localeCompare(b, "en"))
      .map(([original, list]) =>
        ["<details>", `<summary><code>${list[0].plugin}</code>: ${count(list.length, "rule")} of <code>${original}</code></summary>`, "", list.map(entry).join("\n"), "", "</details>"].join("\n"),
      )
      .join("\n"),
    "",
    "The [rule search](https://laststance.github.io/oxc/?parity=not-supported) has a program for each of these rules. The parser and the CLI also differ from ESLint for some code, whatever the rule is: [known differences of the parser and the CLI](https://github.com/laststance/oxc/blob/laststance/oxlint/tasks/eslint_parity/KNOWN-DIFFERENCES.md).",
  ].join("\n");
}

/**
 * Puts a new list between its marks.
 *
 * @param name - The word in the marks, `rules` or `differences`.
 */
export function withList(readme, name, list) {
  const [start, end] = marks(name);
  const [before, rest] = readme.split(start);
  if (rest === undefined || !rest.includes(end)) throw new Error(`the marks around the list "${name}" are missing`);
  return `${before}${start}\n\n${list}\n\n${end}${rest.slice(rest.indexOf(end) + end.length)}`;
}

/** A README with both lists as the data is today. */
export function withCurrentLists(readme) {
  const data = JSON.parse(readFileSync(join(ROOT, "website/laststance/generated/rules.json"), "utf8"));
  const programs = readFileSync(join(ROOT, "tasks/eslint_parity/not-supported.jsonl"), "utf8").trim().split("\n").map((line) => JSON.parse(line));
  const isExplained = (name, rule) => programs.some((it) => it.package === name && it.rule === rule);
  const differing = Object.entries(JSON.parse(readFileSync(join(ROOT, "tasks/eslint_parity/core-differences.json"), "utf8")));
  for (const [name, rules] of differing) for (const rule of Object.keys(rules)) if (!isExplained(name, rule)) programs.push({ package: name, rule, code: "", cause: CAUSE_IN_CORE });
  // The rule search also has the rules that only follow upstream, and nobody compares those with ESLint
  const compared = data.rules.filter((rule) => rule.parity !== "upstream behavior only");
  return withList(withList(readme, "rules", ruleList(data)), "differences", differenceList(compared, programs));
}

if (process.argv[1] === import.meta.filename) {
  for (const file of READMES) writeFileSync(file, withCurrentLists(readFileSync(file, "utf8")));
  console.log("wrote the added rules and the known differences into both READMEs");
}
