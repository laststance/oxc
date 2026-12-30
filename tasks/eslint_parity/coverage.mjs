/**
 * Prints how much of the ported rules the recorded cases run, as a Markdown table.
 *
 * Usage: node coverage.mjs <coverage.json>, with the output of `cargo llvm-cov --json`. The weekly
 * check puts it in the summary of the run. Files with untested lines come first.
 */
import { readFileSync } from "node:fs";

const PARITY = "crates/oxc_linter/src/eslint_parity/";
const { data } = JSON.parse(readFileSync(process.argv[2], "utf8"));
const files = data[0].files
  .filter(({ filename }) => filename.includes(PARITY))
  .map(({ filename, summary: { lines, regions } }) => ({ name: filename.split(PARITY)[1], lines, regions }));
if (files.length === 0) throw new Error("the report has no parity rule");
const sum = (kind, field) => files.reduce((total, file) => total + file[kind][field], 0);
const percent = (covered, count) => (count === 0 ? "100" : ((covered / count) * 100).toFixed(1));
const row = (name, lines, regions) => `| ${name} | ${percent(lines.covered, lines.count)} % | ${lines.count - lines.covered} | ${percent(regions.covered, regions.count)} % |`;
const total = (kind) => ({ covered: sum(kind, "covered"), count: sum(kind, "count") });
console.log("| File | Lines | Untested lines | Regions |\n| --- | ---: | ---: | ---: |");
console.log(row("**all**", total("lines"), total("regions")));
for (const { name, lines, regions } of files.filter(({ lines: { covered, count } }) => covered < count).sort((a, b) => (b.lines.count - b.lines.covered) - (a.lines.count - a.lines.covered)).slice(0, 100)) console.log(row(name, lines, regions));
