/**
 * Runs every ported rule and its original over real repositories, and compares each report with its
 * position, message, fix and suggestions.
 *
 * Usage: node compare-targets.mjs [--target <name>] [--package <npm name>] [--rule <name>] [--shard <k>/<n>] [--types only|no] [--options <JSON list>]
 *
 * Rules that read types only run on a target with a `tsconfig.json`. Both linters read the same
 * folder: with its packages if somebody installed them, and with the same unresolved types if not.
 * `outside` counts files that no `tsconfig.json` includes, which the original refuses. `otherTypes`
 * counts files that use a global which only an assignment in JavaScript declares. `askedBefore` and
 * `unionOrder` count reports of rules with types that differ, although the original agrees if it is asked in
 * another way, see `findExplained`. `requireAlias` counts the ones that only name a type in another way, because
 * TypeScript 6 has the error type for a member of a missing module, and version 7 has `any`.
 * With `--folder <path>` it reads that git folder instead of the copies, as `early-errors.mjs` asks.
 *
 * `clean` counts the files in which the original reports nothing, and `clean differ` the ones of them
 * that differ. `reported` and `reported differ` do the same for the other files. `--options` holds
 * the options of each rule, so use it with `--rule`.
 *
 * It reads the copies that `clone-targets.mjs` made in `out/targets/`. Some of them are private code,
 * so it prints counts and rule names only. Every difference is in `out/target-differences/`, which
 * git ignores.
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import { basename, join, relative } from "node:path";
import { parseArgs } from "node:util";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import ts from "typescript";
import { NEEDS_ESLINT_9, aliasesMemberOfRequire, realEnd, reportOfThrow } from "./lint-original.mjs";
import { loadRules } from "./original-rules.mjs";
import { PLUGIN_NAMES } from "./runner-case.mjs";
import { filesOf, needsTypes, prefixOf } from "./target-files.mjs";

const ROOT = import.meta.dirname;
/** Files per run. All reports of one run have to fit in a string. */
const BATCH = 250;
/** Threads of the original with types. Each one holds the whole TypeScript program. */
const TYPED_SHARES = 3;

/**
 * Rules that have a port here. A rule of upstream Oxlint is not meant to be equal.
 *
 * @param typed - Whether to give the rules that read types, or the others.
 */
async function portedRules(name, plugin, typed) {
  const { rules } = await loadRules(name);
  return Object.keys(rules).filter((rule) => needsTypes(plugin, rule) === typed);
}

/** ESLint does not know `oxlint-` comments. The runner changes them the same way, so both read one text. */
const readTarget = (file) => readFileSync(file, "utf8").replace(/oxlint-(?=disable|enable)/g, "oxlint_");

/**
 * Finds the globals that TypeScript 6 only knows from an assignment in a `.js` file.
 *
 * `process.env.PORT = 1` declares `process` for the whole project if `@types/node` is missing.
 * TypeScript 7 dropped that, so files that use the name have other types.
 */
function globalsByAssignment(program, ts) {
  const checker = program.getTypeChecker();
  const names = program.getSourceFiles().flatMap((file) => [...(file.jsGlobalAugmentations?.keys() ?? [])]);
  return [...new Set(names)].filter((name) => {
    const declarations = checker.resolveName(name, undefined, ts.SymbolFlags.Value, false)?.declarations ?? [];
    return declarations.every((declaration) => ts.isSourceFileJS(declaration.getSourceFile()));
  });
}

/** Gives TypeScript 6 the option `stableTypeOrdering`, which names the parts of a union in the order of version 7. */
function orderTypesAsVersion7(ts) {
  const { setCompilerOptions } = ts.server.Project.prototype;
  ts.server.Project.prototype.setCompilerOptions = function (options) {
    return setCompilerOptions.call(this, options && { ...options, stableTypeOrdering: true });
  };
}

