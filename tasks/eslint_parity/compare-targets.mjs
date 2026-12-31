/**
 * Runs every ported rule and its original over real repositories, and compares each report with its
 * position, message, fix and suggestions.
 *
 * Usage: node compare-targets.mjs [--target <name>] [--package <npm name>] [--rule <name>] [--shard <k>/<n>] [--options <JSON list>]
 *
 * `clean` counts the files in which the original reports nothing, and `clean differ` the ones of them
 * that differ. `reported` and `reported differ` do the same for the other files. `--options` holds
 * the options of each rule, so use it with `--rule`. With `--folder <path>` it reads that git folder
 * instead of the copies, as `early-errors.mjs` asks.
 *
 * It reads the copies that `clone-targets.mjs` made in `out/targets/`. Some of them are private code,
 * so it prints counts and rule names only. Every difference is in `out/target-differences/`, which
 * git ignores.
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { basename, join, relative } from "node:path";
import { parseArgs } from "node:util";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { NEEDS_ESLINT_9, realEnd } from "./lint-original.mjs";
import { loadRules } from "./original-rules.mjs";
import { PLUGIN_NAMES } from "./runner-case.mjs";
import { filesOf, prefixOf } from "./target-files.mjs";

const ROOT = import.meta.dirname;
const RULES = join(ROOT, "../../crates/oxc_linter/src/eslint_parity/rules");
/** Files per run. All reports of one run have to fit in a string. */
const BATCH = 250;

/** Rules that have a port here. A rule of upstream Oxlint is not meant to be equal. */
async function portedRules(name, plugin) {
  const { rules } = await loadRules(name);
  return Object.keys(rules).filter((rule) => {
    // `--type-aware` runs these, which needs the project's installed packages
    if (rules[rule].meta?.docs?.requiresTypeChecking) return false;
    const file = join(RULES, plugin, rule.replaceAll(/[-/]/g, "_"));
    return existsSync(`${file}.rs`) || existsSync(join(file, "mod.rs"));
  });
}

/** ESLint does not know `oxlint-` comments. The runner changes them the same way, so both read one text. */
const readTarget = (file) => readFileSync(file, "utf8").replace(/oxlint-(?=disable|enable)/g, "oxlint_");

/** Lints a share of the files with the original. Runs in a worker thread. */
async function runOriginalShare({ name, rules, options, files, folder, share, shares }) {
  const { Linter } = await import(NEEDS_ESLINT_9.has(name) ? "eslint-9" : "eslint");
  const typescriptParser = await import("@typescript-eslint/parser");
  const { plugin } = await loadRules(name);
  const prefix = prefixOf(name);
  const configFor = (enabled) => [{
    files: ["**/*.*"],
    ...(plugin && { plugins: { [prefix]: { rules: plugin.rules } } }),
    linterOptions: { reportUnusedDisableDirectives: "off" },
    languageOptions: { parserOptions: { ecmaFeatures: { jsx: true } } },
    rules: Object.fromEntries(enabled.map((rule) => [plugin ? `${prefix}/${rule}` : rule, ["error", ...options]])),
  }, {
    files: ["**/*.{ts,mts,cts}"],
    languageOptions: { parser: typescriptParser, parserOptions: { ecmaFeatures: { jsx: false } } },
  }, {
    files: ["**/*.tsx"],
    languageOptions: { parser: typescriptParser },
  }, {
    files: ["**/*.cjs"],
    languageOptions: { sourceType: "commonjs" },
  }];
  const all = configFor(rules);
  const linter = new Linter({ cwd: folder });
  for (let index = share; index < files.length; index += shares) {
    const text = readTarget(files[index]);
    const lint = (config) => linter.verify(text, config, { filename: files[index] });
    const crashed = [];
    let messages;
    try {
      messages = lint(all);
    } catch {
      // Finds the rule that throws, and keeps the reports of the others
      messages = rules.flatMap((rule) => {
        try {
          return lint(configFor([rule]));
        } catch {
          crashed.push(rule);
          return [];
        }
      });
    }
    const bom = text.startsWith("\uFEFF") ? 1 : 0;
    const edit = ({ range: [start, end], text: content }, message) => ({ message, start: Math.max(start, 0) + bom, end: end + bom, text: content });
    parentPort.postMessage({
      index,
      crashed,
      fatal: messages.find(({ fatal }) => fatal)?.message,
      reports: messages
        .filter(({ ruleId, message }) => ruleId && !message.startsWith("Definition for rule"))
        .map(({ ruleId, message, line, column, endLine, endColumn, fix, suggestions }) => ({
          rule: plugin ? ruleId.slice(prefix.length + 1) : ruleId,
          // A Rust string cannot hold half an emoji, so the port writes its number
          message: message.replace(/\p{Surrogate}/gu, (half) => `\\u${half.charCodeAt(0).toString(16)}`),
          line: Math.max(line, 1), column, ...(endLine !== undefined && realEnd(text, { endLine, endColumn })),
          fix: fix ? edit(fix) : null,
          suggestions: (suggestions ?? []).map((suggestion) => edit(suggestion.fix, suggestion.desc)),
        })),
    });
  }
}

