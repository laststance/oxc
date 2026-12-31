/**
 * Measures the fork against upstream Oxlint, Biome and Rslint, with the rules that they have in common.
 *
 * Every linter gets one folder with only the source files of a target, and a config with only the
 * rules of `other-linters/rules.json`. `find-rules.mjs` writes that list and proves each rule in each
 * linter. No linter formats, sorts imports, keeps a cache or looks for another config, and each prints
 * little more than a summary. They take turns, so load on the machine hits all of them alike.
 *
 * Without `--with` it makes one comparison with the rules that all four have, and one for each other
 * linter with the rules that only these two need to have.
 *
 * Rules of the same name are not the same code, so the number of reports differs. The script prints it
 * for each linter, and names the rules that differ the most. Two things would make it differ for no
 * reason, so they are gone from the copy: files that one of the linters cannot parse, and the comments
 * that turn off rules, which Biome does not read.
 *
 * `--rules types` measures the rules that read types. They need the `tsconfig.json` files and the
 * installed packages, so give it a checkout with `--path`. It only links to the packages.
 *
 * Lower is better in every column. `start` is the time for one empty file. `OPEN` means that the
 * ranges of the two overlap, so the run does not tell which one is faster.
 *
 * Usage: node benchmark-others.mjs --upstream <binary> [--oxlint <binary>] [--target <name> | --path <checkout>]
 *        [--rules syntax|types] [--with all|upstream|biome|rslint] [--runs 10] [--threads <n>] [--differences 8]
 */
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { availableParallelism, cpus, loadavg } from "node:os";
import { basename, dirname, join, relative, resolve } from "node:path";
import { performance } from "node:perf_hooks";
import { parseArgs } from "node:util";
import { LINTERS, childTimeFile, environmentOf } from "./other-linters/linters.mjs";
import { filesOf } from "./target-files.mjs";

const ROOT = import.meta.dirname;
const { values: options } = parseArgs({ options: {
  upstream: { type: "string" },
  oxlint: { type: "string", default: join(ROOT, "../../target/release/oxlint") },
  target: { type: "string", default: "laststance.io" },
  path: { type: "string" },
  rules: { type: "string", default: "syntax" },
  with: { type: "string", default: "all,upstream,biome,rslint" },
  runs: { type: "string", default: "10" },
  threads: { type: "string" },
  differences: { type: "string", default: "8" },
} });
if (!options.upstream) throw new Error("Pass the unmodified CLI with --upstream <binary>");
const BINARIES = { ours: resolve(options.oxlint), upstream: resolve(options.upstream), biome: LINTERS.biome.binary, rslint: LINTERS.rslint.binary };
const withTypes = options.rules === "types";
const root = options.path ? resolve(options.path) : join(ROOT, "out/targets", options.target);
if (!existsSync(root)) throw new Error(`no target ${options.target}, run clone-targets.mjs`);
const target = basename(root);

const { versions, rules: known } = JSON.parse(readFileSync(join(ROOT, "other-linters/rules.json"), "utf8"));
for (const [name, linter] of Object.entries(LINTERS)) {
  const version = linter.version(BINARIES[name]);
  if (version !== versions[name]) throw new Error(`rules.json is from ${name} ${versions[name]}, this is ${version}. Run find-rules.mjs`);
}

/**
 * The rules that some linters have in common.
 *
 * Upstream and Biome have one rule where ESLint and typescript-eslint have two of the same name. The
 * others then get only the one for TypeScript, because nobody turns on both.
 */
function commonRules(others) {
  const common = known.filter((entry) => Boolean(entry.types) === withTypes && others.every((name) => entry[name]));
  const names = new Set(common.map(({ rule }) => rule));
  return common.filter(({ rule }) => !rule.startsWith("eslint/") || !names.has(rule.replace("eslint/", "typescript/")));
}

