/**
 * Writes the recorded cases of each rule next to the Rust rules, for `cargo test`.
 *
 * `pnpm run write-cases` calls it after `pnpm run expect`. Rules without a parity version get no
 * file. Pass `<package> <rule>` to write one rule while porting it.
 */
import { cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative } from "node:path";
import { FILES_ROOT } from "./case-files.mjs";
import { readCoreDifferences } from "./core-differences.mjs";
import { MOCK_CWD, PROJECTS, isFlow, readNotSupported, toRunnerCase } from "./runner-case.mjs";

const ROOT = import.meta.dirname;
const SOURCE = join(ROOT, "../../crates/oxc_linter/src/eslint_parity");
const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const [onlyPackage, onlyRule] = process.argv.slice(2);

const copied = new Set();

/**
 * Copies the projects of a package next to its cases, with the license.
 *
 * `cargo test` runs without the clones, so it needs them in the repository. The types of Node.js and
 * React that they use are in `case_projects/types`, cut down by hand.
 *
 * @returns The path of `root` inside of `case_projects`.
 */
function copyProject(name, root) {
  const folder = name.replace("/", "__");
  const clone = join(ROOT, "originals", folder);
  const source = join(clone, PROJECTS[name]);
  if (!copied.has(name)) {
    copied.add(name);
    const target = join(SOURCE, "case_projects", folder);
    cpSync(source, target, { recursive: true, filter: (path) => basename(path) !== "node_modules" });
    cpSync(join(clone, "LICENSE"), join(target, "LICENSE"));
  }
  return join(folder, relative(source, root));
}

const written = new Map();
for (const [name, { plugin, runsCore = [] }] of Object.entries(ORIGINALS)) {
  if (onlyPackage && name !== onlyPackage) continue;
  const lines = readFileSync(join(ROOT, "out/expected", `${name.replace("/", "__")}.jsonl`), "utf8").split("\n").filter(Boolean);
  const isNotSupported = readNotSupported(name);
  const isCoreDifference = readCoreDifferences(name);
  for (const line of lines) {
    const testCase = JSON.parse(line);
    if (onlyRule && testCase.rule !== onlyRule) continue;
    // The tests of an original can fail for other reasons, so only `add-case.mjs` records wrong options
    const isRefused = testCase.expected?.refused && testCase.from === "add-case.mjs";
    if (isFlow(testCase) || (!testCase.expected?.reports && !isRefused) || isNotSupported(testCase) || isCoreDifference(testCase)) continue;
    const runnerCase = toRunnerCase(name, plugin, testCase);
    const module = testCase.rule.replaceAll(/[-/]/g, "_");
    const rules = join(SOURCE, "rules", plugin);
    if (!existsSync(join(rules, `${module}.rs`)) && !existsSync(join(rules, module, "mod.rs"))) continue;
    const file = join(SOURCE, "cases", plugin, `${testCase.rule}.jsonl`);
    const { cwd, ...rest } = runnerCase;
    // Only a mocked folder and one inside the recorded files are the same on every machine
    if (cwd === MOCK_CWD || cwd.startsWith(`${FILES_ROOT}/`)) rest.cwd = cwd;
    if (rest.typed && !rest.typed.files) rest.typed.root = copyProject(name, rest.typed.root);
    if (!written.has(file)) written.set(file, []);
    // `compare.mjs` compares the ranges of fixes, and the files stay shorter without them
    const reports = testCase.expected.reports?.map(({ ranges: _ranges, ...report }) => report);
    written.get(file).push({ id: testCase.id, line: JSON.stringify({ ...(runsCore.includes(testCase.rule) && { id: testCase.id }), ...rest, expected: reports ?? null }) });
  }
}
for (const [file, cases] of written) {
  mkdirSync(dirname(file), { recursive: true });
  // A fixed order keeps snapshots equal between machines
  cases.sort((a, b) => a.id.localeCompare(b.id));
  writeFileSync(file, cases.map(({ line }) => `${line}\n`).join(""));
}
console.log(`wrote ${written.size} files, ${[...written.values()].reduce((total, cases) => total + cases.length, 0)} cases`);