/** Lints a share of the files with the original. Runs in a worker thread. */
async function runOriginalShare({ name, rules, typed, options, files, folder, share, shares, isAlone, isStable }) {
  const { Linter } = await import(NEEDS_ESLINT_9.has(name) ? "eslint-9" : "eslint");
  const typescriptParser = await import("@typescript-eslint/parser");
  const { plugin } = await loadRules(name);
  const prefix = prefixOf(name);
  // This rule reports nothing. It is the only way to the program that the other rules read.
  let program;
  const readProgram = { create: ({ sourceCode }) => ((program = sourceCode.parserServices.program), {}) };
  const globals = new WeakMap();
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
  }, ...(typed ? [{
    files: ["**/*.*"],
    plugins: { comparison: { rules: { "read-program": readProgram } } },
    rules: { "comparison/read-program": "error" },
    languageOptions: { parser: typescriptParser, parserOptions: { projectService: true, tsconfigRootDir: folder } },
  }] : [])];
  const all = configFor(rules);
  let linter = new Linter({ cwd: folder });
  if (isStable) orderTypesAsVersion7(ts);
  for (let index = share; index < files.length; index += shares) {
    const text = readTarget(files[index]);
    if (isAlone) {
      typescriptParser.clearCaches();
      linter = new Linter({ cwd: folder });
    }
    const lint = (config) => linter.verify(text, config, { filename: files[index] });
    const crashed = [];
    let messages;
    program = undefined;
    try {
      messages = lint(all);
    } catch {
      // Finds the rule that throws, and keeps the reports of the others
      messages = rules.flatMap((rule) => {
        try {
          return lint(configFor([rule]));
        } catch (error) {
          const report = reportOfThrow(rule, error);
          if (report) return { ...report, ruleId: plugin ? `${prefix}/${rule}` : rule };
          crashed.push(rule);
          return [];
        }
      });
    }
    const bom = text.startsWith("\uFEFF") ? 1 : 0;
    // `unicode-bom` starts at -1 to remove the mark, so the mark counts before the clamp
    const edit = ({ range: [start, end], text: content }, message) => ({ message, start: Math.max(start + bom, 0), end: end + bom, text: content });
    if (program && !globals.has(program)) globals.set(program, globalsByAssignment(program, ts));
    parentPort.postMessage({
      index,
      crashed,
      hasOtherTypes: Boolean(program) && globals.get(program).some((name) => new RegExp(`(?<![\\w$.])${name}(?![\\w$])`).test(text)),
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

/**
 * @param again.isAlone - Whether to forget all types in front of each file.
 * @param again.isStable - Whether to name the parts of a union in the order of TypeScript 7.
 */
async function runOriginal({ name, rules, typed }, options, files, folder, again = {}) {
  const results = [];
  // Some originals look for files from the folder that ESLint was started in. Workers take it over
  process.chdir(folder);
  const shares = Math.max(1, Math.min(Number(process.env.ESLINT_PARITY_THREADS ?? (typed ? TYPED_SHARES : availableParallelism() / 2)), Math.ceil(files.length / 40)));
  await Promise.all(Array.from({ length: shares }, (_, share) => new Promise((done, fail) => {
    const worker = new Worker(import.meta.filename, { workerData: { name, rules, typed, options, files, folder, share, shares, ...again }, resourceLimits: { maxOldGenerationSizeMb: 8192 } });
    worker.on("message", (result) => (results[result.index] = result));
    worker.on("error", fail);
    worker.on("exit", done);
  })));
  return results;
}

function runPort({ plugin, rules, typed }, options, files, folder) {
  const config = join(ROOT, "out", `target-config-${process.pid}.json`);
  const configName = PLUGIN_NAMES[plugin] ?? plugin;
  writeFileSync(config, JSON.stringify({
    plugins: [configName], categories: {}, options: { eslintParity: true },
    rules: Object.fromEntries(rules.map((rule) => [`${configName}/${rule}`, ["error", ...options]])),
  }));
  const run = spawnSync(join(ROOT, "../../target/debug/eslint_parity_files"), [config, folder, ...(typed ? ["--types"] : [])], { input: files.join("\n"), encoding: "utf8", maxBuffer: 1 << 30 });
  rmSync(config);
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

/**
 * Writes the types in a message in one form.
 *
 * TypeScript 6 and 7 name the parts of a union, and some properties of an object, in another order. They
 * also cut a long type off at another place. So this sorts the words of such a type, and leaves out one
 * that is long or cut.
 */
function normalizeTypes(message) {
  const LONGEST = 140;
  return message.replace(/`([^`]*)`|(?<=type )'(.*)'(?= )/g, (quoted, inBackticks, inQuotes) => {
    const type = inBackticks ?? inQuotes;
    if (type.length > LONGEST || type.includes("...")) return "<long type>";
    return /\{ | \| /.test(type) ? type.split(/[^\w$".-]+/).filter(Boolean).sort().join(" ") : quoted;
  });
}

function describe(report, source, toOffset) {
  const end = report.endLine ? `-${report.endLine}:${report.endColumn}` : "";
  return {
    rule: report.rule,
    start: `${report.line}:${report.column}`,
    end,
    rest: JSON.stringify([normalizeTypes(report.message), report.fix && normalize({ ...report.fix, message: undefined }, source, toOffset), report.suggestions.map((edit) => normalize(edit, source, toOffset))]),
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

/** One table for the whole file, because a large file can have ten thousand reports. */
function unitsByByte(source) {
  const size = Buffer.byteLength(source);
  if (size === source.length) return (offset) => offset;
  const units = new Uint32Array(size + 1).fill(source.length);
  let byte = 0;
  let unit = 0;
  for (const character of source) {
    const width = Buffer.byteLength(character);
    units.fill(unit, byte, byte + width);
    byte += width;
    unit += character.length;
  }
  return (offset) => units[offset];
}

function compareFile(file, folder, want, got) {
  const source = readTarget(file);
  // The Rust side counts bytes, ESLint counts UTF-16 units
  const fromBytes = unitsByByte(source);
  const wanted = want.reports.map((report) => describe(report, source, (offset) => offset));
  // Some originals give no end, so ours is not compared there
  const openEnded = new Set(wanted.filter(({ end }) => !end).map(({ rule, start }) => `${rule} ${start}`));
  const keyOf = ({ rule, start, end, rest }) => `${rule} ${relative(folder, file)}:${start}${openEnded.has(`${rule} ${start}`) ? "" : end} ${rest}`;
  const actual = got.reports.map((report) => describe(report, source, fromBytes)).filter(({ rule }) => !want.crashed.includes(rule));
  const [wantedKeys, actualKeys] = [wanted.map(keyOf), actual.map(keyOf)];
  return { missing: subtract(wantedKeys, actualKeys), extra: subtract(actualKeys, wantedKeys) };
}

/**
 * Finds the differences that say nothing about a rule, because the original contradicts itself.
 *
 * The types of TypeScript 6 depend on what it was asked before. `const { pick = (a) => a } = props` has an `a`
 * of the type `any` after `no-unsafe-class-instance-assignment` asked about `props`, and the type of `props`
 * without that. The parts of a union have the order in which TypeScript 6 met them. So this asks the original for
 * one rule and one file, with nothing before it, and then once more with the order of TypeScript 7. What is left in a
 * file with `const a = require("b").c` counts too, if both report the same places and only the messages differ.
 *
 * `main` calls it for rules with types, and only for files that differ, since each question loads a project.
 *
 * @param open - `{ index, missing, extra }` of each file that differs.
 * @returns The heading in the table for each explained pair of file and rule.
 */
async function findExplained(entry, options, batch, folder, got, open) {
  const explained = new Map();
  const ruleOf = (key) => key.slice(0, key.indexOf(" "));
  for (const rule of new Set(open.flatMap(({ missing, extra }) => [...missing, ...extra].map(ruleOf)))) {
    let left = open.filter(({ missing, extra }) => [...missing, ...extra].some((key) => ruleOf(key) === rule)).map(({ index }) => index);
    for (const [heading, isStable] of [["askedBefore", false], ["unionOrder", true]]) {
      if (left.length === 0) break;
      const again = await runOriginal({ ...entry, rules: [rule] }, options, left.map((index) => batch[index]), folder, { isAlone: true, isStable });
      left = left.filter((index, position) => {
        const { missing, extra } = compareFile(batch[index], folder, again[position], { reports: got[index].reports.filter((report) => report.rule === rule) });
        const isExplained = !again[position].fatal && again[position].crashed.length === 0 && missing.length + extra.length === 0;
        if (isExplained) explained.set(`${index} ${rule}`, heading);
        return !isExplained;
      });
    }
    const withoutMessage = (key) => key.replace(/ \["(?:[^"\\]|\\.)*",/, " [");
    for (const { index, missing, extra } of open.filter((file) => left.includes(file.index))) {
      const [wanted, actual] = [missing, extra].map((keys) => keys.filter((key) => ruleOf(key) === rule).map(withoutMessage));
      const isSamePlaces = subtract(wanted, actual).length + subtract(actual, wanted).length === 0;
      if (isSamePlaces && aliasesMemberOfRequire(ts.createSourceFile(batch[index], readTarget(batch[index]), ts.ScriptTarget.Latest, true))) explained.set(`${index} ${rule}`, "requireAlias");
    }
  }
  return explained;
}

async function main() {
  const { values: only } = parseArgs({ options: { target: { type: "string" }, package: { type: "string" }, rule: { type: "string" }, shard: { type: "string", default: "0/1" }, types: { type: "string" }, options: { type: "string", default: "[]" }, folder: { type: "string" } } });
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
    for (const typed of [false, true]) {
      if (only.types === (typed ? "no" : "only")) continue;
      const rules = (await portedRules(name, plugin, typed)).filter((rule) => !only.rule || rule === only.rule);
      if (rules.length > 0) packages.push({ name, plugin, rules, typed });
    }
  }
  console.log(`${packages.reduce((sum, { rules }) => sum + rules.length, 0)} rules, ${targets.length} targets`);

  // TypeScript looks for packages in all folders above a file. Above `out/` it would find our own.
  const outside = mkdtempSync(join(realpathSync(tmpdir()), "eslint-parity-targets-"));
  symlinkSync(join(ROOT, "out/targets"), join(outside, "targets"));
  process.on("exit", () => rmSync(outside, { recursive: true, force: true }));
  const totals = { files: 0, skipped: 0, reports: 0, outside: 0, otherTypes: 0, askedBefore: 0, unionOrder: 0, requireAlias: 0, onlyOneParses: 0, crashes: 0, differences: 0, clean: 0, "clean differ": 0, reported: 0, "reported differ": 0 };
  const byRule = {};
  for (const [position, { name: target, private: isPrivate, folder = join(outside, "targets", target) }] of targets.entries()) {
    const { files: all, skipped } = filesOf(folder);
    const files = all.filter((_, index) => index % shards === shard);
    const row = { ...Object.fromEntries(Object.keys(totals).map((key) => [key, 0])), files: files.length, skipped };
    const found = [];
    const hasProject = existsSync(join(folder, "tsconfig.json"));
    const runs = packages.filter(({ typed }) => !typed || hasProject).flatMap((entry) => {
      // One run of the checker for all files. In parts, it would read the project again each time.
      const size = entry.typed ? files.length : BATCH;
      return Array.from({ length: Math.ceil(files.length / size) }, (_, batch) => ({ entry, batch: files.slice(batch * size, (batch + 1) * size) }));
    });
    // `process.cwd()` never has a link in it, so rules that use it need the real folder. Only the
    // checker has to see the linked one.
    const real = realpathSync(folder);
    for (const { entry, batch: listed } of runs) {
      const { name } = entry;
      const place = entry.typed ? folder : real;
      const batch = listed.map((file) => join(place, relative(folder, file)));
      const [want, got] = [await runOriginal(entry, options, batch, place), runPort(entry, options, batch, place)];
      // An old binary does not know a new rule and then lints nothing, which looks like a parse error
      const refused = got.find(({ config }) => config);
      if (refused) throw new Error(`Oxlint refuses the config of ${name}, build \`eslint_parity_files\` again: ${refused.config}`);
      const compared = [];
      batch.forEach((file, index) => {
        if (/was not found by the project service/.test(want[index].fatal ?? "")) {
          row.outside++;
          return;
        }
        if (want[index].hasOtherTypes && got[index].panic === undefined) {
          row.otherTypes++;
          return;
        }
        if (got[index].panic !== undefined) {
          row.differences++;
          found.push({ package: name, file: relative(place, file), panic: got[index].panic });
          return;
        }
        // Neither linter runs a rule on a file that it cannot parse
        if (want[index].fatal || !got[index].reports) {
          if (Boolean(want[index].fatal) !== !got[index].reports) {
            row.onlyOneParses++;
            found.push({ package: name, file: relative(place, file), original: want[index].fatal ?? "parses", port: got[index].reports ? "parses" : got[index] });
          }
          return;
        }
        row.reports += want[index].reports.length;
        row.crashes += want[index].crashed.length;
        compared.push({ index, ...compareFile(file, place, want[index], got[index]) });
      });
      const open = compared.filter(({ missing, extra }) => missing.length + extra.length > 0);
      const explained = entry.typed && open.length > 0 ? await findExplained(entry, options, batch, place, got, open) : new Map();
      for (const { index, ...sides } of compared) {
        const [missing, extra] = [sides.missing, sides.extra].map((keys) => keys.filter((key) => {
          const heading = explained.get(`${index} ${key.slice(0, key.indexOf(" "))}`);
          if (heading) row[heading]++;
          return !heading;
        }));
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
      }
    }
    writeFileSync(join(ROOT, "out/target-differences", `${target}.json`), JSON.stringify(found, null, 1));
    for (const key of Object.keys(totals)) totals[key] += row[key];
    const packagesOf = !hasProject ? "no tsconfig" : existsSync(join(folder, "node_modules")) ? "packages installed" : "packages missing";
    console.log(`${(isPrivate ? `private ${position + 1}` : target).padEnd(40)} ${packagesOf.padEnd(18)}  ${Object.entries(row).map(([key, value]) => `${key} ${value}`).join("  ")}`);
  }
  console.log(`total ${Object.entries(totals).map(([key, value]) => `${key} ${value}`).join("  ")}`);
  for (const [rule, count] of Object.entries(byRule).sort(([, a], [, b]) => b - a)) console.log(`  ${rule}: ${count}`);
  // A rule that is known to differ only shows its counts
  const isKnown = (rule) => Object.entries(originals).some(([name, { neverEqual = [] }]) => neverEqual.some((other) => rule === `${name}/${other}`));
  const known = Object.entries(byRule).filter(([rule]) => isKnown(rule)).reduce((sum, [, count]) => sum + count, 0);
  process.exitCode = totals.differences === known ? 0 : 1;
}

await (isMainThread ? main() : runOriginalShare(workerData));
