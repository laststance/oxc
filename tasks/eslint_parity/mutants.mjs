/**
 * Mutation test of the parity rules: changes the code in many small ways, and checks that the recorded
 * cases of the rule notice each change.
 *
 * Usage: node mutants.mjs [--file <part of a path>]... [--in-diff <diff file>] [--jobs <n>]
 *   [--checkout <folder>] [--shard <k>/<n>] [--again]
 *
 * `--again` tests only the mutants that the last run missed, with the build of that run. It takes
 * seconds and tells which ones new cases catch. A change in the code needs a run without it.
 *
 * The mutants are the ones that `cargo mutants --list` names. It would build the linter again for each
 * of them, which takes days for all rules. `eslint_parity_mutate` puts them into one build instead.
 * The few that this cannot express go through `cargo mutants` itself.
 *
 * It rewrites the sources in `--checkout`, which must be a checkout that nobody works in. Without the
 * flag it uses `../oxc-worktrees/mutants` and creates it. `out/mutants.json` gets every result.
 *
 * It exits with 1 if a mutant was missed that `equivalent-mutants.jsonl` does not explain.
 */
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism, homedir } from "node:os";
import { basename, join, resolve } from "node:path";
import { parseArgs } from "node:util";

const ROOT = join(import.meta.dirname, "../..");
const PARITY = "crates/oxc_linter/src/eslint_parity";
const OUT = join(import.meta.dirname, "out/mutants");
const { values: flags } = parseArgs({
  options: {
    file: { type: "string", multiple: true }, "in-diff": { type: "string" }, jobs: { type: "string" },
    checkout: { type: "string" }, shard: { type: "string" }, again: { type: "boolean" },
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
  run("rsync", ["-a", "--delete", "--checksum", "--exclude=target", "--exclude=node_modules", "--exclude=out", "--exclude=originals", ...["crates", "tasks", "Cargo.toml", "Cargo.lock"].map((path) => join(ROOT, path)), checkout]);
}

function listMutants() {
  const files = [`${PARITY}/rules/**`, `${PARITY}/utils/**`, `${PARITY}/source_code.rs`, `${PARITY}/disable_comments.rs`, `${PARITY}/accepted_errors.rs`].flatMap((glob) => ["-f", glob]);
  const list = JSON.parse(run(cargo, ["mutants", "-p", "oxc_linter", ...files, "--list", "--json", ...(flags["in-diff"] ? ["--in-diff", resolve(flags["in-diff"])] : [])], { cwd: checkout }) || "[]");
  const [shard, shards] = (flags.shard ?? "0/1").split("/").map(Number);
  return list.filter(({ file }) => !flags.file || flags.file.some((part) => file.includes(part))).filter((_, index) => index % shards === shard);
}

/** Names a mutant without its line number, which changes with every edit above it. */
function nameMutants(mutants) {
  const sources = new Map();
  const seen = new Map();
  return mutants.map(({ file, name, span }) => {
    if (!sources.has(file)) sources.set(file, readFileSync(join(checkout, file), "utf8").split("\n"));
    const what = name.replace(/^\S+:\d+:\d+: /, "");
    const key = `${file.slice(PARITY.length + 1)}: ${what} | ${sources.get(file)[span.start.line - 1].trim()}`;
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
  const sources = new Map([...files, `${PARITY}/mod.rs`].map((file) => [file, readFileSync(join(checkout, file), "utf8")]));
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
      for (const { file_name: file, byte_start: start, byte_end: end } of message.spans.filter((span) => span.is_primary)) {
        const size = ([from, to]) => to - from;
        const around = (places[file] ?? []).filter(([from, to]) => from <= start && end <= to).sort((a, b) => size(a) - size(b));
        const [own, change, whole] = [0, 1, 2].map((kind) => around.find((place) => place[3] === kind));
        // The code of one mutant is wrong by itself. A `match` that lacks a case says so in `cargo mutants` too.
        if (own) unviable.add(own[2][0]);
        else if (message.code?.code === "E0004" && whole) whole[2].forEach((id) => unviable.add(id));
        // Anything else comes from the way it was put in
        else if (change ?? whole) (change ?? whole)[2].forEach((id) => left.add(id));
        else throw new Error(`cannot place this error:\n${message.rendered}`);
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
  for (const name of ["eslint_parity_mutant_cases", "eslint_parity_property", "eslint_parity_ports"]) copyFileSync(join(checkout, "target/debug", name), join(OUT, "bin", name));
  return { unviable, left };
}

/**
 * Case files that can run the code that a mutant changes: the own ones of a port of a library, then
 * the ones of the rules that reach the function, the smallest first.
 *
 * A shared helper can serve hundreds of rules, and a mutant that survives runs all of these cases. So
 * this follows calls from function to function. It goes by names: a file can call `parent` of
 * `estree_nodes` if both words are in it.
 */
function findCaseFiles() {
  const read = (folder) => readdirSync(join(checkout, PARITY, folder), { recursive: true }).filter((file) => file.endsWith(".rs")).map((file) => `${folder}/${file}`);
  // `utils/collation/mod.rs` is the module `collation`
  const moduleOf = (file) => basename(file.replace(/(\/mod)?\.rs$/, ""));
  const wordsOf = (text) => new Set(text.match(/\w+/g));
  const textOf = (file) => readFileSync(join(checkout, PARITY, file), "utf8");
  // The code of `naming_convention/mod.rs` belongs to a rule too
  const rules = read("rules").filter((file) => file !== "rules/mod.rs").map((file) => ({ file, words: wordsOf(textOf(file)), modules: new Set(textOf(file).match(/\w+(?=::)/g)) }));
  const helpers = [...read("utils").filter((file) => file !== "utils/mod.rs"), "source_code.rs"].map((file) => {
    const text = textOf(file);
    // Each function with the words up to the next one
    const parts = text.split(/^(?=[ \t]*(?:pub(?:\([^)]*\))? )?(?:const |async |unsafe )*fn \w+)/m).slice(1);
    return { file, words: wordsOf(text), functions: parts.map((part) => ({ name: part.match(/\bfn (\w+)/)[1], words: wordsOf(part) })) };
  });
  const casesOf = (rule) => {
    const [, plugin, module] = rule.match(/^rules\/(\w+)\/(\w+)/);
    const folder = join(checkout, PARITY, "cases", plugin);
    const file = readdirSync(folder).find((name) => basename(name, ".jsonl").replaceAll("-", "_") === module);
    return file && join(folder, file);
  };
  /** A rule can have several files, but only one with cases. */
  const casesOfAll = (files) => [...new Set(files.map(casesOf).filter(Boolean))];
  const size = (file) => readFileSync(file).length;
  // The linter itself reads these comments, so no rule names the file
  const casesWithDisableComments = () => readdirSync(join(checkout, PARITY, "cases"), { recursive: true }).filter((path) => path.endsWith(".jsonl") && !path.startsWith("utils"))
    .map((path) => join(checkout, PARITY, "cases", path)).filter((path) => /(?:es|ox)lint-(?:dis|en)able/.test(readFileSync(path, "utf8"))).sort((a, b) => size(a) - size(b));
  const rulesThatReach = (file, names) => {
    const found = new Set();
    const visited = new Set(names.map((name) => `${file} ${name}`));
    const open = names.map((name) => [file, name]);
    while (open.length > 0) {
      const [callee, called] = open.pop();
      const module = moduleOf(callee);
      const canCall = (caller, words) => words.has(called) && (caller.file === callee || caller.words.has(module));
      for (const rule of rules) if (canCall(rule, rule.words)) found.add(rule.file);
      for (const helper of helpers) {
        for (const { name: caller, words } of helper.functions) {
          if (canCall(helper, words) && !visited.has(`${helper.file} ${caller}`)) {
            visited.add(`${helper.file} ${caller}`);
            open.push([helper.file, caller]);
          }
        }
      }
    }
    return casesOfAll([...found]).sort((a, b) => size(a) - size(b));
  };
  const known = new Map();
  return ({ file, function: around }) => {
    const inside = file.slice(PARITY.length + 1);
    // Nothing calls a method of a trait by its name, but something makes the `Finder` in
    // `<impl Visit<'a> for Finder>::visit_function`, also if a function holds that `impl`. A constant has
    // no function around it.
    const path = around?.function_name;
    const names = path ? [path.split("::").at(-1).replace(/<.*/, ""), ...(path.match(/<impl .* for (\w+)/)?.slice(1) ?? [])]
      : helpers.find((helper) => helper.file === inside)?.functions.map(({ name }) => name) ?? [];
    const key = inside.startsWith("utils/") || inside === "source_code.rs" ? `${inside} ${names}` : inside;
    if (known.has(key)) return known.get(key);
    // A port in a folder has its cases under the name of the folder
    const own = join(checkout, PARITY, "cases", `${inside.replace(/(\/mod)?\.rs$/, "")}.jsonl`);
    const files = inside === "disable_comments.rs" ? casesWithDisableComments()
      // Oxc builds another tree for some programs that the original reads, so Oxlint refuses them.
      // Only a case of a rule that sees the tree notices a change there
      : inside === "accepted_errors.rs" ? ["utils/accepted_errors", "import/no-named-export"].map((name) => join(checkout, PARITY, "cases", `${name}.jsonl`))
      // `naming-convention` calls a function of `no-unused-vars`
      : inside.startsWith("rules/") ? casesOfAll([inside, ...rules.filter(({ file: other, modules }) => other !== inside && modules.has(moduleOf(inside))).map(({ file: other }) => other)])
        : [...(existsSync(own) ? [own] : []), ...rulesThatReach(inside, names)];
    known.set(key, files);
    return files;
  };
}

const testMutant = (id, files, timeout, env = {}) => new Promise((done) => {
  const child = spawn(join(OUT, "bin/eslint_parity_mutant_cases"), files, { env: { ...process.env, ESLINT_PARITY_MUTANT: String(id), RAYON_NUM_THREADS: "1", ...env }, stdio: "ignore" });
  const timer = setTimeout(() => child.kill("SIGKILL"), timeout);
  child.on("exit", (code, signal) => {
    clearTimeout(timer);
    done(code === 0 ? "missed" : signal === "SIGKILL" ? "timeout" : "caught");
  });
});

/**
 * Runs each case file once without a mutant, and notes the mutants whose code it runs.
 *
 * The other case files cannot notice them. A helper can serve a hundred rules, so this saves most of the
 * time.
 *
 * @returns The numbers of the mutants and the time of the run in milliseconds, by case file.
 */
async function findReached(files) {
  const found = new Map();
  const queue = [...files.entries()];
  await Promise.all(Array.from({ length: jobs }, async () => {
    for (let entry = queue.shift(); entry; entry = queue.shift()) {
      const [index, file] = entry;
      const list = join(OUT, `reached-${index}.txt`);
      const start = Date.now();
      if (await testMutant(0, [file], 1e9, { ESLINT_PARITY_REACHED: list }) !== "missed") throw new Error(`the recorded cases in ${file} fail without a mutant`);
      const ids = existsSync(list) ? readFileSync(list, "utf8").split("\n").filter(Boolean).map(Number) : [];
      rmSync(list, { force: true });
      found.set(file, { ids: new Set(ids), time: Date.now() - start });
    }
  }));
  return found;
}

/** Runs `cargo mutants` for the mutants that one build cannot hold. */
function runCargoMutants(mutants) {
  const results = new Map();
  for (const file of new Set(mutants.map((mutant) => mutant.file))) {
    const wanted = mutants.filter((mutant) => mutant.file === file).map(({ name }) => name);
    const cases = [...new Set(mutants.filter((mutant) => mutant.file === file).flatMap(caseFiles))];
    const folder = join(OUT, "cargo");
    rmSync(folder, { recursive: true, force: true });
    const exact = wanted.map((name) => `^${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`);
    spawnSync(cargo, ["mutants", "-p", "oxc_linter", "--test-package", "eslint_parity", "-f", file, ...exact.flatMap((name) => ["--re", name]), "--in-place", "--baseline=skip", "--timeout", "120", "-o", folder, "--", "--test", "recorded_cases"], {
      cwd: checkout, stdio: "ignore",
      env: { ...buildEnv, ...(cases.length === 1 && { ESLINT_PARITY_RULE: cases[0].split("/cases/")[1].replace(/\.jsonl$/, "") }) },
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
  const mutants = listMutants();
  if (mutants.length === 0) {
    console.log("no mutants");
    process.exit(0);
  }
  const names = nameMutants(mutants);
  const originals = new Map([...new Set(mutants.map(({ file }) => file)), `${PARITY}/mod.rs`].map((file) => [file, readFileSync(join(checkout, file), "utf8")]));
  // The build changes the sources, so this reads them first
  const caseFiles = findCaseFiles();
  const { unviable, left } = build(mutants);
  // `cargo mutants` needs the sources as they were
  for (const [file, text] of originals) writeFileSync(join(checkout, file), text);
  rmSync(join(checkout, PARITY, "mutant.rs"), { force: true });
  return { mutants, names, caseFiles, states: new Map([...unviable].map((id) => [id, "unviable"])), left };
}

/** Takes the mutants and the build of the last run, and the cases as they are now. */
function continueRun() {
  run("rsync", ["-a", "--delete", "--checksum", join(ROOT, PARITY, "cases"), join(checkout, PARITY)]);
  const last = JSON.parse(readFileSync(RESULTS, "utf8"));
  const mutants = JSON.parse(readFileSync(join(OUT, "list.json"), "utf8"));
  const states = new Map(last.filter(({ state }) => state !== "missed").map(({ id, state }) => [id, state]));
  return { mutants, names: last.map(({ mutant }) => mutant), caseFiles: findCaseFiles(), states, left: new Set() };
}

const { mutants, names, caseFiles, states, left } = flags.again ? continueRun() : startRun();
const queue = mutants.map((_, index) => index + 1).filter((id) => !states.has(id) && !left.has(id));
const reached = await findReached([...new Set(queue.flatMap((id) => caseFiles(mutants[id - 1])))]);
let finished = 0;
const total = queue.length;
await Promise.all(Array.from({ length: jobs }, async () => {
  for (let id = queue.shift(); id; id = queue.shift()) {
    const files = caseFiles(mutants[id - 1]).filter((path) => reached.get(path).ids.has(id));
    const time = files.reduce((sum, path) => sum + reached.get(path).time, 0);
    states.set(id, files.length === 0 ? "missed" : await testMutant(id, files, 10_000 + time * 10));
    if (++finished % 1000 === 0) console.log(`${finished} of ${total}`);
  }
}));

/** Writes what is known about each mutant to `out/mutants.json`. */
function writeResults() {
  const equivalent = new Map(readFileSync(join(import.meta.dirname, "equivalent-mutants.jsonl"), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)).map(({ mutant, why }) => [mutant, why]));
  const results = mutants.map((mutant, index) => ({ mutant: names[index], at: mutant.name.match(/:(\d+:\d+): /)[1], file: mutant.file, id: index + 1, state: states.get(index + 1) ?? "not run", why: equivalent.get(names[index]), rules: caseFiles(mutant).map((path) => path.split("/cases/")[1].replace(/\.jsonl$/, "")) }));
  writeFileSync(RESULTS, JSON.stringify(results, null, 1));
  return results;
}

let results = writeResults();
if (left.size > 0) {
  // Each of them needs a build, so the results of all others are there before
  console.log(`${left.size} mutants go through cargo mutants`);
  const own = runCargoMutants([...left].map((id) => mutants[id - 1]));
  for (const id of left) states.set(id, own.get(mutants[id - 1].name) ?? "not run");
  results = writeResults();
}
const count = (state) => results.filter((result) => result.state === state).length;
const missed = results.filter(({ state, why }) => (state === "missed" || state === "not run") && !why);
for (const { mutant, at, state } of missed.slice(0, 200)) console.log(`${state.toUpperCase()} ${at} ${mutant}`);
console.log(`mutants ${results.length}: caught ${count("caught")}, timeout ${count("timeout")}, unviable ${count("unviable")}, equivalent ${results.filter(({ state, why }) => state === "missed" && why).length}, missed ${missed.length}`);
process.exit(missed.length === 0 ? 0 : 1);
