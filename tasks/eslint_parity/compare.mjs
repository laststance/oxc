/**
 * Compares `oxc_linter` with the recorded truth and prints one pass count per rule.
 *
 * `pnpm run compare` calls it for everything. While porting a rule, call
 * `node compare.mjs <package> <rule> --show 5` to see the first differences.
 *
 * A case passes only when message, position, fix result and suggestions are all equal. A rule is
 * `documented` if every case that differs is listed in `not-supported.jsonl` with its cause.
 * `--upstream` turns `eslintParity` off, which shows how upstream Oxlint differs.
 *
 * A plugin can ship one rule under two names. The tests use one name, so the other runs on the
 * same cases and counts as a rule of its own.
 */
import { spawnSync } from "node:child_process";
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { findAliases } from "./original-rules.mjs";
import { NEVER_REPORT, isFlow, readNotSupported, runnerEnvironment, toRunnerCase } from "./runner-case.mjs";

const RULES = join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/rules");

const ROOT = import.meta.dirname;
const args = process.argv.slice(2);
const flag = (name) => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args.splice(at, 2)[1];
};
const show = Number(flag("--show") ?? 0);
const binary = flag("--bin") ?? join(ROOT, "../../target/debug/eslint_parity");
if (!existsSync(binary)) throw new Error(`${binary} is missing, run \`cargo build -p eslint_parity\` first`);
const outName = flag("--out") ?? "result";
const upstreamAt = args.indexOf("--upstream");
const parity = upstreamAt < 0;
if (!parity) args.splice(upstreamAt, 1);
// `--check` is for CI: a ported rule that no longer matches its original fails the run
const checkAt = args.indexOf("--check");
if (checkAt >= 0) args.splice(checkAt, 1);
const [onlyPackage, onlyRule] = args;

const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));

const problems = (expected, actual) => {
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
  });
  return [...found];
};

const table = {};
const totals = { rules: 0, passing: 0, documented: 0, missing: 0, cases: 0, equal: 0 };
for (const [name, { plugin, secondNames, neverEqual = [] }] of Object.entries(ORIGINALS)) {
  if (onlyPackage && onlyPackage !== name) continue;
  const file = join(ROOT, "out/expected", `${name.replace("/", "__")}.jsonl`);
  if (!existsSync(file)) continue;
  const recorded = readFileSync(file, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)).filter(({ expected }) => expected?.reports);
  const aliases = await findAliases(name, new Set(recorded.map(({ rule }) => rule)), secondNames);
  const cases = recorded.flatMap((testCase) => {
    const names = [testCase.rule, ...(aliases.get(testCase.rule) ?? [])];
    // Asking for a rule also shows its second name
    return (!onlyRule || onlyRule === testCase.rule ? names : names.filter((rule) => rule === onlyRule)).map((rule) => ({ ...testCase, rule }));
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
    const isKnownToDiffer = neverEqual.includes(rule);
    row.state = row.differences.missing ? "missing"
      : proves && row.equal === row.cases && !isKnownToDiffer ? "pass"
      : (row.notSupported > 0 || isKnownToDiffer) && row.equal + row.notSupported === row.cases ? "documented" : "differs";
  }
  table[name] = rules;
  const rows = Object.values(rules);
  const count = (state) => rows.filter((row) => row.state === state).length;
  const sum = (key) => rows.reduce((total, row) => total + row[key], 0);
  console.log(`${name.padEnd(50)} rules ${String(rows.length).padStart(3)}  pass ${String(count("pass")).padStart(3)}  documented ${String(count("documented")).padStart(2)}  differs ${String(count("differs")).padStart(3)}  missing ${String(count("missing")).padStart(3)}  cases ${String(sum("equal")).padStart(6)}/${sum("cases")}  flow ${sum("flow")}  unparsed ${sum("unparsed")}`);
  totals.rules += rows.length;
  totals.passing += count("pass");
  totals.documented += count("documented");
  totals.missing += count("missing");
  totals.cases += sum("cases");
  totals.equal += sum("equal");
}
console.log(`total: rules ${totals.rules}, pass ${totals.passing}, documented ${totals.documented}, missing ${totals.missing}, equal cases ${totals.equal}/${totals.cases}`);
mkdirSync(join(ROOT, "out"), { recursive: true });
if (!onlyPackage || outName !== "result") writeFileSync(join(ROOT, `out/${outName}.json`), JSON.stringify(table, null, 2));

if (checkAt >= 0) {
  const broken = Object.entries(table).flatMap(([name, rules]) =>
    Object.entries(rules)
      .filter(([rule, row]) => {
        const file = join(RULES, ORIGINALS[name].plugin, rule.replaceAll(/[-/]/g, "_"));
        return !["pass", "documented"].includes(row.state) && (existsSync(`${file}.rs`) || existsSync(join(file, "mod.rs")));
      })
      .map(([rule, row]) => `${name}/${rule}: ${row.equal} of ${row.cases} cases equal`),
  );
  if (broken.length > 0) console.log(`ported rules that differ:\n${broken.join("\n")}`);
  process.exit(broken.length === 0 ? 0 : 1);
}
