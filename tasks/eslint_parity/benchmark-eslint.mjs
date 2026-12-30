/**
 * Measures how much faster the ports are than ESLint with the same rules on the same files.
 *
 * Both linters get one folder with only the source files of a target, so they walk the same files.
 * Both get the same rules with their default options and no cache. The number of reports has to
 * agree, which proves that both did the same work. Run it on a quiet machine.
 *
 * Usage: node benchmark-eslint.mjs [--target <name>] [--rules all|recommended] [--runs 10] [--linters oxlint,eslint] [--oxlint <binary>]
 */
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism, cpus, loadavg } from "node:os";
import { dirname, join, relative } from "node:path";
import { performance } from "node:perf_hooks";
import { parseArgs } from "node:util";
import { loadRules } from "./original-rules.mjs";
import { PLUGIN_NAMES } from "./runner-case.mjs";
import { filesOf, prefixOf } from "./target-files.mjs";

const ROOT = import.meta.dirname;
const { values: options } = parseArgs({ options: {
  target: { type: "string", default: "laststance.io" },
  rules: { type: "string", default: "all" },
  runs: { type: "string", default: "10" },
  linters: { type: "string", default: "oxlint,eslint" },
  oxlint: { type: "string", default: join(ROOT, "../../target/release/oxlint") },
} });

const originals = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const results = JSON.parse(readFileSync(join(ROOT, "out/result.json"), "utf8"));
const target = JSON.parse(readFileSync(join(ROOT, "out/targets.json"), "utf8")).find(({ name }) => name === options.target);
if (!target) throw new Error(`no target ${options.target}, run clone-targets.mjs`);

/** Rules that report the same on every recorded case and need no types. */
async function rulesOf(name) {
  const { rules, plugin } = await loadRules(name);
  const equal = Object.keys(rules).filter((rule) => results[name]?.[rule]?.state === "pass" && !rules[rule].meta?.docs?.requiresTypeChecking);
  if (options.rules === "all") return equal;
  const configs = [plugin?.configs?.["flat/recommended"], plugin?.configs?.flat?.recommended, plugin?.configs?.recommended].find(Boolean);
  const on = name === "eslint"
    ? Object.keys(rules).filter((rule) => rules[rule].meta?.docs?.recommended)
    : [configs ?? []].flat().flatMap((config) => Object.keys(config.rules ?? {})).map((key) => key.slice(key.lastIndexOf("/") + 1));
  return equal.filter((rule) => on.includes(rule));
}

// A folder with nothing but the source files. Neither linter finds a config or an ignore file in it.
const place = join(ROOT, "out/benchmark", options.target.replaceAll("/", "__"));
const source = join(place, "source");
rmSync(place, { recursive: true, force: true });
const { files } = filesOf(target.path ?? join(ROOT, "out/targets", options.target));
const root = target.path ?? join(ROOT, "out/targets", options.target);
for (const file of files) {
  const copy = join(source, relative(root, file));
  mkdirSync(dirname(copy), { recursive: true });
  cpSync(file, copy);
}

// Rules that look for installed packages read this one
if (existsSync(join(root, "package.json"))) cpSync(join(root, "package.json"), join(place, "package.json"));
// Oxlint leaves out what git ignores, and `out/` is ignored
spawnSync("git", ["init", "-q", place]);

const enabled = [];
for (const name of Object.keys(originals)) enabled.push({ name, plugin: originals[name].plugin, rules: await rulesOf(name) });

/** Writes one config for each linter with the same rules. */
function writeConfigs() {
  writeFileSync(join(place, "oxlintrc.json"), JSON.stringify({
  plugins: [...new Set(enabled.filter(({ rules }) => rules.length > 0).map(({ plugin }) => PLUGIN_NAMES[plugin] ?? plugin))].filter((plugin) => plugin !== "eslint"),
  // Without this, the rules that Oxlint turns on by itself run as well
  categories: { correctness: "off" },
  options: { eslintParity: true },
  rules: Object.fromEntries(enabled.flatMap(({ plugin, rules }) => rules.map((rule) => [`${PLUGIN_NAMES[plugin] ?? plugin}/${rule}`, "error"]))),
}));

writeFileSync(join(place, "eslint.config.mjs"), `
import { loadRules } from ${JSON.stringify(join(ROOT, "original-rules.mjs"))};
import * as typescriptParser from ${JSON.stringify(join(ROOT, "node_modules/@typescript-eslint/parser/dist/index.js"))};
const enabled = ${JSON.stringify(enabled.map(({ name, rules }) => ({ name, prefix: prefixOf(name), rules })))};
const plugins = {};
const rules = {};
for (const { name, prefix, rules: on } of enabled) {
  if (on.length === 0) continue;
  if (name !== "eslint") plugins[prefix] = { rules: (await loadRules(name)).plugin.rules };
  for (const rule of on) rules[name === "eslint" ? rule : \`\${prefix}/\${rule}\`] = "error";
}
export default [
  { files: ["**/*.{js,mjs,cjs,jsx,ts,mts,cts,tsx}"], plugins, rules, linterOptions: { reportUnusedDisableDirectives: "off" }, languageOptions: { parserOptions: { ecmaFeatures: { jsx: true } } } },
  { files: ["**/*.{ts,mts,cts}"], languageOptions: { parser: typescriptParser.default ?? typescriptParser, parserOptions: { ecmaFeatures: { jsx: false } } } },
  { files: ["**/*.tsx"], languageOptions: { parser: typescriptParser.default ?? typescriptParser } },
  { files: ["**/*.cjs"], languageOptions: { sourceType: "commonjs" } },
];
`);
}
writeConfigs();
// Printing takes long with many reports, and it is not what this measures
writeFileSync(join(place, "count.cjs"), "module.exports = (results) => `reports ${results.reduce((sum, { messages }) => sum + messages.length, 0)} in ${results.length} files`;\n");

