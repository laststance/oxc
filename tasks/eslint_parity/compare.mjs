/**
 * Compares `oxc_linter` with the recorded truth and prints one pass count per rule.
 *
 * `pnpm run compare` calls it for everything. While porting a rule, call
 * `node compare.mjs <package> <rule> --show 5` to see the first differences.
 *
 * A case passes only when message, position, fix result, suggestions and the range of each edit are all
 * equal. A rule passes if all of its cases do and no program is known that gives another result. It is `documented` if
 * `not-supported.jsonl` has such programs with their cause, and no other case differs. `flow` and
 * `unparsed` count cases that Oxc cannot parse, most of them in syntax that only Babel reads.
 *
 * A rule without a version of its own here is `no port`. Upstream's version answers then, and the
 * property test found differences in each one of those, also if all recorded cases are equal.
 * `--upstream` turns `eslintParity` off, which shows how upstream Oxlint differs. Where upstream has no such rule,
 * ours still answers. `--no-longer-needed` only runs ports that upstream has a rule for. It lists those where
 * upstream gives the answer of the original in every recorded case, and in the programs of three property tests.
 * `--accept` writes the cases of rules in `runsCore` that differ to `core-differences.json`. Do that after a merge
 * of upstream changed `oxc_formatter` or `oxc_react_compiler`, and look at the number of ids in the diff.
 *
 * A plugin can ship one rule under two names. The tests use one name, so the other runs on the
 * same cases and counts as a rule of its own.
 */
import { spawnSync } from "node:child_process";
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { findAliases } from "./original-rules.mjs";
import { problems, readCoreDifferences, writeCoreDifferences } from "./core-differences.mjs";
import { NEVER_REPORT, isFlow, readNotSupported, runnerEnvironment, toRunnerCase } from "./runner-case.mjs";

const LINTER = join(import.meta.dirname, "../../crates/oxc_linter/src");

const ROOT = import.meta.dirname;
const args = process.argv.slice(2);
const flag = (name) => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args.splice(at, 2)[1];
};
const show = Number(flag("--show") ?? 0);
const binary = flag("--bin") ?? join(ROOT, "../../target/debug/eslint_parity");
if (!existsSync(binary)) throw new Error(`${binary} is missing, run \`cargo build -p eslint_parity\` first`);
const neededAt = args.indexOf("--no-longer-needed");
const onlyBoth = neededAt >= 0;
if (onlyBoth) args.splice(neededAt, 1);
// `rule-data.mjs` reads `result.json`, which has to hold the answers of our rules
const outName = flag("--out") ?? (onlyBoth ? "no-longer-needed" : "result");
const upstreamAt = args.indexOf("--upstream");
const parity = upstreamAt < 0 && !onlyBoth;
if (upstreamAt >= 0) args.splice(upstreamAt, 1);
// `--check` is for CI: a rule that does not match its original fails the run
const checkAt = args.indexOf("--check");
if (checkAt >= 0) args.splice(checkAt, 1);
const acceptAt = args.indexOf("--accept");
const accept = acceptAt >= 0;
if (accept) args.splice(acceptAt, 1);
const [onlyPackage, onlyRule] = args;
if (accept && (onlyRule || !parity)) throw new Error("--accept writes the cases of a whole package with `eslintParity`");

const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));

