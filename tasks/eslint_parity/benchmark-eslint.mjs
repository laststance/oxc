/**
 * Measures how much faster the ports are than ESLint with the same rules on the same files.
 *
 * Both linters get one folder with only the source files of a target, so they walk the same files.
 * Both get the same rules with their default options and no cache. The number of reports has to
 * agree, which proves that both did the same work. Run it on a quiet machine.
 *
 * `--rules types` measures the rules that read types. They need the `tsconfig.json` files and the
 * installed packages, so give it a checkout with `--path`. It only links to the packages. Files that
 * no `tsconfig.json` includes stay out, because typescript-eslint refuses them.
 *
 * Usage: node benchmark-eslint.mjs [--target <name> | --path <checkout>] [--rules all|recommended|types] [--runs 10] [--linters oxlint,eslint] [--oxlint <binary>]
 */
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { availableParallelism, cpus, loadavg } from "node:os";
import { basename, dirname, join, relative, resolve } from "node:path";
import { performance } from "node:perf_hooks";
import { parseArgs } from "node:util";
import { loadRules } from "./original-rules.mjs";
import { PLUGIN_NAMES } from "./runner-case.mjs";
import { filesOf, needsTypes, prefixOf } from "./target-files.mjs";

const ROOT = import.meta.dirname;
const { values: options } = parseArgs({ options: {
  target: { type: "string", default: "laststance.io" },
  path: { type: "string" },
  rules: { type: "string", default: "all" },
  runs: { type: "string", default: "10" },
  linters: { type: "string", default: "oxlint,eslint" },
  oxlint: { type: "string", default: join(ROOT, "../../target/release/oxlint") },
} });

const originals = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const results = JSON.parse(readFileSync(join(ROOT, "out/result.json"), "utf8"));
const target = options.path ? { name: basename(options.path), path: resolve(options.path) } : JSON.parse(readFileSync(join(ROOT, "out/targets.json"), "utf8")).find(({ name }) => name === options.target);
if (!target) throw new Error(`no target ${options.target}, run clone-targets.mjs`);
const withTypes = options.rules === "types";

/** Prettier loads the plugins that a project names in its config. Those are JavaScript and not in this folder. */
const LEFT_OUT = ["prettier"];

/** Rules that report the same on every recorded case, and read types or not as `--rules` says. */
async function rulesOf(name) {
  const { rules, plugin } = await loadRules(name);
  const isEqual = (rule) => !LEFT_OUT.includes(rule) && ["pass", "documented"].includes(results[name]?.[rule]?.state);
  const equal = Object.keys(rules).filter((rule) => isEqual(rule) && needsTypes(originals[name].plugin, rule) === withTypes);
  if (options.rules !== "recommended") return equal;
  const configs = [plugin?.configs?.["flat/recommended"], plugin?.configs?.flat?.recommended, plugin?.configs?.recommended].find(Boolean);
  const on = name === "eslint"
    ? Object.keys(rules).filter((rule) => rules[rule].meta?.docs?.recommended)
    : [configs ?? []].flat().flatMap((config) => Object.keys(config.rules ?? {})).map((key) => key.slice(key.lastIndexOf("/") + 1));
  return equal.filter((rule) => on.includes(rule));
}

// A folder with nothing but the source files. Neither linter finds a config or an ignore file in it.
const place = join(ROOT, "out/benchmark", target.name.replaceAll("/", "__"));
const source = join(place, "source");
rmSync(place, { recursive: true, force: true });
const root = target.path ?? join(ROOT, "out/targets", options.target);
let { files } = filesOf(root);
const projectFiles = withTypes ? execFileSync("git", ["-C", root, "ls-files", "-z", "*.json"], { encoding: "utf8" }).split("\0").filter(Boolean).map((file) => join(root, file)) : [];
for (const file of [...files, ...projectFiles.filter((file) => existsSync(file))]) {
  const copy = join(source, relative(root, file));
  mkdirSync(dirname(copy), { recursive: true });
  cpSync(file, copy);
}
if (withTypes) {
  // A package of a workspace has a folder of its own
  for (const folder of new Set(["", ...projectFiles.map((file) => relative(root, dirname(file)))])) {
    const packages = join(root, folder, "node_modules");
    if (existsSync(packages) && existsSync(join(source, folder))) symlinkSync(packages, join(source, folder, "node_modules"));
  }
  // Oxlint follows a link, and only git tells it that packages are not part of the project
  writeFileSync(join(place, ".gitignore"), "node_modules\n");
}

