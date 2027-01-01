/**
 * Turns on every rule in a config, by each name that a user of ESLint writes, and lints a recorded case.
 *
 * `compare.mjs` and `cargo test` pick a rule without a config. So they did not see that upstream takes a name such as
 * `consistent-return` for the rule of `typescript`. This runs the real program instead. `laststance_checks.yml` calls
 * it after `cargo build -p oxlint`.
 *
 * `node tasks/eslint_parity/config-names.mjs [<rule>]`
 */
import { execFile } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { promisify } from "node:util";
import { FILES_ROOT, filesFolderOf, withRealPaths } from "./case-files.mjs";
import { NEVER_REPORT, PLUGIN_NAMES } from "./runner-case.mjs";

const ROOT = join(import.meta.dirname, "../..");
const CASES = join(ROOT, "crates/oxc_linter/src/eslint_parity/cases");
const BINARY = process.env.OXLINT ?? join(ROOT, "target/debug/oxlint");
/** A case can need more than a config can say, such as the answers of an import resolver, so try several. */
const TRIES = 12;
const only = process.argv[2];

/** What stands in front of a rule in the config of ESLint, for each folder of `cases/`. */
const PREFIXES = {
  eslint: ["", "eslint/"],
  nextjs: ["@next/next/", "nextjs/"],
  react: ["react/", "react-hooks/"],
  typescript: ["@typescript-eslint/", "typescript/"],
};
const prefixesOf = (folder) => PREFIXES[folder] ?? [`${PLUGIN_NAMES[folder] ?? folder}/`];

const run = promisify(execFile);

/** One line per report. The program counts columns in bytes, so a line with other text than ASCII has none here. */
const toLine = (code) => ({ message, line, column }) =>
  `${line}:${/[^\0-\x7f]/.test(code) ? "" : column} ${message}`;

