/**
 * Metamorphic test of the parity rules: changes that must not change what a rule finds.
 *
 * Usage: node metamorphic.mjs [<package>] [<rule>]
 *
 * It takes every recorded case of every ported rule and checks four relations:
 * - `blank lines above`: three empty lines above the code move each report down by three lines.
 * - `comment below`: a comment behind the code changes nothing.
 * - `twice`: a second run gives the same reports.
 * - `with other rules`: turning on all other rules of the plugin changes nothing.
 *
 * Some rules look at the first line, the last line or the number of lines, so the first two do not
 * hold for them. The last one does not hold for a variable that finds its own type, as in
 * `const a = f(a)`: TypeScript gives the type up at the place that a rule asks about first. The
 * original decides then: a broken relation only fails if the original keeps it, or breaks it in
 * another way.
 */
import { spawnSync } from "node:child_process";
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { lintWithOriginal } from "./lint-original.mjs";
import { readCoreDifferences } from "./core-differences.mjs";
import { isFlow, readNotSupported, runnerEnvironment, toRunnerCase } from "./runner-case.mjs";

const ROOT = import.meta.dirname;
const RULES = join(ROOT, "../../crates/oxc_linter/src/eslint_parity/rules");
const [onlyPackage, onlyRule] = process.argv.slice(2);
const originals = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const isPorted = (plugin, rule) => [".rs", "/mod.rs"].some((end) => existsSync(join(RULES, plugin, rule.replaceAll(/[-/]/g, "_") + end)));

function runPort(cases) {
  mkdirSync(join(ROOT, "out"), { recursive: true });
  const file = join(ROOT, "out", `metamorphic-${process.pid}.jsonl`);
  writeFileSync(file, cases.map((testCase) => JSON.stringify({ ...testCase, eslint_parity: true })).join("\n"));
  const input = openSync(file);
  const run = spawnSync(join(ROOT, "../../target/debug/eslint_parity"), { stdio: [input, "pipe", "inherit"], encoding: "utf8", maxBuffer: 1 << 30, env: runnerEnvironment?.() ?? process.env });
  closeSync(input);
  if (run.status !== 0) throw new Error(`the runner failed with ${run.status}`);
  return run.stdout.trimEnd().split("\n").map((line) => withoutRanges(JSON.parse(line)));
}

/** The changes below move a fix, which its text shows as well. */
const withoutRanges = (outcome) => (outcome.reports ? { ...outcome, reports: outcome.reports.map(({ ranges: _ranges, ...report }) => report) } : outcome);

/**
 * Asks the original in a new process, with `also` turned on next to the rule of the case.
 *
 * The loop below calls it if other rules change a report. In one process, typescript-eslint keeps
 * the checker for a text that it saw before, with the types that the rules of the earlier run asked
 * for. The answer would then be the one without the other rules.
 */
function askWithOtherRules(name, testCase, also) {
  const input = `${JSON.stringify({ package: name, case: { ...testCase, also } })}\n`;
  const run = spawnSync(process.execPath, [join(ROOT, "oracle-server.mjs")], { input, encoding: "utf8", maxBuffer: 1 << 30 });
  if (run.status !== 0) throw new Error(`the original failed with ${run.status}: ${run.stderr}`);
  return JSON.parse(run.stdout);
}

const ABOVE = "\n\n\n";
const BELOW = "\n// a comment below\n";
const mapReports = (outcome, change) => (outcome.reports ? { reports: outcome.reports.map(change) } : outcome);
const mapTexts = (report, change) => ({
  ...report,
  ...(report.fixed !== undefined && { fixed: change(report.fixed) }),
  ...(report.suggestions && { suggestions: report.suggestions.map(({ message, fixed }) => ({ message, fixed: change(fixed) })) }),
});
// These only work as the first characters of a file
const startsSpecially = ({ code }) => code.startsWith("#!") || code.startsWith("\uFEFF");

