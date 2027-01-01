/**
 * Looks for programs that make a parity rule panic, with `cargo fuzz`.
 *
 * Usage: node fuzz.mjs [--seconds 600] [--jobs <n>] [--seed 1]. It needs `cargo-fuzz` and a nightly compiler.
 *
 * The first corpus is a part of the recorded cases, and the seed picks it. libFuzzer reads the corpus on one core before
 * it changes a program, and all cases would take it two hours. It exits with 1 and prints the program after a panic,
 * and also if it never got to change a program.
 */
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism, homedir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { makeRandom } from "./library-ports/shared/random.mjs";

const FOLDER = join(import.meta.dirname, "fuzz");
const CASES = join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/cases");
const EXTENSIONS = ["js", "mjs", "cjs", "jsx", "ts", "tsx"];
/** Programs in the first corpus for each second of the run. Reading them takes about a tenth of the time then. */
const PROGRAMS_PER_SECOND = 2.5;
const { values: flags } = parseArgs({ options: { seconds: { type: "string", default: "600" }, jobs: { type: "string" }, seed: { type: "string", default: "1" } } });
const jobs = flags.jobs ?? String(Math.ceil(availableParallelism() / 2));

const corpus = join(FOLDER, "corpus/all_rules");
mkdirSync(corpus, { recursive: true });
const programs = new Map();
for (const plugin of readdirSync(CASES)) {
  for (const file of readdirSync(join(CASES, plugin))) {
    for (const line of readFileSync(join(CASES, plugin, file), "utf8").split("\n").filter(Boolean)) {
      const { path, code, typed } = JSON.parse(line);
      // The cases of a port of a library hold no program
      if (typed || !path || code.length > 4000) continue;
      const extension = Math.max(EXTENSIONS.indexOf(path.split(".").at(-1)), 0);
      programs.set(`${extension} ${code}`, [extension, code]);
    }
  }
}
const random = makeRandom(Number(flags.seed));
const picked = [...programs.values()].map((program) => [random.below(2 ** 32), program]).sort(([a], [b]) => a - b).slice(0, Math.ceil(flags.seconds * PROGRAMS_PER_SECOND));
for (const [index, [, [extension, code]]] of picked.entries()) writeFileSync(join(corpus, String(index)), Buffer.concat([Buffer.from([extension, index % 256]), Buffer.from(code)]));
console.log(`${picked.length} of ${programs.size} programs are the first corpus`);
// libFuzzer puts these words together, which gives far more valid programs than single bytes
const words = "function class extends return async await yield const let var if else for of in while do switch case default break continue try catch finally throw new delete typeof void instanceof import export from as type interface enum namespace declare readonly abstract static get set this super null true false undefined satisfies keyof => ... ?? ?. ** && || === !== ++ -- ${ </ /> /* */ // <!-- #! 'use_strict'".split(" ");
writeFileSync(join(FOLDER, "words.dict"), words.map((word) => `"${word.replaceAll("_", " ")}"`).join("\n"));

const corePanics = join(FOLDER, "core-panics.txt");
rmSync(corePanics, { force: true });
const cargo = join(homedir(), ".cargo/bin/cargo");
// A downloaded `cargo-fuzz` builds for the platform that it was made on, which is not always this one
const host = spawnSync("rustc", ["+nightly", "-vV"], { encoding: "utf8" }).stdout.match(/^host: (.+)$/m)[1];
const run = spawn(existsSync(cargo) ? cargo : "cargo", [
  "+nightly", "fuzz", "run", "all_rules", "--fuzz-dir", FOLDER, "--sanitizer", "none", "--target", host, "--",
  `-max_total_time=${flags.seconds}`, `-fork=${jobs}`, `-dict=${join(FOLDER, "words.dict")}`, "-max_len=4096", "-timeout=20", "-rss_limit_mb=4096",
], { stdio: ["inherit", "inherit", "pipe"], cwd: FOLDER, env: { ...process.env, CORE_PANICS: corePanics } });
// Each line of libFuzzer starts with the number of programs so far. If every program panics, it prints none for hours
let changed = 0;
run.stderr.on("data", (text) => {
  process.stderr.write(text);
  for (const [, number] of String(text).matchAll(/^#(\d+): cov/gm)) changed = Number(number);
});
const status = await new Promise((done) => run.on("exit", done));
const artifacts = join(FOLDER, "artifacts/all_rules");
for (const file of existsSync(artifacts) ? readdirSync(artifacts) : []) {
  const [extension, options, ...code] = readFileSync(join(artifacts, file));
  console.log(`--- ${file}: file.${EXTENSIONS[extension % EXTENSIONS.length]}, options ${options}\n${Buffer.from(code)}`);
}
// Each place stands once for each program that got there
const places = existsSync(corePanics) ? readFileSync(corePanics, "utf8").split("\n").filter(Boolean) : [];
for (const [place, programs] of Map.groupBy(places, (it) => it)) console.log(`panic in a crate of upstream, not counted: ${place.replace(/^.*(?=crates\/)/, "")}, ${programs.length} times`);
console.log(`tried ${changed} changed programs, exit ${status}`);
process.exit(changed === 0 ? 1 : (status ?? 1));