const LINTERS = {
  oxlint: [options.oxlint, ["-c", join(place, "oxlintrc.json"), "--disable-nested-config", "--silent", source]],
  eslint: [process.execPath, ["--max-old-space-size=16384", join(ROOT, "node_modules/eslint-9/bin/eslint.js"), "-c", join(place, "eslint.config.mjs"), "--no-cache", "-f", join(place, "count.cjs"), source]],
  "eslint --concurrency=auto": [process.execPath, ["--max-old-space-size=16384", join(ROOT, "node_modules/eslint-9/bin/eslint.js"), "-c", join(place, "eslint.config.mjs"), "--no-cache", "--concurrency=auto", "-f", join(place, "count.cjs"), source]],
};

function run([command, args]) {
  const start = performance.now();
  // Oxlint prints in another form when it finds the variables of a coding agent
  const env = { PATH: "/usr/bin:/bin", HOME: "/var/empty" };
  const { stdout, stderr, status } = spawnSync(command, args, { cwd: place, env, encoding: "utf8", maxBuffer: 1 << 28 });
  const seconds = (performance.now() - start) / 1000;
  const work = /Found (\d+) warnings? and (\d+) errors?|reports (\d+) in/.exec(stdout);
  if (status > 1 || !work) throw new Error(`the linter failed: ${stdout.slice(-2000)}${stderr.slice(-2000)}`);
  return { seconds, reports: work.slice(1).filter(Boolean).reduce((sum, value) => sum + Number(value), 0) };
}

const median = (values) => {
  const sorted = [...values].sort((a, b) => a - b);
  return (sorted[Math.floor((sorted.length - 1) / 2)] + sorted[Math.ceil((sorted.length - 1) / 2)]) / 2;
};

// A few originals throw on real code. ESLint stops there, so neither linter gets such a rule.
const throwing = [];
for (let finished = !options.linters.includes("eslint"); !finished; ) {
  try {
    run(LINTERS.eslint);
    finished = true;
  } catch (error) {
    const [, id] = /^Rule: "(.+)"$/m.exec(error.message) ?? [];
    if (!id) throw error;
    const entry = enabled.find(({ name, rules }) => rules.some((rule) => (name === "eslint" ? rule : `${prefixOf(name)}/${rule}`) === id));
    entry.rules = entry.rules.filter((rule) => !id.endsWith(rule) || (entry.name === "eslint" ? rule : `${prefixOf(entry.name)}/${rule}`) !== id);
    throwing.push(id);
    writeConfigs();
  }
}
if (throwing.length > 0) console.log(`left out, because the original throws: ${throwing.join(", ")}`);
const count = enabled.reduce((sum, { rules }) => sum + rules.length, 0);

console.log(`${options.target}: ${files.length} files, ${count} rules (${options.rules}), ${options.runs} runs, ${cpus()[0].model}, ${availableParallelism()} cores, load ${loadavg()[0].toFixed(1)}`);
const medians = {};
for (const name of options.linters.split(",")) {
  run(LINTERS[name]);
  const runs = Array.from({ length: Number(options.runs) }, () => run(LINTERS[name]));
  const seconds = runs.map((entry) => entry.seconds);
  medians[name] = median(seconds);
  console.log(`${name.padEnd(26)} median ${medians[name].toFixed(3)} s  min ${Math.min(...seconds).toFixed(3)}  max ${Math.max(...seconds).toFixed(3)}  reports ${runs[0].reports}`);
}
for (const name of Object.keys(medians).filter((name) => name !== "oxlint")) if (medians.oxlint) console.log(`${name}: ${(medians[name] / medians.oxlint).toFixed(1)} times the time of oxlint`);
if (!existsSync(source)) process.exitCode = 1;