const RELATIONS = {
  "blank lines above": {
    applies: (testCase) => !startsSpecially(testCase),
    change: (testCase) => ({ ...testCase, code: ABOVE + testCase.code }),
    expect: (outcome) => mapReports(outcome, (report) => mapTexts({ ...report, line: report.line + 3, ...(report.endLine && { endLine: report.endLine + 3 }) }, (text) => ABOVE + text)),
  },
  "comment below": {
    applies: () => true,
    change: (testCase) => ({ ...testCase, code: testCase.code + BELOW }),
    expect: (outcome) => mapReports(outcome, (report) => mapTexts(report, (text) => text + BELOW)),
  },
  twice: { applies: () => true, change: (testCase) => testCase, expect: (outcome) => outcome },
  "with other rules": {
    // Such a case already turns on another rule, and wants its reports
    applies: (testCase) => !testCase.also,
    change: (testCase) => testCase,
    also: true,
    expect: (outcome) => outcome,
  },
};

const isEqual = (a, b) => JSON.stringify(a) === JSON.stringify(b);
let failed = 0;
const totals = {};
for (const [name, { plugin }] of Object.entries(originals)) {
  if (onlyPackage && name !== onlyPackage) continue;
  const isNotSupported = readNotSupported(name);
  const isCoreDifference = readCoreDifferences(name);
  const cases = readFileSync(join(ROOT, "out/expected", `${name.replace("/", "__")}.jsonl`), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line))
    .filter((testCase) => testCase.expected?.reports && !isFlow(testCase) && !isNotSupported(testCase) && !isCoreDifference(testCase) && isPorted(plugin, testCase.rule) && (!onlyRule || testCase.rule === onlyRule));
  if (cases.length === 0) continue;
  const configName = toRunnerCase(name, plugin, cases[0]).plugin;
  const ruleNames = [...new Set(cases.map(({ rule }) => rule))];
  const before = runPort(cases.map((testCase) => toRunnerCase(name, plugin, testCase)));
  for (const [relation, { applies, change, expect, also }] of Object.entries(RELATIONS)) {
    const picked = cases.map((testCase, index) => ({ testCase, before: before[index] })).filter((entry) => entry.before.reports && applies(entry.testCase));
    const changed = picked.map((entry) => ({ ...change(entry.testCase), expected: entry.testCase.expected }));
    const after = runPort(changed.map((testCase) => {
      const runner = toRunnerCase(name, plugin, testCase);
      return also ? { ...runner, only_own_reports: true, also: ruleNames.filter((rule) => rule !== testCase.rule).map((rule) => `${configName}/${rule}`) } : runner;
    }));
    const row = (totals[relation] ??= { holds: 0, "broken in both": 0, failed: 0 });
    for (const [index, { testCase, before: outcome }] of picked.entries()) {
      if (isEqual(expect(outcome), after[index])) {
        row.holds++;
        continue;
      }
      const { expected: _expected, ...program } = changed[index];
      const others = ruleNames.filter((rule) => rule !== testCase.rule);
      const answer = withoutRanges(also ? askWithOtherRules(name, program, others) : await lintWithOriginal(name, program));
      const strip = (reports) => reports.map(({ endLine: _endLine, endColumn: _endColumn, suggestions = [], ...report }) => sortKeys({ ...report, suggestions }));
      const bothReport = answer.reports && after[index].reports;
      // The original can refuse a changed program. With other rules the program is the same, so then
      // a crash is a mistake in this script or in the port.
      if (bothReport ? isEqual(strip(answer.reports), strip(after[index].reports)) : !also) {
        row["broken in both"]++;
        continue;
      }
      row.failed++;
      if (failed++ < 20) console.log(`--- ${relation}: ${name}/${testCase.rule} ${JSON.stringify(testCase.options)}\n${testCase.code}\n  before ${JSON.stringify(outcome)}\n  after  ${JSON.stringify(after[index])}`);
    }
  }
}

function sortKeys(value) {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).sort(([a], [b]) => a.localeCompare(b)).map(([key, inner]) => [key, sortKeys(inner)]));
}

for (const [relation, row] of Object.entries(totals)) console.log(`${relation.padEnd(18)} ${Object.entries(row).map(([key, count]) => `${key} ${count}`).join(", ")}`);
process.exit(failed === 0 ? 0 : 1);
