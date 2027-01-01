/**
 * Keeps the list of recorded cases that differ because of a core crate, in `core-differences.json`.
 *
 * Rules in `runsCore` of `originals.json` run `oxc_formatter` or `oxc_react_compiler`. Both belong to upstream, and
 * `CLAUDE.md` forbids a change to them, so a case of such a rule can differ for good. One line per cause in
 * `not-supported.jsonl` explains them. A case that is not in the list has to be equal, so a mistake of ours shows up.
 *
 * `compare.mjs --accept` writes the whole list, and needs the originals. A merge of upstream changes the crates in most
 * months, and nobody is there when GitHub merges. So `merge-upstream.sh` uses the commands below, which only need the
 * cases in the repository. They take out each case that the new crates answer in another way:
 *
 *   node core-differences.mjs --input            prints the cases for the runner `eslint_parity`
 *   node core-differences.mjs --take <results>   reads its answers, and moves the cases that differ into the list
 *   node core-differences.mjs --tests            prints the names of the Rust tests whose snapshots can change
 *   node core-differences.mjs --files            prints the files that the two commands above can change
 *   node core-differences.mjs --growth <old list> <new list>
 *                                                prints how many cases each rule has more, for `push-merge.sh`. Exit code 3
 *                                                means more than `LIMIT`, and 1 that the new list is wrong
 *
 * No import from npm here: the merge has no packages.
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

/** Most cases that a merge may move into the list while nobody looks. `CLAUDE.md` has this rule of the owner. */
const LIMIT = 50;

const ROOT = import.meta.dirname;
const LIST = join(ROOT, "core-differences.json");
const PARITY = "crates/oxc_linter/src/eslint_parity";
const readList = () => (existsSync(LIST) ? JSON.parse(readFileSync(LIST, "utf8")) : {});

/**
 * @param name - npm name of the original plugin.
 * @returns A function that tells whether a recorded case is in the list.
 */
export function readCoreDifferences(name) {
  const rules = readList()[name] ?? {};
  return ({ rule, id }) => rules[rule]?.includes(id) ?? false;
}

/** Writes the ids for one package, and keeps the other packages. A rule without ids gets no entry. */
export function writeCoreDifferences(name, rules) {
  const list = readList();
  const entries = Object.entries(rules).filter(([, ids]) => ids.length > 0).sort(([a], [b]) => (a < b ? -1 : 1));
  list[name] = Object.fromEntries(entries.map(([rule, ids]) => [rule, [...new Set(ids)].sort()]));
  if (entries.length === 0) delete list[name];
  writeFileSync(LIST, `${JSON.stringify(list, null, 1)}\n`);
}

/** The cause of a rule that only differs since a merge of upstream, when nobody has looked closer yet. */
export const CAUSE_IN_CORE = "The rule runs a part of Oxlint that answers some code in another way than the npm package of the original.";

/**
 * The rules in the list that `not-supported.jsonl` does not explain, in the shape of its lines.
 *
 * `rule-data.mjs` and `write-rule-list.mjs` call it, so that no page calls such a rule equal.
 *
 * @param explained - The lines of `not-supported.jsonl`.
 */
export const unexplainedDifferences = (explained) =>
  Object.entries(readList()).flatMap(([name, rules]) =>
    Object.keys(rules)
      .filter((rule) => !explained.some((it) => it.package === name && it.rule === rule))
      .map((rule) => ({ package: name, rule, ids: rules[rule], code: "", cause: CAUSE_IN_CORE })),
  );

/** @returns The parts in which two lists of reports differ, such as `message` and `fix`. */
export const problems = (expected, actual) => {
  if (expected.length !== actual.length) return ["count"];
  const found = new Set();
  expected.forEach((want, index) => {
    const got = actual[index];
    if (want.message !== got.message) found.add("message");
    if (want.line !== got.line || want.column !== got.column) found.add("start");
    // An original that reports only a start has no end to compare
    if (want.endLine !== undefined && (want.endLine !== got.endLine || want.endColumn !== got.endColumn)) found.add("end");
    if ((want.fixed ?? null) !== (got.fixed ?? null)) found.add("fix");
    if (JSON.stringify(want.suggestions ?? []) !== JSON.stringify(got.suggestions ?? [])) found.add("suggestions");
    // Two fixes run in one pass if they do not touch, so a shorter edit can break code together with another rule
    if (JSON.stringify(want.ranges ?? []) !== JSON.stringify(got.ranges ?? [])) found.add("range of a fix");
  });
  return [...found];
};