// Rules that look for installed packages read this one
if (existsSync(join(root, "package.json"))) cpSync(join(root, "package.json"), join(place, "package.json"));
// Oxlint leaves out what git ignores, and `out/` is ignored
spawnSync("git", ["init", "-q", place]);

const enabled = [];
for (const name of Object.keys(originals)) enabled.push({ name, plugin: originals[name].plugin, rules: await rulesOf(name) });

/** ESLint refuses a config that turns on these rules without an option. */
const REQUIRED_OPTIONS = { "import/enforce-node-protocol-usage": ["always"] };
const severityOf = (plugin, rule) => ["error", ...(REQUIRED_OPTIONS[`${plugin}/${rule}`] ?? [])];

/** Writes one config for each linter with the same rules. */
function writeConfigs() {
  writeFileSync(join(place, "oxlintrc.json"), JSON.stringify({
  plugins: [...new Set(enabled.filter(({ rules }) => rules.length > 0).map(({ plugin }) => PLUGIN_NAMES[plugin] ?? plugin))].filter((plugin) => plugin !== "eslint"),
  // Without this, the rules that Oxlint turns on by itself run as well
  categories: { correctness: "off" },
  options: { eslintParity: true, ...(withTypes && { typeAware: true }) },
  rules: Object.fromEntries(enabled.flatMap(({ plugin, rules }) => rules.map((rule) => [`${PLUGIN_NAMES[plugin] ?? plugin}/${rule}`, severityOf(plugin, rule)]))),
}));

writeFileSync(join(place, "eslint.config.mjs"), `
import { loadRules } from ${JSON.stringify(join(ROOT, "original-rules.mjs"))};
import * as typescriptParser from ${JSON.stringify(join(ROOT, "node_modules/@typescript-eslint/parser/dist/index.js"))};
const enabled = ${JSON.stringify(enabled.map(({ name, plugin, rules }) => ({ name, prefix: prefixOf(name), rules: rules.map((rule) => [rule, severityOf(plugin, rule)]) })))};
const plugins = {};
const rules = {};
for (const { name, prefix, rules: on } of enabled) {
  if (on.length === 0) continue;
  if (name !== "eslint") plugins[prefix] = { rules: (await loadRules(name)).plugin.rules };
  for (const [rule, severity] of on) rules[name === "eslint" ? rule : \`\${prefix}/\${rule}\`] = severity;
}
export default [
  { files: ["**/*.{js,mjs,cjs,jsx,ts,mts,cts,tsx}"], plugins, rules, linterOptions: { reportUnusedDisableDirectives: "off" }, languageOptions: { parserOptions: { ecmaFeatures: { jsx: true } } } },
  { files: ["**/*.{ts,mts,cts}"], languageOptions: { parser: typescriptParser.default ?? typescriptParser, parserOptions: { ecmaFeatures: { jsx: false } } } },
  { files: ["**/*.tsx"], languageOptions: { parser: typescriptParser.default ?? typescriptParser } },
  { files: ["**/*.cjs"], languageOptions: { sourceType: "commonjs" } },
  ...${withTypes ? `[{ files: ["**/*.{js,mjs,cjs,jsx,ts,mts,cts,tsx}"], languageOptions: { parser: typescriptParser.default ?? typescriptParser, parserOptions: { projectService: true, tsconfigRootDir: ${JSON.stringify(source)} } } }]` : "[]"},
];
`);
}
writeConfigs();
// Printing takes long with many reports, and it is not what this measures
writeFileSync(join(place, "count.cjs"), `module.exports = (results) => {
  const outside = results.filter(({ messages }) => messages.some(({ message }) => /was not found by the project service/.test(message)));
  require("node:fs").writeFileSync(${JSON.stringify(join(place, "outside.json"))}, JSON.stringify(outside.map(({ filePath }) => filePath)));
  // A comment can turn off a rule of a plugin that is not loaded here, and ESLint reports that
  const isReport = ({ ruleId, message }) => ruleId && !message.startsWith("Definition for rule");
  return \`reports \${results.reduce((sum, { messages }) => sum + messages.filter(isReport).length, 0)} in \${results.length} files\`;
};
`);