async function runOriginal(name, rules, options, files, folder) {
  const results = [];
  // Some originals look for files from the folder that ESLint was started in. Workers take it over
  process.chdir(folder);
  const shares = Math.max(1, Math.min(Number(process.env.ESLINT_PARITY_THREADS ?? availableParallelism() / 2), Math.ceil(files.length / 40)));
  await Promise.all(Array.from({ length: shares }, (_, share) => new Promise((done, fail) => {
    const worker = new Worker(import.meta.filename, { workerData: { name, rules, options, files, folder, share, shares }, resourceLimits: { maxOldGenerationSizeMb: 8192 } });
    worker.on("message", (result) => (results[result.index] = result));
    worker.on("error", fail);
    worker.on("exit", done);
  })));
  return results;
}

function runPort(plugin, rules, options, files, folder) {
  const config = join(ROOT, "out", `target-config-${process.pid}.json`);
  const configName = PLUGIN_NAMES[plugin] ?? plugin;
  writeFileSync(config, JSON.stringify({
    plugins: [configName], categories: {}, options: { eslintParity: true },
    rules: Object.fromEntries(rules.map((rule) => [`${configName}/${rule}`, ["error", ...options]])),
  }));
  const run = spawnSync(join(ROOT, "../../target/debug/eslint_parity_files"), [config, folder], { input: files.join("\n"), encoding: "utf8", maxBuffer: 1 << 30 });
  if (run.status !== 0) throw new Error(`eslint_parity_files failed: ${run.stderr}`);
  return run.stdout.trimEnd().split("\n").map((line) => JSON.parse(line));
}

/** Writes an edit in one form, because `a` → `ab` and an insertion of `b` give the same file. */
function normalize({ message, start, end, text }, source, toOffset) {
  let from = toOffset(start);
  let to = toOffset(end);
  while (from < to && text.length > 0 && source[from] === text[0]) (from++, text = text.slice(1));
  while (from < to && text.length > 0 && source[to - 1] === text.at(-1)) (to--, text = text.slice(0, -1));
  // An insertion next to the same characters can stand at several places. Take the last one.
  while (from === to && text.length > 0 && source[to] === text[0]) (text = text.slice(1) + text[0], from++, to++);
  while (text.length === 0 && from < to && source[to] === source[from]) (from++, to++);
  return `${message ?? ""}|${from}-${to}|${text}`;
}

function describe(report, source, toOffset) {
  const end = report.endLine ? `-${report.endLine}:${report.endColumn}` : "";
  return {
    rule: report.rule,
    start: `${report.line}:${report.column}`,
    end,
    rest: JSON.stringify([report.message, report.fix && normalize({ ...report.fix, message: undefined }, source, toOffset), report.suggestions.map((edit) => normalize(edit, source, toOffset))]),
  };
}

/** Reports of one side that the other side lacks. The same report can occur twice. */
function subtract(from, other) {
  const left = new Map();
  for (const key of other) left.set(key, (left.get(key) ?? 0) + 1);
  return from.filter((key) => {
    const count = left.get(key) ?? 0;
    if (count > 0) left.set(key, count - 1);
    return count === 0;
  });
}

function compareFile(file, folder, want, got) {
  const source = readTarget(file);
  const bytes = Buffer.from(source);
  const isAscii = bytes.length === source.length;
  // The Rust side counts bytes, ESLint counts UTF-16 units
  const fromBytes = (offset) => (isAscii ? offset : bytes.subarray(0, offset).toString().length);
  const wanted = want.reports.map((report) => describe(report, source, (offset) => offset));
  // Some originals give no end, so ours is not compared there
  const openEnded = new Set(wanted.filter(({ end }) => !end).map(({ rule, start }) => `${rule} ${start}`));
  const keyOf = ({ rule, start, end, rest }) => `${rule} ${relative(folder, file)}:${start}${openEnded.has(`${rule} ${start}`) ? "" : end} ${rest}`;
  const actual = got.reports.map((report) => describe(report, source, fromBytes)).filter(({ rule }) => !want.crashed.includes(rule));
  const [wantedKeys, actualKeys] = [wanted.map(keyOf), actual.map(keyOf)];
  return { missing: subtract(wantedKeys, actualKeys), extra: subtract(actualKeys, wantedKeys) };
}

