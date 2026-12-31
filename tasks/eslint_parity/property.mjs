/**
 * Runs the property test of one rule and stores every difference it finds as a fixed case.
 *
 * `node property.mjs <package> <rule> [--cases 10000] [--seed 1]`. A found program goes to
 * `counterexamples/`, and `run-original.mjs` treats it like a recorded test from then on.
 */
import { spawnSync } from "node:child_process";
import { appendFileSync, mkdirSync } from "node:fs";
import { createHash } from "node:crypto";
import { join } from "node:path";
import { writeSeeds } from "./property-seeds.mjs";
import { runnerEnvironment } from "./runner-case.mjs";

const ROOT = import.meta.dirname;
const args = process.argv.slice(2);
const flag = (name, fallback) => {
  const at = args.indexOf(name);
  return at < 0 ? fallback : args.splice(at, 2)[1];
};
const cases = flag("--cases", "10000");
const seed = flag("--seed", "1");
const [name, rule] = args;
const fileName = name.replace("/", "__");
const seedFile = writeSeeds(name, rule, seed);
const run = spawnSync(join(ROOT, "../../target/debug/eslint_parity_property"), [seedFile, cases, seed], { env: runnerEnvironment(), encoding: "utf8", maxBuffer: 1 << 28 });
if (run.status !== 0) throw new Error(run.stderr || `exit ${run.status}`);
const { compared, reported, differences } = JSON.parse(run.stdout);

mkdirSync(join(ROOT, "counterexamples"), { recursive: true });
for (const { case: found, want, got } of differences) {
  const { id: _id, kind: _kind, from: _from, ...identity } = found;
  const id = createHash("sha256").update(JSON.stringify(identity)).digest("hex").slice(0, 16);
  appendFileSync(join(ROOT, "counterexamples", `${fileName}.jsonl`), `${JSON.stringify({ id, ...identity, kind: "linter", from: "property.mjs" })}\n`);
  // Without the parser and the settings, nobody can run the program again from a log of GitHub Actions
  const { parser, sourceType, globalReturn, ecmaVersion } = found.language;
  console.log(`--- options ${JSON.stringify(found.options)} language ${JSON.stringify({ parser, sourceType, globalReturn, ecmaVersion, filename: found.filename, settings: found.settings })}\n${found.code}\n  want ${JSON.stringify(want)}\n  got  ${JSON.stringify(got)}`);
}
console.log(`${rule}: compared ${compared}, original reported in ${reported}, differences ${differences.length}`);
process.exit(differences.length === 0 ? 0 : 1);