// A folder with nothing but the source files, and the config of each linter next to it
const place = join(ROOT, "out/benchmark-others", target);
const source = join(place, "source");
const empty = join(place, "empty");
rmSync(place, { recursive: true, force: true });
for (const folder of [source, empty, join(place, "home")]) mkdirSync(folder, { recursive: true });
writeFileSync(join(empty, "empty.ts"), "");
// Oxlint and Rslint leave out what git ignores, and `out/` is ignored
spawnSync("git", ["init", "-q", place]);
let { files } = filesOf(root);
const DISABLE = /\b(eslint|oxlint|biome|rslint)-(?=disable|enable|ignore)/g;
for (const file of files) {
  const copy = join(source, relative(root, file));
  mkdirSync(dirname(copy), { recursive: true });
  // The text keeps its length, so nothing else in the file moves
  writeFileSync(copy, readFileSync(file, "utf8").replaceAll(DISABLE, "$1_"));
}
if (withTypes) {
  const projectFiles = execFileSync("git", ["-C", root, "ls-files", "-z", "*.json"], { encoding: "utf8" }).split("\0").filter((file) => file && existsSync(join(root, file)));
  for (const file of projectFiles) {
    mkdirSync(dirname(join(source, file)), { recursive: true });
    cpSync(join(root, file), join(source, file));
  }
  // A package of a workspace has a folder of its own
  for (const folder of new Set([".", ...projectFiles.map((file) => dirname(file))])) {
    const packages = join(root, folder, "node_modules");
    if (existsSync(packages) && existsSync(join(source, folder))) symlinkSync(packages, join(source, folder, "node_modules"));
  }
  // Oxlint follows a link, and only git tells it that packages are not part of the project
  writeFileSync(join(place, ".gitignore"), "node_modules\n");
}

/** macOS and GNU `time` print the largest memory of a process in another way. Only macOS counts instructions. */
const TIME = process.platform === "darwin"
  ? { flag: "-l", peak: /(\d+)\s+maximum resident set size/, unit: 1, user: /([\d.]+) user/, system: /([\d.]+) sys/ }
  : { flag: "-v", peak: /Maximum resident set size \(kbytes\): (\d+)/, unit: 1024, user: /User time \(seconds\): ([\d.]+)/, system: /System time \(seconds\): ([\d.]+)/ };
const INSTRUCTIONS = /(\d+)\s+instructions retired/;

/**
 * Runs one linter once.
 *
 * @param folder - What it lints: `source`, or `empty` for the time that it needs to start.
 * @param counts - Whether a process that it starts writes its instructions to a file. That costs time.
 * @returns Seconds, CPU seconds of all its processes, MB of the largest one, and what its summary says.
 */
function run(name, args, folder, counts = false) {
  const linter = LINTERS[name];
  const env = environmentOf(name, place, { threads: options.threads, withTypes, counts });
  const start = performance.now();
  const { stdout, stderr, status } = spawnSync("/usr/bin/time", [TIME.flag, BINARIES[name], ...args, ...(options.threads ? linter.threadArgs?.(options.threads) ?? [] : []), ...linter.quiet, folder], { cwd: place, env, encoding: "utf8", maxBuffer: 1 << 28 });
  const wall = (performance.now() - start) / 1000;
  const summary = linter.summaryOf(stdout, stderr);
  // Every linter prints how many files it linted. Without that line it stopped before it was done
  if (status === null || status > 1 || !(summary.files > 0)) throw new Error(`${name} failed with ${status}: ${stdout.slice(0, 2000)}${stderr.slice(0, 2000)}`);
  const number = (pattern) => Number(pattern.exec(stderr)?.[1]);
  return { ...summary, wall, cpu: number(TIME.user) + number(TIME.system), memory: (number(TIME.peak) * TIME.unit) / 2 ** 20, instructions: number(INSTRUCTIONS) / 1e9 };
}

/** @returns Billions of instructions of a linter with the process that it starts, from runs that are not timed. */
function instructionsOf(name, args) {
  const linter = LINTERS[name];
  return median([1, 2, 3].map(() => {
    const own = run(name, linter.countingArgs?.(args, place) ?? args, source, true).instructions;
    return own + Number(INSTRUCTIONS.exec(readFileSync(childTimeFile(place), "utf8"))[1]) / 1e9;
  }));
}

