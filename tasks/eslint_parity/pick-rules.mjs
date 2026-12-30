/**
 * Prints which rules the property tests run, split into shards, as JSON for a workflow matrix.
 *
 * `node pick-rules.mjs --shards 20 [--base <commit>]`. With a base commit it picks only the rules
 * that changed since then. A change to shared code picks every rule. Rules in `neverEqual` of
 * `originals.json` stay out: they format code with `oxc_formatter`, which differs from Prettier on
 * purpose, so every run would find a program that differs.
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";

const { values } = parseArgs({ options: { shards: { type: "string", default: "20" }, base: { type: "string", default: "" } } });
const ROOT = import.meta.dirname;
const REPOSITORY = join(ROOT, "../..");
const FOLDER = "crates/oxc_linter/src/eslint_parity";
const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));

const changed = values.base ? execFileSync("git", ["diff", "--name-only", `${values.base}...HEAD`], { cwd: REPOSITORY, encoding: "utf8" }).split("\n") : [];
const sharedChanged = changed.some((file) => file.startsWith(`${FOLDER}/utils/`) || file.startsWith("crates/") && !file.startsWith(FOLDER) || file === `${FOLDER}/source_code.rs`);
const all = !values.base || sharedChanged;

const table = JSON.parse(readFileSync(join(ROOT, "out/result.json"), "utf8"));
const rules = [];
for (const [name, { plugin, neverEqual = [] }] of Object.entries(ORIGINALS)) {
  for (const rule of Object.keys(table[name] ?? {})) {
    if (neverEqual.includes(rule)) continue;
    const module = rule.replaceAll(/[-/]/g, "_");
    const file = [`${FOLDER}/rules/${plugin}/${module}.rs`, `${FOLDER}/rules/${plugin}/${module}/mod.rs`].find((path) => existsSync(join(REPOSITORY, path)));
    if (file && (all || changed.includes(file))) rules.push([name, rule]);
  }
}
const count = Math.min(Number(values.shards), rules.length);
console.log(JSON.stringify(Array.from({ length: count }, (_, index) => ({ index: index + 1, rules: rules.filter((_, at) => at % count === index) }))));