const LINTERS = {
  oxlint: [options.oxlint, ["-c", join(place, "oxlintrc.json"), "--disable-nested-config", "--silent", source]],
  eslint: [process.execPath, ["--max-old-space-size=16384", join(ROOT, "node_modules/eslint-9/bin/eslint.js"), "-c", join(place, "eslint.config.mjs"), "--no-cache", "-f", join(place, "count.cjs"), source]],
  "eslint --concurrency=auto": [process.execPath, ["--max-old-space-size=16384", join(ROOT, "node_modules/eslint-9/bin/eslint.js"), "-c", join(place, "eslint.config.mjs"), "--no-cache", "--concurrency=auto", "-f", join(place, "count.cjs"), source]],
};

/** macOS and GNU `time` print the largest memory of a process in another way. */
const TIME = process.platform === "darwin" ? { flag: "-l", peak: /(\d+)\s+maximum resident set size/, unit: 1 } : { flag: "-v", peak: /Maximum resident set size \(kbytes\): (\d+)/, unit: 1024 };

/** @returns Seconds, number of reports, and the largest resident memory in MB. */
function run([command, args]) {
  const start = performance.now();
  // Oxlint prints in another form when it finds the variables of a coding agent
  const env = { PATH: "/usr/bin:/bin", HOME: "/var/empty" };
  const { stdout, stderr, status } = spawnSync("/usr/bin/time", [TIME.flag, command, ...args], { cwd: place, env, encoding: "utf8", maxBuffer: 1 << 28 });
  const seconds = (performance.now() - start) / 1000;
  const work = /Found (\d+) warnings? and (\d+) errors?|reports (\d+) in/.exec(stdout);
  if (status > 1 || !work) {
    const [, throwing, notLoading] = /^Rule: "(.+)"$|Error while loading rule '(.+?)'/m.exec(stdout + stderr) ?? [];
    const rule = throwing ?? notLoading;
    throw Object.assign(new Error(`the linter failed: ${stdout.slice(-2000)}${stderr.slice(-2000)}`), { rule });
  }
  const megabytes = (Number(TIME.peak.exec(stderr)?.[1]) * TIME.unit) / 2 ** 20;
  return { seconds, megabytes, reports: work.slice(1).filter(Boolean).reduce((sum, value) => sum + Number(value), 0) };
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
    const { rule: id } = error;
    if (!id) throw error;
    const entry = enabled.find(({ name, rules }) => rules.some((rule) => (name === "eslint" ? rule : `${prefixOf(name)}/${rule}`) === id));
    entry.rules = entry.rules.filter((rule) => !id.endsWith(rule) || (entry.name === "eslint" ? rule : `${prefixOf(entry.name)}/${rule}`) !== id);
    throwing.push(id);
    writeConfigs();
  }
}
console.log(`never measured: ${LEFT_OUT.map((rule) => `prettier/${rule}`).join(", ")}`);
if (throwing.length > 0) console.log(`left out, because the original throws: ${throwing.join(", ")}`);
const count = enabled.reduce((sum, { rules }) => sum + rules.length, 0);
if (withTypes && options.linters.includes("eslint")) {
  const outside = new Set(JSON.parse(readFileSync(join(place, "outside.json"), "utf8")));
  for (const file of outside) rmSync(file);
  console.log(`left out, because no tsconfig.json includes them: ${outside.size} files`);
  files = files.filter((file) => !outside.has(join(source, relative(root, file))));
}

console.log(`${target.name}: ${files.length} files, ${count} rules (${options.rules}), ${options.runs} runs, ${cpus()[0].model}, ${availableParallelism()} cores, load ${loadavg()[0].toFixed(1)}`);
const medians = {};
for (const name of options.linters.split(",")) {
  run(LINTERS[name]);
  const runs = Array.from({ length: Number(options.runs) }, () => run(LINTERS[name]));
  const seconds = runs.map((entry) => entry.seconds);
  medians[name] = median(seconds);
  console.log(`${name.padEnd(26)} median ${medians[name].toFixed(3)} s  min ${Math.min(...seconds).toFixed(3)}  max ${Math.max(...seconds).toFixed(3)}  peak memory ${median(runs.map((entry) => entry.megabytes)).toFixed(0)} MB  reports ${runs[0].reports}`);
}
for (const name of Object.keys(medians).filter((name) => name !== "oxlint")) if (medians.oxlint) console.log(`${name}: ${(medians[name] / medians.oxlint).toFixed(1)} times the time of oxlint`);
if (!existsSync(source)) process.exitCode = 1;
