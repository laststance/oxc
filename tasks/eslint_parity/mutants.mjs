/**
 * Mutation test of the parity rules: changes the code in many small ways, and checks that the recorded
 * cases of the rule notice each change.
 *
 * Usage: node mutants.mjs [--file <part of a path>]... [--in-diff <diff file>] [--jobs <n>]
 *   [--checkout <folder>] [--shard <k>/<n>]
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
    checkout: { type: "string" }, shard: { type: "string" },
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
  const files = [`${PARITY}/rules/**`, `${PARITY}/utils/**`, `${PARITY}/source_code.rs`, `${PARITY}/accepted_errors.rs`].flatMap((glob) => ["-f", glob]);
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
 * Case files that can run the code of a file: the own ones of a port of a library, then the ones of
 * rules, the closest and smallest first.
 */
function findCaseFiles() {
  const read = (folder) => readdirSync(join(checkout, PARITY, folder), { recursive: true }).filter((file) => file.endsWith(".rs") && basename(file) !== "mod.rs");
  const utils = new Map([...read("utils").map((file) => [basename(file, ".rs"), `utils/${file}`]), ["source_code", "source_code.rs"]]);
  const usedBy = new Map([...utils.keys()].map((name) => [name, []]));
  const textOf = (file) => readFileSync(join(checkout, PARITY, file), "utf8");
  for (const file of [...read("rules").map((rule) => `rules/${rule}`), ...utils.values()]) {
    // `react` alone is also a word in most comments. Code names a helper as `react::Kind` or `ctx.react()`
    const names = new Set(Array.from(textOf(file).matchAll(/(\w+)::|\.(\w+)\(\)/g), ([, module, method]) => module ?? method));
    for (const name of utils.keys()) if (names.has(name) && utils.get(name) !== file) usedBy.get(name).push(file);
  }
  const casesOf = (rule) => {
    const [, plugin, module] = rule.match(/^rules\/(\w+)\/(\w+)/);
    const folder = join(checkout, PARITY, "cases", plugin);
    const file = readdirSync(folder).find((name) => basename(name, ".jsonl").replaceAll("-", "_") === module);
    return file && join(folder, file);
  };
  const size = (file) => readFileSync(file).length;
  return (file) => {
    const inside = file.slice(PARITY.length + 1);
    if (inside.startsWith("rules/")) return [casesOf(inside)].filter(Boolean);
    // A port in a folder has its cases under the name of the folder. Those of `accepted_errors.rs`,
    // which is no port, lie with the ones of ports
    const name = inside === "accepted_errors.rs" ? "utils/accepted_errors" : inside.replace(/(\/mod)?\.rs$/, "");
    const own = join(checkout, PARITY, "cases", `${name}.jsonl`);
    const found = name.startsWith("utils/") && existsSync(own) ? [own] : [];
    // Oxc builds another tree for some programs that the original reads, so Oxlint refuses them.
    // Only a case of a rule that sees the tree notices a change there
    if (inside === "accepted_errors.rs") found.push(join(checkout, PARITY, "cases/import/no-named-export.jsonl"));
    let level = [inside];
    const visited = new Set(level);
    while (level.length > 0) {
      const next = level.flatMap((path) => usedBy.get(basename(path, ".rs")) ?? []).filter((path) => !visited.has(path) && visited.add(path));
      found.push(...next.filter((path) => path.startsWith("rules/")).map(casesOf).filter(Boolean).sort((a, b) => size(a) - size(b)));
      level = next.filter((path) => !path.startsWith("rules/"));
    }
    return found;
  };
}

const testMutant = (id, files, timeout) => new Promise((done) => {
  const child = spawn(join(OUT, "bin/eslint_parity_mutant_cases"), files, { env: { ...process.env, ESLINT_PARITY_MUTANT: String(id), RAYON_NUM_THREADS: "1" }, stdio: "ignore" });
  const timer = setTimeout(() => child.kill("SIGKILL"), timeout);
  child.on("exit", (code, signal) => {
    clearTimeout(timer);
    done(code === 0 ? "missed" : signal === "SIGKILL" ? "timeout" : "caught");
  });
});

/** Runs `cargo mutants` for the mutants that one build cannot hold. */
function runCargoMutants(mutants) {
  const results = new Map();
  for (const file of new Set(mutants.map((mutant) => mutant.file))) {
    const wanted = mutants.filter((mutant) => mutant.file === file).map(({ name }) => name);
    const cases = caseFiles(file);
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

run(cargo, ["build", "-q", "-p", "eslint_parity", "--bin", "eslint_parity_mutate"], { cwd: ROOT });
prepareCheckout();
const mutants = listMutants();
if (mutants.length === 0) {
  console.log("no mutants");
  process.exit(0);
}
const names = nameMutants(mutants);
const originals = new Map([...new Set(mutants.map(({ file }) => file)), `${PARITY}/mod.rs`].map((file) => [file, readFileSync(join(checkout, file), "utf8")]));
const { unviable, left } = build(mutants);
const caseFiles = findCaseFiles();
const casesByFile = new Map([...new Set(mutants.map(({ file }) => file))].map((file) => [file, caseFiles(file)]));

const states = new Map([...unviable].map((id) => [id, "unviable"]));
const timeouts = new Map();
for (const [file, cases] of casesByFile) {
  const start = Date.now();
  if (await testMutant(0, cases, 1e9) !== "missed") throw new Error(`the recorded cases of ${file} fail without a mutant`);
  timeouts.set(file, 10_000 + (Date.now() - start) * 10);
}
const queue = mutants.map((_, index) => index + 1).filter((id) => !unviable.has(id) && !left.has(id));
let finished = 0;
const total = queue.length;
await Promise.all(Array.from({ length: jobs }, async () => {
  for (let id = queue.shift(); id; id = queue.shift()) {
    const { file } = mutants[id - 1];
    states.set(id, await testMutant(id, casesByFile.get(file), timeouts.get(file)));
    if (++finished % 1000 === 0) console.log(`${finished} of ${total}`);
  }
}));

// `cargo mutants` needs the sources as they were
for (const [file, text] of originals) writeFileSync(join(checkout, file), text);
rmSync(join(checkout, PARITY, "mutant.rs"), { force: true });
if (left.size > 0) {
  console.log(`${left.size} mutants go through cargo mutants`);
  const results = runCargoMutants([...left].map((id) => mutants[id - 1]));
  for (const id of left) states.set(id, results.get(mutants[id - 1].name) ?? "not run");
}

const equivalent = new Map(readFileSync(join(import.meta.dirname, "equivalent-mutants.jsonl"), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)).map(({ mutant, why }) => [mutant, why]));
const results = mutants.map(({ file, name }, index) => ({ mutant: names[index], at: name.match(/:(\d+:\d+): /)[1], file, id: index + 1, state: states.get(index + 1), why: equivalent.get(names[index]), rules: casesByFile.get(file).map((path) => path.split("/cases/")[1].replace(/\.jsonl$/, "")) }));
writeFileSync(join(import.meta.dirname, "out/mutants.json"), JSON.stringify(results, null, 1));
const count = (state) => results.filter((result) => result.state === state).length;
const missed = results.filter(({ state, why }) => (state === "missed" || state === "not run") && !why);
for (const { mutant, at, state } of missed.slice(0, 200)) console.log(`${state.toUpperCase()} ${at} ${mutant}`);
console.log(`mutants ${results.length}: caught ${count("caught")}, timeout ${count("timeout")}, unviable ${count("unviable")}, equivalent ${results.filter(({ state, why }) => state === "missed" && why).length}, missed ${missed.length}`);
process.exit(missed.length === 0 ? 0 : 1);
