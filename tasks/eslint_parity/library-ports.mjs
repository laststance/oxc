/**
 * Compares the ports of libraries in `utils/` with the libraries, and writes their committed cases.
 *
 * `node library-ports.mjs [port...] [--cases 5000] [--seed 1]` compares on generated inputs. CI runs
 * it with a new seed. `--write` puts the cases of the ports into `cases/utils/<port>.jsonl`: the ones
 * that the file has, and the ones of `library-ports/<port>.kept.jsonl`. A port without any starts
 * with the first seeds of its library.
 *
 * `--kill` runs after `mutants.mjs`, like `kill-mutants.mjs` does for rules. It adds inputs that
 * catch the missed mutants of the port files, as few and as short as it can.
 *
 * `--screen` does the same for every mutant that `mutants.mjs --build-only` built, against the port
 * alone. It takes minutes, where the cases of all rules that use a port can take hours.
 */
import { spawn } from "node:child_process";
import { appendFileSync, existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { basename, join } from "node:path";
import { parseArgs } from "node:util";
// Before any library, because `eslint-utils` keeps the functions of `Math` that it finds when it loads
import "./library-ports/shared/inexact-math.mjs";
import { makeRandom } from "./library-ports/shared/random.mjs";

const ROOT = import.meta.dirname;
const PARITY = join(ROOT, "../../crates/oxc_linter/src/eslint_parity");
const BINARY = join(ROOT, "../../target/debug/eslint_parity_ports");
const MUTANT_BINARY = join(ROOT, "out/mutants/bin/eslint_parity_ports");

export const portNames = () => readdirSync(join(ROOT, "library-ports")).filter((file) => file.endsWith(".mjs")).map((file) => basename(file, ".mjs"));
const load = (port) => import(`./library-ports/${port}.mjs`);
const casesFile = (port) => join(PARITY, "cases/utils", `${port}.jsonl`);
const readCases = (port) => (existsSync(casesFile(port)) ? readFileSync(casesFile(port), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)) : []);
/** Whether `A.js` and `a.js` are two files here. A case with `ignores_casing` has another answer then. */
const HAS_CASE_SENSITIVE_FILES = !existsSync(import.meta.filename.toUpperCase());
/** The recorded answers to `dependsOnProcessor` of a library come from x64, which GitHub has too. */
const isOtherProcessor = (library, input) => process.arch !== "x64" && Boolean(library.dependsOnProcessor?.(input));
const usableCases = (port) => readCases(port).filter(({ ignores_casing }) => !(ignores_casing && HAS_CASE_SENSITIVE_FILES));
/** A line of the file of cases. */
const caseLine = (library, { input, want }) => `${JSON.stringify({ input, want, ...(library.ignoresCasing?.(input) && { ignores_casing: true }) })}\n`;
const keyOf = (input) => JSON.stringify(input);
/** Half a surrogate pair cannot reach a port, which holds text as UTF-8. */
const isWellFormed = (value) => (typeof value === "string" ? value.isWellFormed() : value === null || typeof value !== "object" || Object.values(value).every(isWellFormed));

/**
 * Asks the port about every input.
 *
 * A mutant can hang or abort. Then the answers end before the inputs do.
 */
const ask = (binary, port, inputs, mutant, timeout) => new Promise((done) => {
  const child = spawn(binary, [], { env: { ...process.env, ESLINT_PARITY_MUTANT: String(mutant), RAYON_NUM_THREADS: "1" }, stdio: ["pipe", "pipe", "ignore"] });
  let text = "";
  // A character can be cut in two at the end of a piece
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (data) => (text += data));
  const timer = setTimeout(() => child.kill("SIGKILL"), timeout);
  child.on("close", () => {
    clearTimeout(timer);
    done(text.split("\n").slice(0, -1).map((line) => JSON.parse(line)));
  });
  // The process can end before it read all of it
  child.stdin.on("error", () => {});
  child.stdin.end(inputs.map((input) => JSON.stringify({ port, input })).join("\n"));
});

/** Generated inputs and the seeds of the library, each with the answer of the library. */
async function candidates(port, count, seed, withSeeds) {
  const library = await load(port);
  const random = makeRandom(seed);
  const seen = new Set();
  const found = [];
  for (const input of [...(withSeeds ? library.seeds() : []), ...Array.from({ length: count }, () => library.generate(random))]) {
    const key = keyOf(input);
    if (seen.has(key) || !isWellFormed(input)) continue;
    seen.add(key);
    if (isOtherProcessor(library, input)) continue;
    // A library such as Prettier only answers with a promise
    const want = await library.want(input);
    if (want !== undefined) found.push({ input, want });
  }
  return found;
}