async function main() {
  const { values: only } = parseArgs({ options: { target: { type: "string" }, package: { type: "string" }, rule: { type: "string" }, shard: { type: "string", default: "0/1" }, options: { type: "string", default: "[]" }, folder: { type: "string" } } });
  const options = JSON.parse(only.options);
  const [shard, shards] = only.shard.split("/").map(Number);
  const originals = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
  const targets = only.folder
    ? [{ name: basename(only.folder), folder: only.folder }]
    : JSON.parse(readFileSync(join(ROOT, "out/targets.json"), "utf8")).filter(({ name }) => !only.target || name === only.target);
  mkdirSync(join(ROOT, "out/target-differences"), { recursive: true });
  const packages = [];
  for (const [name, { plugin }] of Object.entries(originals)) {
    if (only.package && only.package !== name) continue;
    const rules = (await portedRules(name, plugin)).filter((rule) => !only.rule || rule === only.rule);
    if (rules.length > 0) packages.push({ name, plugin, rules });
  }
  console.log(`${packages.reduce((sum, { rules }) => sum + rules.length, 0)} rules, ${targets.length} targets`);

  const totals = { files: 0, skipped: 0, reports: 0, onlyOneParses: 0, crashes: 0, differences: 0, clean: 0, "clean differ": 0, reported: 0, "reported differ": 0 };
  const byRule = {};
  for (const [position, { name: target, private: isPrivate, folder: copy = join(ROOT, "out/targets", target) }] of targets.entries()) {
    // `process.cwd()` never has a link in it, and a worktree can link to the copies of another one
    const folder = realpathSync(copy);
    const { files: all, skipped } = filesOf(folder);
    const files = all.filter((_, index) => index % shards === shard);
    const row = { ...Object.fromEntries(Object.keys(totals).map((key) => [key, 0])), files: files.length, skipped };
    const found = [];
    const runs = packages.flatMap((entry) => Array.from({ length: Math.ceil(files.length / BATCH) }, (_, batch) => ({ ...entry, batch: files.slice(batch * BATCH, (batch + 1) * BATCH) })));
    for (const { name, plugin, rules, batch } of runs) {
      const [want, got] = [await runOriginal(name, rules, options, batch, folder), runPort(plugin, rules, options, batch, folder)];
      // An old binary does not know a new rule and then lints nothing, which looks like a parse error
      const refused = got.find(({ config }) => config);
      if (refused) throw new Error(`Oxlint refuses the config of ${name}, build \`eslint_parity_files\` again: ${refused.config}`);
      batch.forEach((file, index) => {
        if (got[index].panic !== undefined) {
          row.differences++;
          found.push({ package: name, file: relative(folder, file), panic: got[index].panic });
          return;
        }
        // Neither linter runs a rule on a file that it cannot parse
        if (want[index].fatal || !got[index].reports) {
          if (Boolean(want[index].fatal) !== !got[index].reports) {
            row.onlyOneParses++;
            found.push({ package: name, file: relative(folder, file), original: want[index].fatal ?? "parses", port: got[index].reports ? "parses" : got[index] });
          }
          return;
        }
        row.reports += want[index].reports.length;
        row.crashes += want[index].crashed.length;
        const { missing, extra } = compareFile(file, folder, want[index], got[index]);
        row.differences += missing.length + extra.length;
        if (want[index].crashed.length === 0) {
          const kind = want[index].reports.length === 0 ? "clean" : "reported";
          row[kind]++;
          if (missing.length + extra.length > 0) row[`${kind} differ`]++;
        }
        for (const key of [...missing, ...extra]) {
          const rule = `${name}/${key.slice(0, key.indexOf(" "))}`;
          byRule[rule] = (byRule[rule] ?? 0) + 1;
        }
        found.push(...missing.map((key) => ({ package: name, missing: key })), ...extra.map((key) => ({ package: name, extra: key })));
      });
    }
    writeFileSync(join(ROOT, "out/target-differences", `${target}.json`), JSON.stringify(found, null, 1));
    for (const key of Object.keys(totals)) totals[key] += row[key];
    console.log(`${(isPrivate ? `private ${position + 1}` : target).padEnd(40)} ${Object.entries(row).map(([key, value]) => `${key} ${value}`).join("  ")}`);
  }
  console.log(`total ${Object.entries(totals).map(([key, value]) => `${key} ${value}`).join("  ")}`);
  for (const [rule, count] of Object.entries(byRule).sort(([, a], [, b]) => b - a)) console.log(`  ${rule}: ${count}`);
  // A rule that is known to differ only shows its counts
  const isKnown = (rule) => Object.entries(originals).some(([name, { neverEqual = [] }]) => neverEqual.some((other) => rule === `${name}/${other}`));
  const known = Object.entries(byRule).filter(([rule]) => isKnown(rule)).reduce((sum, [, count]) => sum + count, 0);
  process.exitCode = totals.differences === known ? 0 : 1;
}

await (isMainThread ? main() : runOriginalShare(workerData));