const table = {};
const totals = { rules: 0, passing: 0, documented: 0, differing: 0, missing: 0, "no port": 0, cases: 0, equal: 0, flow: 0, unparsed: 0 };
for (const [name, { plugin, secondNames, runsCore = [] }] of Object.entries(ORIGINALS)) {
  if (onlyPackage && onlyPackage !== name) continue;
  const file = join(ROOT, "out/expected", `${name.replace("/", "__")}.jsonl`);
  if (!existsSync(file)) continue;
  const recorded = readFileSync(file, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)).filter(({ expected }) => expected?.reports);
  const aliases = await findAliases(name, new Set(recorded.map(({ rule }) => rule)), secondNames);
  const firstNames = new Map([...aliases].flatMap(([first, others]) => others.map((other) => [other, first])));
  const sourceOf = (folder, rule) => {
    const file = join(LINTER, folder, rule.replaceAll(/[-/]/g, "_"));
    return [`${file}.rs`, join(file, "mod.rs")].find(existsSync);
  };
  const hasPort = (rule) => sourceOf(`eslint_parity/rules/${plugin}`, firstNames.get(rule) ?? rule) !== undefined;
  // A rule with `tsgolint` runs in a package that the users of this one do not have to install
  const canReplace = (rule) => {
    // Upstream has one version for `import` and `import-x`, and no second names
    const source = sourceOf(`rules/${plugin === "import_x" ? "import" : plugin}`, rule);
    return source !== undefined && !/\(tsgolint\)/.test(readFileSync(source, "utf8"));
  };
  const cases = recorded.flatMap((testCase) => {
    const names = [testCase.rule, ...(aliases.get(testCase.rule) ?? [])];
    // Asking for a rule also shows its second name
    return (!onlyRule || onlyRule === testCase.rule ? names : names.filter((rule) => rule === onlyRule))
      .filter((rule) => !onlyBoth || (hasPort(rule) && canReplace(rule)))
      .map((rule) => ({ ...testCase, rule }));
  });
  const input = cases.map((testCase) => JSON.stringify({ ...toRunnerCase(name, plugin, testCase), eslint_parity: parity })).join("\n");
  // Through a file, because the runner sometimes waited forever for the end of a pipe
  const inputFile = join(ROOT, "out", `runner-input-${process.pid}.jsonl`);
  writeFileSync(inputFile, input);
  const inputHandle = openSync(inputFile);
  const run = spawnSync(binary, { env: runnerEnvironment(), stdio: [inputHandle, "pipe", "pipe"], encoding: "utf8", maxBuffer: 1 << 30 });
  closeSync(inputHandle);
  rmSync(inputFile);
  if (run.status !== 0) throw new Error(`runner failed for ${name}: ${run.stderr.slice(0, 500)}`);
  const results = run.stdout.split("\n").filter(Boolean).map((line) => JSON.parse(line));
  if (results.length !== cases.length) throw new Error(`${name}: ${cases.length} cases in, ${results.length} results out`);

  const isNotSupported = readNotSupported(name);
  const isCoreDifference = readCoreDifferences(name);
  const coreDifferences = {};
  const rules = {};
  cases.forEach((testCase, index) => {
    const result = results[index];
    const row = (rules[testCase.rule] ??= { cases: 0, equal: 0, reported: 0, flow: 0, unparsed: 0, notSupported: 0, state: "", differences: {} });
    if (isFlow(testCase)) return void row.flow++;
    if (result.fatal) return void row.unparsed++;
    row.cases++;
    if (testCase.expected.reports.length > 0) row.reported++;
    const kinds = result.config ? [/not found|Unknown plugin/.test(result.config) ? "missing" : "config"] : result.panic !== undefined ? ["panic"] : problems(testCase.expected.reports, result.reports);
    if (kinds.length === 0) return void row.equal++;
    if (isNotSupported(testCase)) row.notSupported++;
    else if (runsCore.includes(testCase.rule)) {
      (coreDifferences[testCase.rule] ??= []).push(testCase.id);
      if (accept || isCoreDifference(testCase)) row.notSupported++;
    }
    for (const kind of kinds) row.differences[kind] = (row.differences[kind] ?? 0) + 1;
    if (show && row.shown !== show) {
      row.shown = (row.shown ?? 0) + 1;
      console.log(`--- ${testCase.rule} ${testCase.id} ${kinds.join(",")} options ${JSON.stringify(testCase.options)}\n${testCase.code}\n  want ${JSON.stringify(testCase.expected.reports)}\n  got  ${JSON.stringify(result.reports ?? result)}`);
    }
  });
  for (const [rule, row] of Object.entries(rules)) {
    delete row.shown;
    const proves = row.reported > 0 || NEVER_REPORT.has(rule);
    // Its recorded cases can all be equal, but real code still shows known differences
    const isKnownToDiffer = isNotSupported.rules.has(rule);
    row.state = row.differences.missing ? "missing"
      : !hasPort(rule) ? "no port"
      : proves && row.equal === row.cases && !isKnownToDiffer ? "pass"
      : (row.notSupported > 0 || isKnownToDiffer) && row.equal + row.notSupported === row.cases ? "documented" : "differs";
  }
  if (accept) writeCoreDifferences(name, coreDifferences);
  for (const [rule, row] of Object.entries(rules)) row.hasCause = isNotSupported.rules.has(rule);
  table[name] = rules;
  const rows = Object.values(rules);
  const count = (state) => rows.filter((row) => row.state === state).length;
  const sum = (key) => rows.reduce((total, row) => total + row[key], 0);
  console.log(`${name.padEnd(50)} rules ${String(rows.length).padStart(3)}  pass ${String(count("pass")).padStart(3)}  documented ${String(count("documented")).padStart(2)}  differs ${String(count("differs")).padStart(3)}  missing ${String(count("missing")).padStart(3)}  cases ${String(sum("equal")).padStart(6)}/${sum("cases")}  flow ${sum("flow")}  unparsed ${sum("unparsed")}`);
  totals.rules += rows.length;
  totals.passing += count("pass");
  totals.documented += count("documented");
  totals.differing += count("differs");
  totals.missing += count("missing");
  totals["no port"] += count("no port");
  totals.flow += sum("flow");
  totals.unparsed += sum("unparsed");
  totals.cases += sum("cases");
  totals.equal += sum("equal");
}
console.log(`total: rules ${totals.rules}, pass ${totals.passing}, documented ${totals.documented}, differs ${totals.differing}, missing ${totals.missing}, no port ${totals["no port"]}, equal cases ${totals.equal}/${totals.cases}, not parsed: Flow ${totals.flow}, other ${totals.unparsed}`);
mkdirSync(join(ROOT, "out"), { recursive: true });
if (!onlyPackage || outName !== "result") writeFileSync(join(ROOT, `out/${outName}.json`), JSON.stringify(table, null, 2));