/** Lints once with every report printed. */
function detailsOf(name, args) {
  const linter = LINTERS[name];
  const { stdout, stderr } = spawnSync(BINARIES[name], [...args, ...linter.detailed, source], { cwd: place, env: environmentOf(name, place, { threads: options.threads, withTypes }), encoding: "utf8", maxBuffer: 1 << 29 });
  try {
    return linter.reportsOf(stdout);
  } catch (cause) {
    throw new Error(`${name} failed: ${stdout.slice(0, 1000)}${stderr.slice(0, 1000)}`, { cause });
  }
}

const median = (values) => {
  const sorted = [...values].sort((a, b) => a - b);
  return (sorted[Math.floor((sorted.length - 1) / 2)] + sorted[Math.ceil((sorted.length - 1) / 2)]) / 2;
};

/** Takes the files out of the folder that a linter cannot parse, because it runs no rule on them. */
function removeUnparsed() {
  const unparsed = {};
  for (const [name, linter] of Object.entries(LINTERS)) {
    const names = new Set(known.filter((entry) => Boolean(entry.types) === withTypes).flatMap((entry) => name === "ours" || entry[name] ? linter.namesOf(entry) : []));
    const args = linter.setUp(place, [...names], withTypes);
    unparsed[name] = new Set(detailsOf(name, args).filter(({ rule, file }) => /\.[cm]?[jt]sx?$/.test(file) && !names.has(rule)).map(({ file }) => file.slice(file.indexOf("source/") + "source/".length)));
  }
  for (const file of new Set(Object.values(unparsed).flatMap((list) => [...list]))) rmSync(join(source, file), { force: true });
  files = files.filter((file) => existsSync(join(source, relative(root, file))));
  console.log(`left out, because a linter cannot parse them: ${Object.entries(unparsed).map(([name, list]) => `${list.size} files of ${name}`).join(", ")}`);
}

const namesIn = (name, entries) => [...new Set(entries.flatMap((entry) => LINTERS[name].namesOf(entry)))];

/**
 * Counts what each linter reports for each rule.
 *
 * One rule of a linter can stand for several originals, like `noEmptyBlockStatements` of Biome. Those
 * share one row, because nobody can tell for which of them it reported.
 */
function countReports(names, rules, args) {
  const rows = [];
  for (const entry of rules) {
    const isShared = ({ entries }) => names.some((name) => namesIn(name, entries).some((rule) => LINTERS[name].namesOf(entry).includes(rule)));
    const shared = rows.filter(isShared);
    for (const row of shared) rows.splice(rows.indexOf(row), 1);
    rows.push({ entries: [...shared.flatMap(({ entries }) => entries), entry] });
  }
  const counts = Object.fromEntries(names.map((name) => [name, Map.groupBy(detailsOf(name, args[name]), ({ rule }) => rule)]));
  return rows.map(({ entries }) => ({ entries, counts: names.map((name) => namesIn(name, entries).reduce((sum, rule) => sum + (counts[name].get(rule)?.length ?? 0), 0)) }));
}

const show = ({ entries, counts }) => `    ${entries.map(({ rule }) => rule).join(" + ").padEnd(60)} ${counts.map((count) => String(count).padStart(6)).join(" ")}`;

/**
 * A rule with this many reports in one linter and none in another does no common work on a target,
 * whatever it did for the programs of `find-rules.mjs`.
 */
const NO_COMMON_WORK = 20;