/** The rules that run a core crate and have recorded cases in the repository. */
function coreRules() {
  const originals = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
  return Object.entries(originals).flatMap(([name, { plugin, runsCore = [] }]) =>
    runsCore
      .map((rule) => ({ name, rule, cases: `${PARITY}/cases/${plugin}/${rule}.jsonl`, snapshot: `${PARITY}/snapshots/${plugin}_${rule}.snap`, test: `eslint_parity::rules::${plugin}::${rule.replaceAll("-", "_")}::` }))
      .filter(({ cases }) => existsSync(join(ROOT, "../..", cases))),
  );
}

const linesOf = (file) => readFileSync(join(ROOT, "../..", file), "utf8").split("\n").filter(Boolean);

/** Moves each case with another answer from the files of cases to the list. */
function take(results) {
  const answers = readFileSync(results, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
  const rules = coreRules();
  const total = rules.reduce((sum, { cases }) => sum + linesOf(cases).length, 0);
  if (answers.length !== total) throw new Error(`${total} cases, ${answers.length} answers`);
  const list = readList();
  let moved = 0;
  let next = 0;
  for (const { name, rule, cases } of rules) {
    const kept = linesOf(cases).filter((line) => {
      const { id, expected } = JSON.parse(line);
      // The cases do not hold the ranges of fixes
      const reports = answers[next++].reports?.map(({ ranges: _ranges, ...report }) => report);
      // Without reports, the original refuses the options
      if (expected && reports ? problems(expected, reports).length === 0 : !expected && !reports) return true;
      ((list[name] ??= {})[rule] ??= []).push(id);
      moved++;
      return false;
    });
    writeFileSync(join(ROOT, "../..", cases), kept.map((line) => `${line}\n`).join(""));
  }
  for (const [name, entries] of Object.entries(list)) writeCoreDifferences(name, entries);
  console.log(`${moved} of ${total} recorded cases have another answer now`);
}

/**
 * Compares two lists, and prints how many cases each rule has more.
 *
 * The new one can come from an agent, so only rules that we know may be in it, and no case may leave it.
 *
 * @returns The exit code.
 */
function growth(before, after) {
  const known = new Set(coreRules().map(({ name, rule }) => `${name}/${rule}`));
  const idsOf = (list) => new Map(Object.entries(list).flatMap(([name, rules]) => Object.entries(rules).map(([rule, ids]) => [`${name}/${rule}`, new Set(ids)])));
  const [old, now] = [idsOf(before), idsOf(after)];
  if ([...now.keys()].some((rule) => !known.has(rule))) return 1;
  if ([...old].some(([rule, ids]) => [...ids].some((id) => !now.get(rule)?.has(id)))) return 1;
  const more = [...now].map(([rule, ids]) => [rule, ids.size - (old.get(rule)?.size ?? 0)]).filter(([, count]) => count > 0);
  const total = more.reduce((sum, [, count]) => sum + count, 0);
  console.log([`${total} recorded cases have another answer now. A merge may accept ${LIMIT} by itself.`, ...more.map(([rule, count]) => `- ${rule}: ${count}`)].join("\n"));
  return total > LIMIT ? 3 : 0;
}

if (process.argv[1] === import.meta.filename) {
  const [command, results, after] = process.argv.slice(2);
  const rules = coreRules();
  if (command === "--input") for (const { cases } of rules) for (const line of linesOf(cases)) console.log(JSON.stringify({ ...JSON.parse(line), eslint_parity: true }));
  else if (command === "--take") take(results);
  else if (command === "--tests") console.log(rules.map(({ test }) => test).join("\n"));
  else if (command === "--files") console.log(["tasks/eslint_parity/core-differences.json", ...rules.flatMap(({ cases, snapshot }) => [cases, snapshot])].join("\n"));
  else if (command === "--growth") process.exitCode = growth(JSON.parse(results), JSON.parse(after));
  else throw new Error("one of --input, --take <results>, --tests, --files, --growth <old list> <new list>");
}
