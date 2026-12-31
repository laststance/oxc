/**
 * Records what each published original really reports for every recorded case.
 *
 * `pnpm run expect` calls it. Its output in `out/expected/` is the only source of truth for
 * the port. Expected values written in the original tests are not used.
 */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { join } from "node:path";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { filesFolderOf, withoutCheckout } from "./case-files.mjs";
import { lintWithOriginal } from "./lint-original.mjs";

const ROOT = import.meta.dirname;
const file = (kind, name) => join(ROOT, "out", kind, `${name.replace("/", "__")}.jsonl`);
const read = (path) => (existsSync(path) ? readFileSync(path, "utf8").split("\n").filter(Boolean) : []);

/** Recorded tests, then every program a property test once got wrong. Another checkout may have recorded them. */
const readCases = (name) => [...new Set([...read(file("cases", name)), ...read(join(ROOT, "counterexamples", `${name.replace("/", "__")}.jsonl`))].map(withoutCheckout))];

if (isMainThread) {
  mkdirSync(join(ROOT, "out/expected"), { recursive: true });
  // `--rule` redoes one rule after a new case came in, and keeps the rest of the file
  const at = process.argv.indexOf("--rule");
  const onlyRule = at < 0 ? undefined : process.argv.splice(at, 2)[1];
  const only = process.argv.slice(2);
  const names = Object.keys(JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"))).filter((name) => only.length === 0 || only.includes(name));
  for (const name of names) {
    // Rules that read files take relative paths from here
    process.chdir(filesFolderOf(name) ?? ROOT);
    const isWanted = (line) => !onlyRule || JSON.parse(line).rule === onlyRule;
    const kept = onlyRule ? read(file("expected", name)).filter((line) => !isWanted(line)) : [];
    const lines = readCases(name).filter(isWanted);
    const count = Math.max(1, Math.min(availableParallelism() - 6, Math.ceil(lines.length / 400)));
    const results = Array.from({ length: lines.length });
    await Promise.all(
      Array.from({ length: count }, (_, shard) =>
        new Promise((done, fail) => {
          const worker = new Worker(import.meta.filename, { workerData: { name, shard, count, onlyRule } });
          worker.on("message", ({ index, result }) => (results[index] = result));
          worker.on("error", fail);
          worker.on("exit", done);
        }),
      ),
    );
    const tally = { report: 0, clean: 0, fatal: 0, crash: 0, lost: 0 };
    const crashes = {};
    writeFileSync(
      file("expected", name),
      lines.map((line, index) => {
        const result = results[index];
        tally[!result ? "lost" : result.crash ? "crash" : result.fatal ? "fatal" : result.reports.length > 0 ? "report" : "clean"]++;
        if (result?.crash) crashes[result.crash] = (crashes[result.crash] ?? 0) + 1;
        return `${JSON.stringify({ ...JSON.parse(line), expected: result })}\n`;
      }).join("") + kept.map((line) => `${line}\n`).join(""),
    );
    console.log(name.padEnd(50), JSON.stringify(tally), Object.entries(crashes).sort((a, b) => b[1] - a[1]).slice(0, 2).map(([text, n]) => `${n}x ${text.slice(0, 110)}`).join(" | "));
  }
} else {
  // The import plugins warn about every fixture that is broken on purpose
  console.warn = console.error = () => {};
  const { name, shard, count, onlyRule } = workerData;
  const lines = readCases(name).filter((line) => !onlyRule || JSON.parse(line).rule === onlyRule);
  for (let index = shard; index < lines.length; index += count) {
    parentPort.postMessage({ index, result: await lintWithOriginal(name, JSON.parse(lines[index])) });
  }
}
