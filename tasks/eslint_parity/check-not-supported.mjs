/**
 * Checks that each program in `not-supported.jsonl` still gives another result than the original.
 *
 * A line gets out of date when somebody fixes the parser or a helper. The docs would then name a
 * difference that is gone. A line passes if the results differ in at least one language, because it
 * does not say in which one the program was found. A program from the tests of the original also runs
 * with the parser and the files of that test. `parser` and `filename` in a line name what it needs. A rule
 * that needs types runs in the project of the original's own tests, or in the one in its folder `project`.
 *
 * Usage: node check-not-supported.mjs [--rule <name>]. It exits with 1 if a line is out of date.
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { lintWithOriginal } from "./lint-original.mjs";
import { problems } from "./core-differences.mjs";
import { programKey, PROJECTS, runnerEnvironment, toRunnerCase } from "./runner-case.mjs";
import { needsTypes } from "./target-files.mjs";

const ROOT = import.meta.dirname;
const { values: only } = parseArgs({ options: { rule: { type: "string" } } });
const originals = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const lines = readFileSync(join(ROOT, "not-supported.jsonl"), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)).filter(({ rule }) => !only.rule || rule === only.rule);

const LANGUAGES = [undefined, "@typescript-eslint/parser"].flatMap((parser) => ["module", "script", "commonjs"].flatMap((sourceType) => [undefined, 5].map((ecmaVersion) => ({ parser, jsx: true, sourceType, ecmaVersion, globals: {}, env: {}, parserOptions: {} }))));

/** The languages of a rule that crashes without types. One is for `file.ts` and one for `react.tsx`. */
const typedLanguages = (name, project = "") => [false, true].map((jsx) => ({
  parser: "@typescript-eslint/parser", jsx, globals: {}, env: {}, typed: true,
  parserOptions: { projectService: true, tsconfigRootDir: join(ROOT, "originals", name.replace("/", "__"), PROJECTS[name], project) },
}));

/** The recorded tests of an original by their program. */
const recorded = new Map();
const recordedOf = (name) => {
  if (!recorded.has(name)) {
    const file = join(ROOT, "out/expected", `${name.replace("/", "__")}.jsonl`);
    const all = existsSync(file) ? readFileSync(file, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)) : [];
    recorded.set(name, Map.groupBy(all.filter(({ expected }) => expected?.reports), ({ rule, code, options }) => programKey(rule, code, options)));
  }
  return recorded.get(name);
};

const cases = [];
for (const [index, { package: name, rule, code, options, parser, filename, project }] of lines.entries()) {
  for (const testCase of recordedOf(name).get(programKey(rule, code, options)) ?? []) {
    cases.push({ index, want: testCase.expected, input: JSON.stringify({ ...toRunnerCase(name, originals[name].plugin, testCase), eslint_parity: true }) });
  }
  const untyped = parser ? LANGUAGES.map((it) => ({ ...it, parser })) : LANGUAGES;
  for (const language of needsTypes(originals[name].plugin, rule) ? typedLanguages(name, project) : untyped) {
    const testCase = { rule, code, options: options ?? [], language, filename, settings: {} };
    let want;
    try {
      want = await lintWithOriginal(name, testCase);
      const { path } = toRunnerCase(name, originals[name].plugin, { ...testCase, expected: want });
      // React Compiler rules print the file name, and the case runner picks another one for some languages
      if (JSON.stringify(want.reports)?.includes(".js:") || JSON.stringify(want.reports)?.includes(".tsx:")) want = await lintWithOriginal(name, { ...testCase, filename: path });
      cases.push({ index, want, input: JSON.stringify({ ...toRunnerCase(name, originals[name].plugin, { ...testCase, expected: want }), path, eslint_parity: true }) });
    } catch {
      // The original throws, or the case runner has no such language
    }
  }
}
const run = (args) => execFileSync(join(ROOT, "../../target/debug/eslint_parity"), args, { env: runnerEnvironment(), input: cases.map(({ input }) => `${input}\n`).join(""), maxBuffer: 1 << 30, encoding: "utf8" }).trimEnd().split("\n");
// The first run reads the library files of TypeScript 6, like the original. The other one reads the files
// that Oxlint ships, which make a difference of their own
const outputs = [run([]), run(["--own-library"])];
const states = lines.map(() => ({ compared: 0, differs: false }));
for (const [position, { index, want }] of cases.entries()) {
  for (const output of outputs) {
    const got = JSON.parse(output[position]);
    states[index].compared++;
    // `compare.mjs` leaves out a program that crashes the original too
    if (want.crash) continue;
    // Neither linter reports anything about a program that it cannot parse
    if (!want.reports && !got.reports) continue;
    if (!want.reports || !got.reports || problems(want.reports, got.reports).length > 0) states[index].differs = true;
  }
}
const outdated = lines.filter((_, index) => !states[index].differs);
for (const { package: name, rule, code, cause } of outdated) console.log(`${name}/${rule}: equal now\n  ${JSON.stringify(code).slice(0, 160)}\n  ${cause.slice(0, 200)}`);
console.log(`${lines.length} lines, ${outdated.length} out of date`);
process.exitCode = outdated.length === 0 ? 0 : 1;
