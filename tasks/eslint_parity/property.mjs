/**
 * Runs the property test of one rule and stores every difference it finds as a fixed case.
 *
 * `node property.mjs <package> <rule> [--cases 10000] [--seed 1]`. A found program goes to
 * `counterexamples/`, and `run-original.mjs` treats it like a recorded test from then on.
 */
import { spawnSync } from "node:child_process";
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { join } from "node:path";
import { isFlow, readNotSupported, runnerEnvironment, toRunnerCase } from "./runner-case.mjs";

const ROOT = import.meta.dirname;
const args = process.argv.slice(2);
const flag = (name, fallback) => {
  const at = args.indexOf(name);
  return at < 0 ? fallback : args.splice(at, 2)[1];
};
const cases = flag("--cases", "10000");
const seed = flag("--seed", "1");
const [name, rule] = args;
const { plugin } = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"))[name];
const fileName = name.replace("/", "__");
const isNotSupported = readNotSupported(name);
const seeds = readFileSync(join(ROOT, "out/expected", `${fileName}.jsonl`), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line))
  // Huge programs make the search slow and add little
  .filter((testCase) => testCase.rule === rule && !isNotSupported(testCase) && testCase.expected?.reports && !isFlow(testCase) && testCase.code.length < 4000)
  // Most rules also run on TypeScript, but few of their tests do. The original says what is right there
  .flatMap((testCase) => {
    const { language } = testCase;
    // The parser of typescript-eslint gives a CommonJS file no scope of its own, and a Rust rule cannot
    // know which parser a project uses
    if (language.parser || testCase.filename || testCase.expected.typescript || language.sourceType === "commonjs") return [testCase];
    return [testCase, { ...testCase, language: { ...language, parser: "@typescript-eslint/parser" } }];
  })
  .map((testCase) => {
    const { expected: _expected, ...original } = testCase;
    // `plain` is the path for a program that the original's own parser can read
    return { original, runner: toRunnerCase(name, plugin, testCase), plain: toRunnerCase(name, plugin, original).path };
  });
if (seeds.length === 0) throw new Error(`no recorded cases for ${rule}`);
mkdirSync(join(ROOT, "out/property"), { recursive: true });
const seedFile = join(ROOT, "out/property", `${fileName}__${rule.replaceAll("/", "_")}.json`);
writeFileSync(seedFile, JSON.stringify({ package: name, seeds }));
const run = spawnSync(join(ROOT, "../../target/debug/eslint_parity_property"), [seedFile, cases, seed], { env: runnerEnvironment(), encoding: "utf8", maxBuffer: 1 << 28 });
if (run.status !== 0) throw new Error(run.stderr || `exit ${run.status}`);
const { compared, reported, differences } = JSON.parse(run.stdout);

mkdirSync(join(ROOT, "counterexamples"), { recursive: true });
for (const { case: found, want, got } of differences) {
  const { id: _id, kind: _kind, from: _from, ...identity } = found;
  const id = createHash("sha256").update(JSON.stringify(identity)).digest("hex").slice(0, 16);
  appendFileSync(join(ROOT, "counterexamples", `${fileName}.jsonl`), `${JSON.stringify({ id, ...identity, kind: "linter", from: "property.mjs" })}\n`);
  console.log(`--- options ${JSON.stringify(found.options)}\n${found.code}\n  want ${JSON.stringify(want)}\n  got  ${JSON.stringify(got)}`);
}
console.log(`${rule}: compared ${compared}, original reported in ${reported}, differences ${differences.length}`);
process.exit(differences.length === 0 ? 0 : 1);