/** The first line that differs, with the lines before it. */
function firstDifference(want, got) {
  const [wantLines, gotLines] = [want.split("\n"), got.split("\n")];
  const at = wantLines.findIndex((line, index) => line !== gotLines[index]);
  const from = at < 0 ? wantLines.length : at;
  return `${wantLines.slice(Math.max(0, from - 3), from).map((line) => `    ${line}`).join("\n")}\n  want ${wantLines[from]}\n  got  ${gotLines[from]}`;
}

/** @returns How many inputs differ. */
export async function compare(port, count, seed, show = 5) {
  const cases = [...(await candidates(port, count, seed, true)), ...usableCases(port)];
  const answers = [];
  // A port of an import rule keeps what it knows about every folder, and the binary has a limit for its memory
  for (let at = 0; at < cases.length; at += 10_000) {
    const inputs = cases.slice(at, at + 10_000).map(({ input }) => input);
    // Some ports write files for each input, which takes long while other programs use the disk
    answers.push(...(await ask(BINARY, port, inputs, 0, 1_800_000)));
  }
  if (answers.length !== cases.length) throw new Error(`${port}: ${cases.length} inputs, ${answers.length} answers`);
  // Both parsers have to refuse a program for it to be equal
  const refused = cases.filter((_, index) => answers[index] === "parse error").length;
  const different = cases.map((entry, index) => ({ ...entry, got: answers[index] })).filter(({ want, got }) => got !== "parse error" && want !== got);
  different.sort((a, b) => keyOf(a.input).length - keyOf(b.input).length);
  for (const { input, want, got } of different.slice(0, show)) console.log(`--- ${JSON.stringify(input)}\n${firstDifference(want, got)}`);
  console.log(`${port}: compared ${cases.length - refused}, refused by the port's parser ${refused}, differences ${different.length}`);
  return different.length;
}

/** Writes the cases of a port again, with the answers that its library gives now. */
export async function write(port) {
  if (HAS_CASE_SENSITIVE_FILES && readCases(port).some(({ ignores_casing }) => ignores_casing)) throw new Error(`${port}: write its cases on a Mac, because some answers differ here`);
  const library = await load(port);
  const kept = join(ROOT, "library-ports", `${port}.kept.jsonl`);
  const inputs = [...readCases(port).map(({ input }) => input), ...(existsSync(kept) ? readFileSync(kept, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)) : [])];
  if (inputs.length === 0) inputs.push(...library.seeds().slice(0, 20));
  const unique = [...new Map(inputs.map((input) => [keyOf(input), input])).values()];
  const answers = new Map(readCases(port).map(({ input, want }) => [keyOf(input), want]));
  const lines = [];
  for (const input of unique) {
    const want = isOtherProcessor(library, input) ? answers.get(keyOf(input)) : await library.want(input);
    if (want !== undefined) lines.push(caseLine(library, { input, want }));
  }
  writeFileSync(casesFile(port), lines.join(""));
  console.log(`${port}: ${lines.length} cases`);
}

