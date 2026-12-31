/**
 * Looks for programs that make a parity rule panic, with `cargo fuzz`.
 *
 * Usage: node fuzz.mjs [--seconds 600] [--jobs <n>]. It needs `cargo-fuzz` and a nightly compiler.
 *
 * The recorded cases are the first corpus. It exits with 1 and prints the program after a panic.
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { availableParallelism, homedir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";

const FOLDER = join(import.meta.dirname, "fuzz");
const CASES = join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/cases");
const EXTENSIONS = ["js", "mjs", "cjs", "jsx", "ts", "tsx"];
const { values: flags } = parseArgs({ options: { seconds: { type: "string", default: "600" }, jobs: { type: "string" } } });
const jobs = flags.jobs ?? String(Math.ceil(availableParallelism() / 2));

const corpus = join(FOLDER, "corpus/all_rules");
mkdirSync(corpus, { recursive: true });
let count = 0;
for (const plugin of readdirSync(CASES)) {
  for (const file of readdirSync(join(CASES, plugin))) {
    for (const line of readFileSync(join(CASES, plugin, file), "utf8").split("\n").filter(Boolean)) {
      const { path, code, typed } = JSON.parse(line);
      // The cases of a port of a library hold no program
      if (typed || !path || code.length > 4000) continue;
      const extension = Math.max(EXTENSIONS.indexOf(path.split(".").at(-1)), 0);
      writeFileSync(join(corpus, String(count)), Buffer.concat([Buffer.from([extension, count % 256]), Buffer.from(code)]));
      count++;
    }
  }
}
// libFuzzer puts these words together, which gives far more valid programs than single bytes
const words = "function class extends return async await yield const let var if else for of in while do switch case default break continue try catch finally throw new delete typeof void instanceof import export from as type interface enum namespace declare readonly abstract static get set this super null true false undefined satisfies keyof => ... ?? ?. ** && || === !== ++ -- ${ </ /> /* */ // <!-- #! 'use_strict'".split(" ");
writeFileSync(join(FOLDER, "words.dict"), words.map((word) => `"${word.replaceAll("_", " ")}"`).join("\n"));

const cargo = join(homedir(), ".cargo/bin/cargo");
// A downloaded `cargo-fuzz` builds for the platform that it was made on, which is not always this one
const host = spawnSync("rustc", ["+nightly", "-vV"], { encoding: "utf8" }).stdout.match(/^host: (.+)$/m)[1];
const run = spawnSync(existsSync(cargo) ? cargo : "cargo", [
  "+nightly", "fuzz", "run", "all_rules", "--fuzz-dir", FOLDER, "--sanitizer", "none", "--target", host, "--",
  `-max_total_time=${flags.seconds}`, `-fork=${jobs}`, `-dict=${join(FOLDER, "words.dict")}`, "-max_len=4096", "-timeout=20", "-rss_limit_mb=4096",
], { stdio: "inherit", cwd: FOLDER });
const artifacts = join(FOLDER, "artifacts/all_rules");
for (const file of existsSync(artifacts) ? readdirSync(artifacts) : []) {
  const [extension, options, ...code] = readFileSync(join(artifacts, file));
  console.log(`--- ${file}: file.${EXTENSIONS[extension % EXTENSIONS.length]}, options ${options}\n${Buffer.from(code)}`);
}
console.log(`corpus ${count}, exit ${run.status}`);
process.exit(run.status ?? 1);