/** Lints one case with the real program, in a folder of its own. */
async function lint(recorded, folder, name) {
  const temporary = realpathSync(mkdtempSync(join(tmpdir(), "config-names-")));
  // `no-uninstalled-addons` names the folder in its message, and the recorded one is `/project`
  const cwd = join(temporary, "project");
  const testCase = withRealPaths(recorded, cwd);
  const write = (file, text) => {
    mkdirSync(dirname(join(cwd, file)), { recursive: true });
    writeFileSync(join(cwd, file), text);
  };
  try {
    // Without `verbatimSymlinks`, a link in the copy points into the repository, and `write` would change a file there
    if (testCase.files) cpSync(filesFolderOf(testCase.files), cwd, { recursive: true, verbatimSymlinks: true });
    const { mockedFile } = testCase.settings.eslintParityCase ?? {};
    if (mockedFile) write("package.json", mockedFile);
    for (const [file, text] of Object.entries(testCase.typed?.files ?? {})) write(file, text);
    write(testCase.path, testCase.code);
    if (testCase.typed && !testCase.typed.files) {
      const compilerOptions = { strict: true, target: "esnext", module: "esnext", moduleResolution: "bundler", jsx: "preserve", lib: ["esnext", "dom"], types: [] };
      write("tsconfig.json", JSON.stringify({ compilerOptions, include: ["**/*"] }));
    }
    const config = {
      plugins: [PLUGIN_NAMES[folder] ?? folder].filter((plugin) => plugin !== "eslint"),
      categories: { correctness: "off" },
      options: { eslintParity: true, ...(testCase.typed && { typeAware: true }) },
      settings: { ...testCase.settings, eslintParityCase: undefined },
      env: testCase.env,
      globals: testCase.globals,
      // `jsx-uses-vars` only changes what another rule reports
      rules: { [name]: ["error", ...testCase.options], ...Object.fromEntries((testCase.also ?? []).map((other) => [other, "error"])) },
    };
    write(".oxlintrc.json", JSON.stringify(config));
    // The program exits with 1 for a report
    const { stdout } = await run(BINARY, ["-f", "json", testCase.path], { cwd }).catch((error) => error);
    const diagnostics = JSON.parse(stdout).diagnostics;
    return diagnostics.map(({ message, labels }) => toLine(testCase.code)({ message: message.replaceAll(cwd, FILES_ROOT), ...labels[0]?.span })).sort();
  } catch (error) {
    return [`no output: ${String(error.message).split("\n")[0]}`];
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}

/** The recorded cases of a rule with a report, the ones that need the least first. */
function casesOf(file) {
  const needs = (testCase) => [testCase.typed, testCase.script, testCase.cross_module, testCase.options.length, Object.keys(testCase.settings).length].filter(Boolean).length;
  return readFileSync(file, "utf8").split("\n").filter(Boolean).map((line) => ({ options: [], settings: {}, ...JSON.parse(line) }))
    // A crash of the original has no expected reports
    .filter(({ path, expected, settings }) => expected?.length > 0 && !settings.eslintParityCase?.resolved && !path.startsWith("/"))
    .sort((a, b) => needs(a) - needs(b) || a.code.length - b.code.length)
    .slice(0, TRIES);
}

/** Second names that an original gives to some of its rules. The port has one file for both. */
const SECOND_NAMES = Map.groupBy(
  JSON.parse(readFileSync(join(ROOT, "website/laststance/generated/rules.json"), "utf8")).rules
    .filter(({ parity, source }) => parity !== "upstream behavior only" && source.eslintParity === null),
  ({ plugin, name }) => `${plugin}/${name === "imports-first" ? "first" : name.replace(/^x-/, "")}`,
);

/** @returns A text about each name that turned on no rule, or another one. */
async function checkRule(folder, file) {
  const rule = file.replace(/\.jsonl$/, "");
  const cases = casesOf(join(CASES, folder, file));
  // An unknown name is an error, and that is all a rule without reports can show
  if (cases.length === 0 && NEVER_REPORT.has(rule)) cases.push({ path: "test.js", code: ";", options: [], settings: {}, expected: [] });
  if (cases.length === 0) return { rule: `${folder}/${rule}`, state: "no case for a config" };
  const wrong = [];
  const ruleNames = [rule, ...(SECOND_NAMES.get(`${PLUGIN_NAMES[folder] ?? folder}/${rule}`) ?? []).map(({ name }) => name)];
  for (const name of prefixesOf(folder).flatMap((prefix) => ruleNames.map((ruleName) => prefix + ruleName))) {
    names += 1;
    let first;
    let isEqual = false;
    for (const testCase of cases) {
      const want = testCase.expected.map(toLine(testCase.code)).sort();
      const got = await lint(testCase, folder, name);
      isEqual = want.join("\n") === got.join("\n");
      if (isEqual) break;
      first ??= { code: testCase.code.slice(0, 200), want: want[0], got: got[0] ?? "nothing" };
    }
    if (!isEqual) wrong.push({ name, ...first });
  }
  return { rule: `${folder}/${rule}`, state: wrong.length > 0 ? "wrong" : "equal", wrong };
}

const queue = readdirSync(CASES).filter((folder) => folder !== "utils")
  .flatMap((folder) => readdirSync(join(CASES, folder)).map((file) => [folder, file]))
  .filter(([, file]) => only === undefined || file === `${only}.jsonl`);
const results = [];
let names = 0;
const total = queue.length;
await Promise.all(Array.from({ length: Math.min(8, availableParallelism()) }, async () => {
  for (let next = queue.pop(); next; next = queue.pop()) results.push(await checkRule(...next));
}));

const byState = Map.groupBy(results, ({ state }) => state);
for (const { rule, wrong } of byState.get("wrong") ?? []) console.log(rule, JSON.stringify(wrong, null, 1));
for (const { rule } of byState.get("no case for a config") ?? []) console.log(`${rule}: no case for a config`);
console.log(`${names} names of ${total} rules: ${[...byState].map(([state, rules]) => `${rules.length} ${state}`).join(", ")}`);
if (byState.has("wrong")) process.exitCode = 1;
