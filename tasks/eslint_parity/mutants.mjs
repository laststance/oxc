/**
 * Mutation test of the parity rules: changes the code in many small ways, and checks that the recorded
 * cases of the rule, or the tests of `project_runs.rs`, notice each change.
 *
 * Usage: node mutants.mjs [--file <part of a path>]... [--in-diff <diff file>] [--jobs <n>]
 *   [--checkout <folder>] [--shard <k>/<n>] [--build-only] [--again]
 *
 * `--build-only` stops behind the build, for `library-ports.mjs --screen`.
 * `--again` tests only the mutants that the last run missed, with the build of that run. It tells in
 * short time which ones new cases catch. A change in the code needs a run without it.
 *
 * The mutants are the ones that `cargo mutants --list` names. It would build the linter again for each
 * of them, which takes days for all rules. `eslint_parity_mutate` puts them into one build instead.
 * The few that this cannot express go through `cargo mutants` itself.
 *
 * It rewrites the sources in `--checkout`, which must be a checkout that nobody works in. Without the
 * flag it uses `../oxc-worktrees/mutants` and creates it. `out/mutants.json` gets every result.
 *
 * A mutant with the state `same` changes `|` to `^` between flags that share no bit. Both give the same
 * value, so it counts as equivalent without a line in `equivalent-mutants.jsonl`.
 *
 * It exits with 1 if a mutant was missed that `equivalent-mutants.jsonl` does not explain.
 */
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { availableParallelism, homedir } from "node:os";
import { basename, join, resolve } from "node:path";
import { parseArgs } from "node:util";

const ROOT = join(import.meta.dirname, "../..");
const PARITY = "crates/oxc_linter/src/eslint_parity";
/** Finds the types for the rules. The switch of all mutants is in here, see `mutate.rs`. */
const TYPES = "crates/oxc_type_aware/src";
/** Runs the rules with types on a file, and is no part of upstream either. */
const TYPED_PASS = "crates/oxc_linter/src/type_aware.rs";
/** Stands for the tests of `project_runs.rs` in place of a case file. See `mutant_cases.rs`. */
const PROJECT_RUNS = "project_runs";
const OUT = join(import.meta.dirname, "out/mutants");
const { values: flags } = parseArgs({
  options: {
    file: { type: "string", multiple: true }, "in-diff": { type: "string" }, jobs: { type: "string" },
    checkout: { type: "string" }, shard: { type: "string" }, "build-only": { type: "boolean" }, again: { type: "boolean" },
  },
});
/** Next to the other worktrees, also when this runs in one of them. */
const mainCheckout = () => join(execFileSync("git", ["-C", ROOT, "rev-parse", "--path-format=absolute", "--git-common-dir"], { encoding: "utf8" }).trim(), "..");
const checkout = resolve(flags.checkout ?? join(mainCheckout(), "../oxc-worktrees/mutants"));
const jobs = Number(flags.jobs ?? Math.ceil(availableParallelism() / 2));
const cargoPath = join(homedir(), ".cargo/bin/cargo");
const cargo = existsSync(cargoPath) ? cargoPath : "cargo";
/** One mutant in a shared helper runs the cases of many rules, so the time to optimize pays off. */
const buildEnv = { ...process.env, CARGO_PROFILE_DEV_OPT_LEVEL: "1", CARGO_PROFILE_TEST_OPT_LEVEL: "1" };
const run = (command, args, options = {}) => execFileSync(command, args, { encoding: "utf8", maxBuffer: 1 << 30, stdio: ["ignore", "pipe", "inherit"], ...options });

/** Copies the sources of this checkout, so a run also covers what is not committed yet. */
function prepareCheckout() {
  if (!existsSync(checkout)) {
    run("git", ["-C", ROOT, "worktree", "add", "-q", "--detach", checkout, "HEAD"]);
    if (existsSync(join(ROOT, "target/debug"))) {
      mkdirSync(join(checkout, "target"), { recursive: true });
      // `cp -c` shares disk blocks on macOS. Other systems build from the start.
      spawnSync("cp", ["-Rc", join(ROOT, "target/debug"), join(checkout, "target/debug")]);
    }
  }
  if (checkout === ROOT) return;
  // The programs of `kill-mutants.mjs` read the library files of TypeScript from here
  const packages = join(checkout, "tasks/eslint_parity/node_modules");
  if (!existsSync(packages)) symlinkSync(realpathSync(join(import.meta.dirname, "node_modules")), packages);
  // Recorded cases need the `node_modules` in `crates/`, so only the ones of this folder stay out
  const skipped = ["node_modules", "originals", "out"].map((name) => `--exclude=/tasks/eslint_parity/${name}`);
  run("rsync", ["-a", "--delete", "--checksum", ...skipped, ...["crates", "tasks", "Cargo.toml", "Cargo.lock"].map((path) => join(ROOT, path)), checkout]);
}

