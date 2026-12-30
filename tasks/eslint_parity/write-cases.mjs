/**
 * Writes the recorded cases of each rule next to the Rust rules, for `cargo test`.
 *
 * `pnpm run write-cases` calls it after `pnpm run expect`. Rules without a parity version get no
 * file. Pass `<package> <rule>` to write one rule while porting it.
 */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { FILES_ROOT } from "./case-files.mjs";
import { isFlow, readNotSupported, toRunnerCase } from "./runner-case.mjs";

const ROOT = import.meta.dirname;
const SOURCE = join(ROOT, "../../crates/oxc_linter/src/eslint_parity");
const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const [onlyPackage, onlyRule] = process.argv.slice(2);

const written = new Map();
for (const [name, { plugin }] of Object.entries(ORIGINALS)) {
  if (onlyPackage && name !== onlyPackage) continue;
  const lines = readFileSync(join(ROOT, "out/expected", `${name.replace("/", "__")}.jsonl`), "utf8").split("\n").filter(Boolean);
  const isNotSupported = readNotSupported(name);
  for (const line of lines) {
    const testCase = JSON.parse(line);
    if (onlyRule && testCase.rule !== onlyRule) continue;
    if (isFlow(testCase) || !testCase.expected?.reports || isNotSupported(testCase)) continue;
    const runnerCase = toRunnerCase(name, plugin, testCase);
    const module = testCase.rule.replaceAll(/[-/]/g, "_");
    const rules = join(SOURCE, "rules", plugin);
    if (!existsSync(join(rules, `${module}.rs`)) && !existsSync(join(rules, module, "mod.rs"))) continue;
    const file = join(SOURCE, "cases", plugin, `${testCase.rule}.jsonl`);
    const { cwd, ...rest } = runnerCase;
    // Only a folder inside the recorded files is the same on every machine
    if (cwd.startsWith(`${FILES_ROOT}/`)) rest.cwd = cwd;
    if (!written.has(file)) written.set(file, []);
    written.get(file).push({ id: testCase.id, line: JSON.stringify({ ...rest, expected: testCase.expected.reports }) });
  }
}
for (const [file, cases] of written) {
  mkdirSync(dirname(file), { recursive: true });
  // A fixed order keeps snapshots equal between machines
  cases.sort((a, b) => a.id.localeCompare(b.id));
  writeFileSync(file, cases.map(({ line }) => `${line}\n`).join(""));
}
console.log(`wrote ${written.size} files, ${[...written.values()].reduce((total, cases) => total + cases.length, 0)} cases`);