if (onlyBoth) {
  const replaced = Object.entries(table).flatMap(([name, rules]) =>
    Object.entries(rules).filter(([, row]) => row.state === "pass").map(([rule]) => [name, rule]));
  // The recorded cases of a rule are few, and hardly one has a disable comment. Only ports read those like ESLint
  const isEqual = ([name, rule]) => ["1", "2", "3"].every((seed) => {
    const run = spawnSync(process.execPath, [join(ROOT, "property.mjs"), name, rule, "--upstream", "--seed", seed], { encoding: "utf8", maxBuffer: 1 << 28 });
    if (run.stderr) throw new Error(run.stderr);
    if (run.status !== 0) console.log(`${name}/${rule} is still needed, every recorded case is equal but a generated program is not:\n${run.stdout.split("\n--- ")[0].trim()}`);
    return run.status === 0;
  });
  const notNeeded = replaced.filter(isEqual).map((port) => port.join("/"));
  console.log(notNeeded.length > 0 ? `ports that are no longer needed:\n${notNeeded.join("\n")}` : "every port is still needed");
}
if (checkAt >= 0) {
  const broken = Object.entries(table).flatMap(([name, rules]) =>
    Object.entries(rules)
      .filter(([, row]) => !["pass", "documented"].includes(row.state))
      .map(([rule, row]) => `${name}/${rule}: ${row.state}, ${row.equal} of ${row.cases} cases equal`),
  );
  // `tests` in `originals.json` can match no test file, and nothing compared looks like nothing wrong
  const asked = onlyPackage ? [onlyPackage] : Object.keys(ORIGINALS);
  broken.push(...asked.filter((name) => Object.keys(table[name] ?? {}).length === 0).map((name) => `${name}: no recorded case`));
  if (broken.length > 0) console.log(`rules that are not done:\n${broken.join("\n")}`);
  // The READMEs and the rule search take the causes from that file. For a rule that runs a core crate, they have a
  // text of their own, because a merge of upstream can make one differ while nobody is there
  const unexplained = Object.entries(table).flatMap(([name, rules]) => Object.entries(rules).filter(([rule, row]) => row.state === "documented" && !row.hasCause && !(ORIGINALS[name].runsCore ?? []).includes(rule)).map(([rule]) => `${name}/${rule}`));
  if (unexplained.length > 0) console.log(`rules that differ without a cause in not-supported.jsonl:\n${unexplained.join("\n")}`);
  process.exit(broken.length + unexplained.length === 0 ? 0 : 1);
}