/**
 * Lists the mutants of this run with their names.
 *
 * A shard takes every twelfth mutant, so the names have to come first. They count the mutants on a line.
 *
 * @returns Two lists of the same length.
 */
function listMutants() {
  const files = [`${TYPES}/**`, TYPED_PASS, `${PARITY}/rules/**`, `${PARITY}/utils/**`, `${PARITY}/source_code.rs`, `${PARITY}/disable_comments.rs`, `${PARITY}/inline_config.rs`, `${PARITY}/accepted_errors.rs`].flatMap((glob) => ["-f", glob]);
  const list = JSON.parse(run(cargo, ["mutants", "-p", "oxc_linter", "-p", "oxc_type_aware", ...files, "--list", "--json", ...(flags["in-diff"] ? ["--in-diff", resolve(flags["in-diff"])] : [])], { cwd: checkout }) || "[]");
  const [shard, shards] = (flags.shard ?? "0/1").split("/").map(Number);
  const named = nameMutants(list).map((name, index) => ({ name, mutant: list[index] }));
  const picked = named.filter(({ mutant: { file } }) => !flags.file || flags.file.some((part) => file.includes(part))).filter((_, index) => index % shards === shard);
  return { mutants: picked.map(({ mutant }) => mutant), names: picked.map(({ name }) => name) };
}

/** Names a mutant without its line number, which changes with every edit above it. */
function nameMutants(mutants) {
  const sources = new Map();
  const seen = new Map();
  return mutants.map(({ file, name, span }) => {
    if (!sources.has(file)) sources.set(file, readFileSync(join(checkout, file), "utf8").split("\n"));
    const what = name.replace(/^\S+:\d+:\d+: /, "");
    const key = `${file.replace(`${PARITY}/`, "")}: ${what} | ${sources.get(file)[span.start.line - 1].trim()}`;
    // One line can hold several operators
    const count = (seen.get(key) ?? 0) + 1;
    seen.set(key, count);
    return count === 1 ? key : `${key} (${count})`;
  });
}

/**
 * Builds the linter with every mutant that compiles.
 *
 * The compiler names the ones that do not. Later phases of the compiler find more, so it takes a few
 * rounds.
 */
function build(mutants) {
  mkdirSync(OUT, { recursive: true });
  const [list, skip, pieces] = ["list.json", "skip.json", "pieces.json"].map((name) => join(OUT, name));
  writeFileSync(list, JSON.stringify(mutants));
  const unviable = new Set();
  const left = new Set();
  const files = [...new Set(mutants.map(({ file }) => file))];
  const sources = new Map([...files, `${TYPES}/lib.rs`].map((file) => [file, readFileSync(join(checkout, file), "utf8")]));
  for (let round = 1; ; round++) {
    writeFileSync(skip, JSON.stringify([...unviable, ...left]));
    for (const [file, text] of sources) writeFileSync(join(checkout, file), text);
    console.log(run(join(ROOT, "target/debug/eslint_parity_mutate"), [list, skip, checkout, pieces]).trim());
    const compiled = spawnSync(cargo, ["build", "-p", "eslint_parity", "--message-format", "json"], { cwd: checkout, env: buildEnv, encoding: "utf8", maxBuffer: 1 << 30 });
    if (compiled.status === 0) break;
    const { files: places } = JSON.parse(readFileSync(pieces, "utf8"));
    const before = unviable.size + left.size;
    for (const line of compiled.stdout.split("\n").filter((text) => text.includes('"level":"error"'))) {
      const { message } = JSON.parse(line);
      const size = ([from, to]) => to - from;
      const placesAround = ({ file_name: file, byte_start: start, byte_end: end }) => (places[file] ?? []).filter(([from, to]) => from <= start && end <= to).sort((a, b) => size(a) - size(b));
      for (const span of message.spans.filter(({ is_primary }) => is_primary)) {
        const around = placesAround(span);
        const [own, change, whole] = [0, 1, 2].map((kind) => around.find((place) => place[3] === kind));
        // The code of one mutant is wrong by itself. A `match` that lacks a case says so in `cargo mutants` too.
        if (own) unviable.add(own[2][0]);
        else if (message.code?.code === "E0004" && whole) whole[2].forEach((id) => unviable.add(id));
        // Anything else comes from the way it was put in
        else if (change ?? whole) (change ?? whole)[2].forEach((id) => left.add(id));
        else {
          // A value that the mutant moved is missing in the code behind it. Another span names the move
          const moved = message.spans.flatMap(placesAround).find((place) => place[3] !== 0);
          if (!moved) throw new Error(`cannot place this error:\n${message.rendered}`);
          moved[2].forEach((id) => left.add(id));
        }
      }
    }
    console.log(`round ${round}: ${unviable.size + left.size - before} more mutants do not compile`);
    if (unviable.size + left.size === before) throw new Error(compiled.stderr.slice(-4000));
  }
  const placed = JSON.parse(readFileSync(pieces, "utf8"));
  placed.unplaced.forEach((id) => left.add(id));
  placed.unviable.forEach((id) => unviable.add(id));
  // `cargo mutants` builds in the same folder later
  mkdirSync(join(OUT, "bin"), { recursive: true });
  for (const name of ["eslint_parity_mutant_cases", "eslint_parity_property", "eslint_parity_ports"]) {
    // macOS kills a program that was written over a file that ran before
    rmSync(join(OUT, "bin", name), { force: true });
    copyFileSync(join(checkout, "target/debug", name), join(OUT, "bin", name));
  }
  return { unviable, left };
}