/** Runs all linters in turns, and checks that each did the same work every time. */
function measure(names, args) {
  const runs = Object.fromEntries(names.map((name) => [name, []]));
  // One run each to fill the file cache, then keep nothing from it
  for (const name of names) run(name, args[name], source);
  for (let index = 0; index < Number(options.runs); index++) {
    // Another one goes first each time, so none always runs on a warmer machine
    for (let turn = 0; turn < names.length; turn++) {
      const name = names[(index + turn) % names.length];
      runs[name].push({ ...run(name, args[name], source), start: run(name, args[name], empty).wall });
    }
  }
  for (const name of names) {
    const work = new Set(runs[name].map(({ files, reports }) => `${files} files with ${reports} reports`));
    if (work.size !== 1) throw new Error(`${name} did other work in each run: ${[...work].join(", ")}`);
  }
  return Object.fromEntries(names.map((name) => {
    const of = (metric) => median(runs[name].map((entry) => entry[metric]));
    const walls = runs[name].map(({ wall }) => wall);
    const instructions = process.platform === "darwin" && LINTERS[name].startsProcess({ withTypes }) ? instructionsOf(name, args[name]) : of("instructions");
    return [name, { ...runs[name][0], wall: of("wall"), fastest: Math.min(...walls), slowest: Math.max(...walls), cpu: of("cpu"), start: of("start"), memory: of("memory"), instructions }];
  }));
}

/** Compares our CLI with one or more linters, with the rules that all of them have, and prints it. */
function compare(others) {
  const names = ["ours", ...others];
  const setUp = (entries) => Object.fromEntries(names.map((name) => [name, LINTERS[name].setUp(place, namesIn(name, entries), withTypes)]));
  const candidates = commonRules(others);
  const all = countReports(names, candidates, setUp(candidates));
  const isCommon = ({ counts }) => Math.min(...counts) > 0 || Math.max(...counts) < NO_COMMON_WORK;
  const rows = all.filter(isCommon);
  const rules = rows.flatMap(({ entries }) => entries);
  const inherited = rules.filter((entry) => entry.inherited).length;
  console.log(`\nours against ${others.join(", ")}: ${rules.length} rules, ${rules.length - inherited} of them ported and ${inherited} from upstream`);
  if (all.length > rows.length) console.log(`  left out, because one of them reports nothing (${names.join(", ")}):\n${all.filter((row) => !isCommon(row)).map(show).join("\n")}`);

  const load = loadavg()[0];
  const results = measure(names, setUp(rules));
  console.log(`  load ${load.toFixed(1)} → ${loadavg()[0].toFixed(1)}`);
  for (const [name, result] of Object.entries(results)) {
    console.log(`  ${name.padEnd(9)} median ${result.wall.toFixed(3)} s (${result.fastest.toFixed(3)}–${result.slowest.toFixed(3)})  CPU ${result.cpu.toFixed(2)} s  instructions ${result.instructions.toFixed(1)} G  start ${result.start.toFixed(3)} s  memory ${result.memory.toFixed(0)} MB  ${result.files} files  ${result.reports} reports  ${result.threads ?? options.threads ?? availableParallelism()} threads`);
  }
  if (new Set(Object.values(results).map((result) => result.files)).size > 1) console.log("  NOT FAIR: the linters did not lint the same files");
  const { ours } = results;
  for (const name of others) {
    const result = results[name];
    // Ranges that touch do not tell which one is faster
    const verdict = result.fastest > ours.slowest ? "WIN " : result.slowest < ours.fastest ? "LOSE" : "OPEN";
    const times = (metric) => (result[metric] / ours[metric]).toFixed(2);
    console.log(`  ${verdict} against ${name}: it takes ${times("wall")} times the time of ours, ${times("cpu")} times the CPU time, ${times("instructions")} times the instructions${verdict === "OPEN" ? ", and the ranges overlap" : ""}`);
  }
  const spread = ({ counts }) => Math.max(...counts) - Math.min(...counts);
  const different = rows.filter((row) => spread(row) > 0).sort((a, b) => spread(b) - spread(a));
  console.log(`  ${rows.length - different.length} rules report the same amount in all, ${different.length} do not. The largest differences (${names.join(", ")}):\n${different.slice(0, Number(options.differences)).map(show).join("\n")}`);
}

console.log(`${target}: ${files.length} files, rules ${withTypes ? "with" : "without"} types, ${options.runs} runs, ${cpus()[0].model}, ${availableParallelism()} cores`);
console.log(Object.entries(versions).map(([name, version]) => `${name} ${version}`).join(", "));
removeUnparsed();
for (const group of options.with.split(",")) compare(group === "all" ? ["upstream", "biome", "rslint"] : [group]);
