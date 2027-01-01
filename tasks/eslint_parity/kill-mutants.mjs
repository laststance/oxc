/**
 * Searches programs that catch the mutants which `mutants.mjs` missed, and records them as cases.
 *
 * Usage: node kill-mutants.mjs [--programs 5000] [--seed 1] [--jobs <n>]. Run it after `mutants.mjs`.
 *
 * It generates programs like the property test does, and runs each with and without the mutant. That
 * needs no original, so it is fast. The original then says what is right for the few programs it
 * keeps. A mutant that no program catches is either equivalent or needs a case made by hand.
 *
 * A port of a library has cases of its own, which `library-ports.mjs` searches first.
 */
import { spawn } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { addCounterexample } from "./case-files.mjs";
import { kill, portOf } from "./library-ports.mjs";
import { lintWithOriginal } from "./lint-original.mjs";
import { writeSeeds } from "./property-seeds.mjs";
import { differsByParser } from "./reads-as-name.mjs";

const ROOT = import.meta.dirname;
const BINARY = join(ROOT, "out/mutants/bin/eslint_parity_property");
/** A shared helper can serve a hundred rules. The ones with the most cases reach most of it. */
const MOST_RULES = 10;
const { values: flags } = parseArgs({ options: { programs: { type: "string", default: "5000" }, seed: { type: "string", default: "1" }, jobs: { type: "string" } } });
const jobs = Number(flags.jobs ?? Math.ceil(availableParallelism() / 2));

const originals = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const casesOfRule = new Map();
for (const [name, { plugin }] of Object.entries(originals)) {
  for (const line of readFileSync(join(ROOT, "out/expected", `${name.replace("/", "__")}.jsonl`), "utf8").split("\n").filter(Boolean)) {
    const { rule, expected } = JSON.parse(line);
    const key = `${plugin}/${rule}`;
    if (!expected?.reports) continue;
    if (!casesOfRule.has(key)) casesOfRule.set(key, { name, rule, count: 0 });
    casesOfRule.get(key).count++;
  }
}

/** Runs the generator and gives one line per program. A mutant that hangs or aborts ends it early. */
const report = (seedFile, mutant, timeout, env = {}) => new Promise((done) => {
  const child = spawn(BINARY, [seedFile, flags.programs, flags.seed, "--reports"], { env: { ...process.env, ESLINT_PARITY_MUTANT: String(mutant), ...env }, stdio: ["ignore", "pipe", "ignore"] });
  let text = "";
  child.stdout.on("data", (data) => (text += data));
  const timer = setTimeout(() => child.kill("SIGKILL"), timeout);
  child.on("close", () => {
    clearTimeout(timer);
    done(text.split("\n").slice(0, -1));
  });
});

const programAt = (seedFile, index) => new Promise((done) => {
  const child = spawn(BINARY, [seedFile, flags.programs, flags.seed, "--reports", String(index)], { stdio: ["ignore", "pipe", "ignore"] });
  let text = "";
  child.stdout.on("data", (data) => (text += data));
  child.on("close", () => done(JSON.parse(text)));
});

const baselines = new Map();
/** Runs the programs of a rule without a mutant, and notes the mutants whose code they run. */
function baselineOf(rule) {
  if (!baselines.has(rule)) {
    const { name, rule: ruleName } = casesOfRule.get(rule);
    const seedFile = writeSeeds(name, ruleName);
    const start = Date.now();
    const list = join(ROOT, "out/mutants", `reached-by-${rule.replace("/", "-")}.txt`);
    baselines.set(rule, report(seedFile, 0, 1e9, { ESLINT_PARITY_REACHED: list }).then((lines) => {
      // Without an answer for any program, every mutant would look like one that nobody can catch
      if (lines.length === 0) throw new Error(`${BINARY} ${seedFile} stops without a mutant. Set ESLINT_PARITY_SHOW_PANICS=1 to see why`);
      return { seedFile, lines, time: Date.now() - start, reached: new Set(existsSync(list) ? readFileSync(list, "utf8").split("\n").filter(Boolean).map(Number) : []) };
    }));
  }
  return baselines.get(rule);
}

const mutants = JSON.parse(readFileSync(join(ROOT, "out/mutants.json"), "utf8"));
let missed = mutants.filter(({ state, why }) => state === "missed" && !why);
// The inputs of a port are small and reach its code directly
for (const port of new Set(missed.map(({ file }) => portOf(file)).filter(Boolean))) {
  const own = missed.filter(({ file }) => portOf(file) === port);
  const left = new Set((await kill(port, own, { count: Number(flags.programs), seed: Number(flags.seed), jobs })).map(({ id }) => id));
  missed = missed.filter(({ id, file }) => portOf(file) !== port || left.has(id));
}
/** Programs of each rule that catch something: rule → index of the program → mutants. */
const catches = new Map();
const queue = [...missed];
let finished = 0;
await Promise.all(Array.from({ length: jobs }, async () => {
  for (let mutant = queue.shift(); mutant; mutant = queue.shift()) {
    const rules = mutant.rules.filter((rule) => casesOfRule.has(rule)).sort((a, b) => casesOfRule.get(b).count - casesOfRule.get(a).count);
    let tried = 0;
    for (const rule of rules) {
      const { seedFile, lines, time, reached } = await baselineOf(rule);
      // Programs that never run its code cannot catch it
      if (!reached.has(mutant.id)) continue;
      if (++tried > MOST_RULES) break;
      const found = await report(seedFile, mutant.id, 10_000 + time * 5);
      const different = lines.flatMap((line, index) => (line === found[index] ? [] : [index])).filter((index) => index <= found.length);
      if (different.length === 0) continue;
      if (!catches.has(rule)) catches.set(rule, new Map());
      for (const index of different) catches.get(rule).set(index, [...(catches.get(rule).get(index) ?? []), mutant.id]);
      break;
    }
    if (++finished % 100 === 0) console.log(`${finished} of ${missed.length}`);
  }
}));

const caught = new Set();
let recorded = 0;
for (const [rule, programs] of catches) {
  const { name } = casesOfRule.get(rule);
  const { seedFile, lines } = await baselineOf(rule);
  const lengthOf = (index) => Number(lines[index].split(" ")[0]);
  // The program that catches the most, and the shortest one of those
  while (programs.size > 0) {
    const open = [...programs].map(([index, ids]) => ({ index, ids: ids.filter((id) => !caught.has(id)) })).filter(({ ids }) => ids.length > 0);
    if (open.length === 0) break;
    const [best] = open.sort((a, b) => b.ids.length - a.ids.length || lengthOf(a.index) - lengthOf(b.index));
    programs.delete(best.index);
    const testCase = await programAt(seedFile, best.index);
    const { id: _id, kind: _kind, from: _from, ...identity } = testCase;
    // Without an answer of the original the program is no case
    if (differsByParser(identity) || !(await lintWithOriginal(name, identity)).reports) continue;
    addCounterexample(name, identity, "kill-mutants.mjs");
    recorded++;
    best.ids.forEach((mutant) => caught.add(mutant));
  }
}
const left = missed.filter(({ id }) => !caught.has(id));
writeFileSync(join(ROOT, "out/mutants-left.json"), JSON.stringify(left, null, 1));
console.log(`missed ${missed.length}, caught by ${recorded} new cases ${caught.size}, left ${left.length} (out/mutants-left.json)`);
console.log("now run: node run-original.mjs && node write-cases.mjs && node compare.mjs --check");