const testMutant = (id, files, timeout, env = {}) => new Promise((done) => {
  const child = spawn(join(OUT, "bin/eslint_parity_mutant_cases"), files, { env: { ...process.env, ESLINT_PARITY_MUTANT: String(id), RAYON_NUM_THREADS: "1", ...env }, stdio: "ignore" });
  const timer = setTimeout(() => child.kill("SIGKILL"), timeout);
  child.on("exit", (code, signal) => {
    clearTimeout(timer);
    done(code === 0 ? "missed" : signal === "SIGKILL" ? "timeout" : "caught");
  });
});

/** Mutants that change `|` to `^` between constants without a shared bit. `mutate.rs` finds them. */
const same = new Set();

/**
 * Runs every case file and `project_runs.rs` once without a mutant, and notes the mutants whose code it runs.
 *
 * The code of a mutant asks `is_on` before it does anything else, so a case file that never asks for a
 * mutant cannot notice it. That takes half a minute for all files. Do not guess from the text of the
 * sources which rules call a helper: rules also reach it through `ctx`, or through the rule of another
 * plugin.
 *
 * @returns The case files of each mutant with the time of their run in milliseconds. The ones of a port
 * of a library come first, because they catch the most, then the fastest.
 */
async function findReached() {
  const folder = join(checkout, PARITY, "cases");
  const queue = readdirSync(folder, { recursive: true }).filter((file) => file.endsWith(".jsonl")).map((file) => join(folder, file)).concat(PROJECT_RUNS);
  const runs = [];
  await Promise.all(Array.from({ length: jobs }, async (_, worker) => {
    const list = join(OUT, `reached-${worker}.txt`);
    for (let file = queue.shift(); file; file = queue.shift()) {
      rmSync(list, { force: true });
      const start = Date.now();
      // Such a file would catch every mutant
      if (await testMutant(0, [file], 1e9, { ESLINT_PARITY_REACHED: list }) !== "missed") {
        console.log(`left out, because it fails without a mutant: ${file}`);
        continue;
      }
      const lines = existsSync(list) ? readFileSync(list, "utf8").split("\n").filter(Boolean) : [];
      for (const line of lines.filter((text) => text.startsWith("="))) same.add(Number(line.slice(1)));
      const ids = lines.filter((text) => !text.startsWith("=")).map(Number);
      runs.push({ file, ids, time: Date.now() - start });
    }
    rmSync(list, { force: true });
  }));
  const found = new Map(mutants.map((_, index) => [index + 1, []]));
  const isPort = ({ file }) => Number(file.includes("/cases/utils/"));
  for (const { file, ids, time } of runs.sort((a, b) => isPort(b) - isPort(a) || a.time - b.time)) for (const id of ids) found.get(id).push({ file, time });
  return found;
}

/** Names of the case files that run the code of a mutant, or if none does, any code in the same file. */
function rulesOf(id) {
  const cases = reached.get(id);
  const { file } = mutants[id - 1];
  if (cases.length === 0 && !rulesByFile.has(file)) {
    const near = mutants.flatMap((other, index) => (other.file === file ? reached.get(index + 1) : []));
    rulesByFile.set(file, nameRules(near));
  }
  return cases.length > 0 ? nameRules(cases) : rulesByFile.get(file);
}
const rulesByFile = new Map();
const nameRules = (cases) => [...new Set(cases.map(({ file }) => file.split("/cases/").at(-1).replace(/\.jsonl$/, "")))];

