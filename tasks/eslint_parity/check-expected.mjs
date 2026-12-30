/**
 * Checks the recorded truth against what the original tests say about each case.
 *
 * An `invalid` test has to report and a `valid` one must not. A mismatch means this harness
 * ran the original with the wrong setup, so run it after every change to `lint-original.mjs`.
 */
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const dir = join(import.meta.dirname, "out/expected");
const show = process.argv[2];
let total = 0;
for (const file of readdirSync(dir)) {
  const cases = readFileSync(join(dir, file), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
  const wrong = cases.filter(({ kind, skip, expected }) => !skip && kind !== "linter" && (expected.reports ? (kind === "invalid") !== expected.reports.length > 0 : true));
  total += wrong.length;
  const byRule = {};
  for (const { rule, kind, expected } of wrong) {
    const key = `${rule} ${kind}→${expected.crash ? `crash ${expected.crash.slice(0, 60)}` : expected.fatal ? `parse error ${expected.fatal.replace(/\d+/g, "N").slice(0, 60)}` : expected.reports.length > 0 ? "reported" : "clean"}`;
    byRule[key] = (byRule[key] ?? 0) + 1;
  }
  console.log(`${file.replace(".jsonl", "").padEnd(52)} cases ${String(cases.length).padStart(6)}  disagree ${wrong.length}`);
  if (show && file.startsWith(show)) for (const [key, count] of Object.entries(byRule).sort((a, b) => b[1] - a[1]).slice(0, 25)) console.log("   ", count, key);
}
console.log("disagree in total", total);