/** Adds cases that catch the missed mutants of one port file. */
export async function kill(port, mutants, { count, seed, jobs }) {
  // Only the mutants that the committed cases miss need new ones
  const known = usableCases(port);
  const knownStart = Date.now();
  const unchanged = await ask(MUTANT_BINARY, port, known.map(({ input }) => input), 0, 600_000);
  // A mutant that hangs waits for all of this
  const knownTimeout = 10_000 + (Date.now() - knownStart) * 5;
  // A case that fails without a mutant would seem to catch every mutant
  const broken = known.findIndex(({ want }, index) => unchanged[index] !== want);
  if (broken >= 0) {
    const { input, want } = known[broken];
    throw new Error(`${port}: a case fails without a mutant. Fix the port or build the mutants again.\n--- ${JSON.stringify(input)}\n${firstDifference(want, unchanged[broken] ?? "no answer")}`);
  }
  const open = [];
  const waiting = [...mutants];
  await Promise.all(Array.from({ length: jobs }, async () => {
    for (let mutant = waiting.shift(); mutant; mutant = waiting.shift()) {
      const answers = await ask(MUTANT_BINARY, port, known.map(({ input }) => input), mutant.id, knownTimeout);
      if (answers.length === known.length && known.every(({ want }, index) => answers[index] === want)) open.push(mutant);
    }
  }));
  if (open.length === 0) {
    console.log(`${port}: the cases catch all ${mutants.length} mutants`);
    return [];
  }
  const library = await load(port);
  const all = await candidates(port, count, seed, true);
  const start = Date.now();
  const baseline = await ask(MUTANT_BINARY, port, all.map(({ input }) => input), 0, 600_000);
  const timeout = 10_000 + (Date.now() - start) * 5;
  // Only an input that the port gets right can catch a mutant. The short ones make the small cases.
  const usable = all.filter((entry, index) => baseline[index] === entry.want).sort((a, b) => keyOf(a.input).length + a.want.length - keyOf(b.input).length - b.want.length);
  const catches = new Map();
  const queue = [...open];
  await Promise.all(Array.from({ length: jobs }, async () => {
    for (let mutant = queue.shift(); mutant; mutant = queue.shift()) {
      const answers = await ask(MUTANT_BINARY, port, usable.map(({ input }) => input), mutant.id, timeout);
      const found = usable.flatMap(({ want }, index) => (index < answers.length && answers[index] !== want ? [index] : []));
      // A hang or an abort leaves the next input without an answer
      if (answers.length < usable.length) found.push(answers.length);
      if (found.length > 0) catches.set(mutant.id, new Set(found));
    }
  }));
  const caught = new Set();
  const picked = [];
  // Characters that a case adds to the file
  const size = (index) => keyOf(usable[index].input).length + usable[index].want.length;
  while (true) {
    const gains = new Map();
    for (const [id, found] of catches) if (!caught.has(id)) for (const index of found) gains.set(index, (gains.get(index) ?? 0) + 1);
    if (gains.size === 0) break;
    // The input that catches the most for its size keeps the file small
    const worth = ([index, gain]) => gain / (200 + size(index));
    const [best] = [...gains].sort((a, b) => worth(b) - worth(a) || a[0] - b[0])[0];
    picked.push(usable[best]);
    for (const [id, found] of catches) if (found.has(best)) caught.add(id);
  }
  const added = picked;
  appendFileSync(casesFile(port), added.map((entry) => caseLine(library, entry)).join(""));
  console.log(`${port}: ${mutants.length} mutants, the cases miss ${open.length}, ${added.length} new cases catch ${caught.size}, left ${open.length - caught.size}`);
  return open.filter(({ id }) => !caught.has(id));
}

/** The mutants of one port file that the last build holds. */
function built(port) {
  const read = (name) => JSON.parse(readFileSync(join(ROOT, "out/mutants", name), "utf8"));
  // `pieces.json` also names the ones that the last round could not put in
  const { unviable, unplaced } = read("pieces.json");
  const skipped = new Set([...read("skip.json"), ...unviable, ...unplaced]);
  return read("list.json")
    .map(({ file, name }, index) => ({ id: index + 1, file, at: name.match(/:(\d+:\d+): /)[1], mutant: name.replace(/^\S+:\d+:\d+: /, "") }))
    .filter(({ id, file }) => !skipped.has(id) && portOf(file) === port);
}

/** The port that a mutated file belongs to, if it has one. */
export const portOf = (file) => portNames().find((port) => file.endsWith(`/utils/${port}.rs`) || file.endsWith(`/utils/${port}/mod.rs`));

if (process.argv[1] === import.meta.filename) {
  const { values: flags, positionals } = parseArgs({
    allowPositionals: true,
    options: { cases: { type: "string", default: "5000" }, seed: { type: "string", default: "1" }, jobs: { type: "string" }, write: { type: "boolean" }, kill: { type: "boolean" }, screen: { type: "boolean" } },
  });
  const ports = positionals.length > 0 ? positionals : portNames();
  const jobs = Number(flags.jobs ?? Math.ceil(availableParallelism() / 2));
  let failed = false;
  for (const port of ports) {
    if (flags.write) await write(port);
    else if (flags.kill || flags.screen) {
      const missed = flags.screen ? built(port) : JSON.parse(readFileSync(join(ROOT, "out/mutants.json"), "utf8")).filter(({ state, why, file }) => state === "missed" && !why && portOf(file) === port);
      const left = await kill(port, missed, { count: Number(flags.cases), seed: Number(flags.seed), jobs });
      for (const { at, mutant } of left) console.log(`LEFT ${at} ${mutant}`);
    } else failed = (await compare(port, Number(flags.cases), Number(flags.seed))) > 0 || failed;
  }
  process.exit(failed ? 1 : 0);
}