/** Runs `cargo mutants` for the mutants that one build cannot hold. */
function runCargoMutants(ids) {
  const results = new Map();
  for (const file of new Set(ids.map((id) => mutants[id - 1].file))) {
    const wanted = ids.filter((id) => mutants[id - 1].file === file);
    const rules = new Set(wanted.flatMap(rulesOf));
    // A test of its own always runs those
    if (rules.size > 1) rules.delete(PROJECT_RUNS);
    const folder = join(OUT, "cargo");
    rmSync(folder, { recursive: true, force: true });
    const exact = wanted.map((id) => `^${mutants[id - 1].name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`);
    spawnSync(cargo, ["mutants", "-p", "oxc_linter", "-p", "oxc_type_aware", "--test-package", "eslint_parity", "-f", file, ...exact.flatMap((name) => ["--re", name]), "--in-place", "--baseline=skip", "--timeout", "120", "-o", folder, "--", "--test", "recorded_cases"], {
      cwd: checkout, stdio: "ignore",
      env: { ...buildEnv, ...(rules.size === 1 && { ESLINT_PARITY_RULE: [...rules][0] }) },
    });
    for (const state of ["caught", "missed", "unviable", "timeout"]) {
      const list = join(folder, "mutants.out", `${state}.txt`);
      if (existsSync(list)) for (const name of readFileSync(list, "utf8").split("\n").filter(Boolean)) results.set(name, state);
    }
  }
  return results;
}

const RESULTS = join(import.meta.dirname, "out/mutants.json");

/** Builds the mutants of the sources as they are now. No mutant has a state yet, but those that cannot run. */
function startRun() {
  run(cargo, ["build", "-q", "-p", "eslint_parity", "--bin", "eslint_parity_mutate"], { cwd: ROOT });
  prepareCheckout();
  const { mutants, names } = listMutants();
  if (mutants.length === 0) {
    console.log("no mutants");
    process.exit(0);
  }
  const originals = new Map([...new Set(mutants.map(({ file }) => file)), `${TYPES}/lib.rs`].map((file) => [file, readFileSync(join(checkout, file), "utf8")]));
  const { unviable, left } = build(mutants);
  // `cargo mutants` needs the sources as they were
  for (const [file, text] of originals) writeFileSync(join(checkout, file), text);
  rmSync(join(checkout, TYPES, "mutant.rs"), { force: true });
  return { mutants, names, states: new Map([...unviable].map((id) => [id, "unviable"])), left };
}

/** Takes the mutants and the build of the last run, and the cases as they are now. */
function continueRun() {
  run("rsync", ["-a", "--delete", "--checksum", join(ROOT, PARITY, "cases"), join(checkout, PARITY)]);
  const last = JSON.parse(readFileSync(RESULTS, "utf8"));
  const mutants = JSON.parse(readFileSync(join(OUT, "list.json"), "utf8"));
  const states = new Map(last.filter(({ state }) => state !== "missed").map(({ id, state }) => [id, state]));
  return { mutants, names: last.map(({ mutant }) => mutant), states, left: new Set() };
}

const { mutants, names, states, left } = flags.again ? continueRun() : startRun();
if (flags["build-only"]) process.exit(0);
const reached = await findReached();
for (const id of same) states.set(id, "same");
const queue = mutants.map((_, index) => index + 1).filter((id) => !states.has(id) && !left.has(id));
let finished = 0;
const total = queue.length;
await Promise.all(Array.from({ length: jobs }, async () => {
  for (let id = queue.shift(); id; id = queue.shift()) {
    const cases = reached.get(id);
    const time = cases.reduce((sum, run) => sum + run.time, 0);
    states.set(id, cases.length === 0 ? "missed" : await testMutant(id, cases.map(({ file }) => file), 10_000 + time * 10));
    if (++finished % 1000 === 0) console.log(`${finished} of ${total}`);
  }
}));

const equivalent = new Map(readFileSync(join(import.meta.dirname, "equivalent-mutants.jsonl"), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)).map(({ mutant, why }) => [mutant, why]));
/** Writes `out/mutants.json` with what is known so far. */
function save() {
  const results = mutants.map(({ file, name }, index) => ({ mutant: names[index], at: name.match(/:(\d+:\d+): /)[1], file, id: index + 1, state: states.get(index + 1) ?? "not run", why: equivalent.get(names[index]), rules: rulesOf(index + 1) }));
  writeFileSync(RESULTS, JSON.stringify(results, null, 1));
  return results;
}

if (left.size > 0) {
  // Each of them takes minutes, so the other results do not wait for them
  save();
  console.log(`${left.size} mutants go through cargo mutants`);
  const results = runCargoMutants([...left]);
  for (const id of left) states.set(id, results.get(mutants[id - 1].name) ?? "not run");
}

const results = save();
const count = (state) => results.filter((result) => result.state === state).length;
const missed = results.filter(({ state, why }) => (state === "missed" || state === "not run") && !why);
for (const { mutant, at, state } of missed.slice(0, 200)) console.log(`${state.toUpperCase()} ${at} ${mutant}`);
console.log(`mutants ${results.length}: caught ${count("caught")}, timeout ${count("timeout")}, unviable ${count("unviable")}, equivalent ${count("same") + results.filter(({ state, why }) => state === "missed" && why).length}, missed ${missed.length}`);
process.exit(missed.length === 0 ? 0 : 1);
